// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What changed between two archives.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::archive::{Archive, RPM, Reader};
use crate::run::Error;
use crate::tree::{Entry, Kind};

/// How [`compare`] compares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Compare {
    /// Leave out the one directory each archive has all its files in,
    /// when it has one: `foo-1.0/README` and `foo-1.1/README` are then
    /// the same file.
    pub ignore_top: bool,
    /// How deep to look into a changed file that is an archive itself:
    /// 1 for the crate in an SRPM, 0 (the default) not to. Inside, the
    /// top directory is always left out.
    pub inside: u32,
}

impl Compare {
    /// The same comparison, leaving out a common top directory or not.
    pub fn with_ignore_top(mut self, ignore_top: bool) -> Self {
        self.ignore_top = ignore_top;
        self
    }

    /// The same comparison, looking this deep into changed archives.
    pub fn with_inside(mut self, depth: u32) -> Self {
        self.inside = depth;
        self
    }
}

/// A file that is in both archives, and not the same.
#[derive(Debug)]
#[non_exhaustive]
pub struct Change {
    pub old: Entry,
    pub new: Entry,
    /// What changed in it, when it is an archive in both and
    /// [`Compare::inside`] reaches it, or why that could not be told.
    pub inside: Option<Result<Changes, Error>>,
}

/// What [`compare`] found, each list by path.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Changes {
    pub added: Vec<Entry>,
    pub removed: Vec<Entry>,
    pub changed: Vec<Change>,
}

impl Changes {
    /// Whether every file is the same. Permissions are not compared: an
    /// SRPM's follow the umask of whoever built it.
    pub fn is_same(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// What changed from `old` to `new`: the files added, removed, and with
/// other contents, another kind or another link target. The files left
/// out of an archive's directory ([`Archive::left_out`]) count too;
/// directories count only through the files in them.
pub fn compare(old: &Archive, new: &Archive, how: &Compare) -> Result<Changes, Error> {
    let mut inner = Inner {
        reader: new.reader().clone(),
        left: INNER_MAX,
        took: Duration::ZERO,
    };
    compare_with(old, new, how, &mut inner)
}

/// How many archives inside others one comparison opens: a small archive
/// can hold any number of them, each with limits of its own.
const INNER_MAX: usize = 200;

/// Opens the archives found inside others, for one comparison. All of
/// them together may take as much as the one they are in.
struct Inner {
    /// Its limits are what is left for them.
    reader: Reader,
    left: usize,
    took: Duration,
}

impl Inner {
    fn open(&mut self, path: &Path) -> Result<Archive, Error> {
        if self.left == 0 {
            return Err(Error::too_much(format!(
                "more than {INNER_MAX} archives inside, the others were not looked into"
            )));
        }
        let limits = self.reader.limits().clone();
        // The time on the clock, which is no less than the processor's.
        let Some(seconds) = limits.seconds.checked_sub(self.took.as_secs()) else {
            return Err(Error::too_much(format!(
                "the archives inside took over {} seconds, the others were not looked into",
                limits.seconds
            )));
        };
        let started = Instant::now();
        let hurried = limits.clone().with_seconds(seconds.max(1));
        let opened = self.reader.clone().with_limits(hurried).open(path);
        self.took += started.elapsed();
        // A compressed file that is none has only taken time.
        if !matches!(opened, Err(Error::NotAnArchive { .. })) {
            self.left -= 1;
        }
        let archive = opened?;
        let bytes: u64 = archive.entries().iter().map(|e| e.size).sum();
        let (bytes, files) = (
            limits.bytes.saturating_sub(bytes),
            limits.files.saturating_sub(archive.entries().len()),
        );
        let limits = limits.with_bytes(bytes).with_files(files);
        self.reader = self.reader.clone().with_limits(limits);
        Ok(archive)
    }
}

/// The directory every file is in, when it is one.
fn top_dir<'a>(files: &[&'a Entry]) -> Option<&'a Path> {
    let top = |e: &&'a Entry| -> Option<&'a Path> {
        let first = e.path.iter().next().map(Path::new)?;
        (first != e.path).then_some(first)
    };
    let first = files.first().and_then(top)?;
    files.iter().all(|e| top(e) == Some(first)).then_some(first)
}

/// An archive's files by the path to compare them under.
fn by_path(archive: &Archive, ignore_top: bool) -> BTreeMap<PathBuf, &Entry> {
    let files: Vec<&Entry> = (archive.entries().iter())
        .chain(archive.left_out())
        .filter(|e| e.kind != Kind::Dir)
        .collect();
    let top = match ignore_top {
        true => top_dir(&files),
        false => None,
    };
    files
        .iter()
        .map(|e| {
            let path = top.and_then(|top| e.path.strip_prefix(top).ok());
            (path.unwrap_or(&e.path).to_path_buf(), *e)
        })
        .collect()
}

/// Whether two files hold the same, read a buffer at a time.
fn same_contents(a: &Path, b: &Path) -> Result<bool, Error> {
    let reading = |path: &Path| Error::io(format!("reading {}", path.display()));
    let open = |path: &Path| {
        let file = File::open(path).map_err(reading(path))?;
        Ok(BufReader::with_capacity(BLOCK, file))
    };
    let (mut a_file, mut b_file) = (open(a)?, open(b)?);
    loop {
        let x = a_file.fill_buf().map_err(reading(a))?;
        let y = b_file.fill_buf().map_err(reading(b))?;
        // One read can return less than the other.
        let both = x.len().min(y.len());
        if x[..both] != y[..both] {
            return Ok(false);
        }
        if both == 0 {
            return Ok(x.len() == y.len());
        }
        a_file.consume(both);
        b_file.consume(both);
    }
}

/// How much of a file is read at once, in bytes.
const BLOCK: usize = 64 << 10;

/// Whether `block` is a tar's first, which has no fixed bytes in the
/// oldest form of it, but a sum of its own bytes in all.
fn is_tar_header(block: &[u8]) -> bool {
    let Some(sum) = block.get(148..156).filter(|_| block.len() == 512) else {
        return false;
    };
    let stated = std::str::from_utf8(sum)
        .ok()
        .and_then(|s| u32::from_str_radix(s.trim_matches([' ', '\0']), 8).ok());
    let rest = block[..148].iter().chain(&block[156..]);
    let summed = rest.map(|b| u32::from(*b)).sum::<u32>() + 8 * u32::from(b' ');
    stated == Some(summed)
}

/// Whether the file starts as a compressed file, an RPM, a cpio or a tar
/// does. Most changed files don't, and need no `bsdtar` to tell.
fn starts_as_archive(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = File::open(path).and_then(|f| f.take(512).read_to_end(&mut start));
    const STARTS: &[&[u8]] = &[
        b"\x1f\x8b",         // gzip
        b"BZh",              // bzip2
        b"\xfd7zXZ\0",       // xz
        b"\x5d\0\0",         // lzma
        b"\x28\xb5\x2f\xfd", // zstd
        RPM,
        b"0707",             // cpio
        b"\xc7\x71",         // an old cpio
        b"\x71\xc7",         // the same, of the other byte order
        b"LZIP",             // lzip
        b"\x04\x22\x4d\x18", // lz4
        b"\x1f\x9d",         // compress
    ];
    read.is_ok() && (STARTS.iter().any(|s| start.starts_with(s)) || is_tar_header(&start))
}

/// What changed inside a file that is an archive in both; `None` when it
/// is not.
fn look_inside(
    old: (&Archive, &Entry),
    new: (&Archive, &Entry),
    depth: u32,
    inner: &mut Inner,
) -> Option<Result<Changes, Error>> {
    let mut opened = Vec::new();
    for (archive, entry) in [old, new] {
        let path = archive.dir().join(&entry.path);
        if entry.kind != Kind::File || !starts_as_archive(&path) {
            return None;
        }
        match inner.open(&path) {
            Ok(archive) => opened.push(archive),
            Err(Error::NotAnArchive { .. }) => return None,
            Err(e) => return Some(Err(e)),
        }
    }
    let how = Compare::default().with_ignore_top(true).with_inside(depth);
    Some(compare_with(&opened[0], &opened[1], &how, inner))
}

fn compare_with(
    old: &Archive,
    new: &Archive,
    how: &Compare,
    inner: &mut Inner,
) -> Result<Changes, Error> {
    let before = by_path(old, how.ignore_top);
    let mut after = by_path(new, how.ignore_top);
    let mut changes = Changes::default();
    for (path, was) in before {
        let Some(is) = after.remove(&path) else {
            changes.removed.push(was.clone());
            continue;
        };
        if (was.kind, was.size, &was.link) == (is.kind, is.size, &is.link)
            && (was.kind != Kind::File
                || same_contents(&old.dir().join(&was.path), &new.dir().join(&is.path))?)
        {
            continue;
        }
        let inside = match how.inside {
            0 => None,
            depth => look_inside((old, was), (new, is), depth - 1, inner),
        };
        changes.changed.push(Change {
            old: was.clone(),
            new: is.clone(),
            inside,
        });
    }
    changes.added = after.into_values().cloned().collect();
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Limits;
    use crate::fake::{Fake, pointer};

    fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.path.to_str().unwrap()).collect()
    }

    #[test]
    fn a_difference_is_found_anywhere_in_a_file_longer_than_a_buffer() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let long = vec![7; 2 * BLOCK + 10];
        let a = file("a", &long);
        assert!(same_contents(&a, &file("same", &long)).unwrap());
        for at in [0, BLOCK - 1, BLOCK, long.len() - 1] {
            let mut other = long.clone();
            other[at] = 8;
            assert!(!same_contents(&a, &file("b", &other)).unwrap(), "{at}");
        }
        for len in [0, BLOCK, long.len() - 1] {
            let short = file("short", &long[..len]);
            assert!(!same_contents(&a, &short).unwrap(), "{len}");
            assert!(!same_contents(&short, &a).unwrap(), "{len}");
        }
        assert!(same_contents(&file("a0", b""), &file("b0", b"")).unwrap());
        let gone = same_contents(&a, &dir.path().join("gone")).unwrap_err();
        assert!(gone.to_string().contains("gone"), "{gone}");
    }

    #[test]
    fn files_added_removed_and_changed_are_told_apart() {
        let fake = Fake::new();
        let old = fake.open("old", &[("a", "1"), ("b", "2"), ("c", "3"), ("gone", "3")]);
        let new = fake.open(
            "new",
            &[("a", "1"), ("b", "two"), ("c", "4"), ("here", "3")],
        );
        let changes = compare(&old, &new, &Compare::default()).unwrap();
        assert_eq!(paths(&changes.added), ["here"]);
        assert_eq!(paths(&changes.removed), ["gone"]);
        let [b, c] = &changes.changed[..] else {
            panic!("{changes:?}")
        };
        assert_eq!((b.old.size, b.new.size), (1, 3));
        assert_eq!(c.new.path, Path::new("c"), "the same size, other contents");
        assert!(b.inside.is_none());
        assert!(!changes.is_same());
        assert!(compare(&old, &old, &Compare::default()).unwrap().is_same());
    }

    #[test]
    fn the_top_directory_can_be_left_out() {
        let fake = Fake::new();
        let old = fake.open("old", &[("foo-1.0/README", "r"), ("foo-1.0/src/a", "1")]);
        let new = fake.open("new", &[("foo-1.1/README", "r"), ("foo-1.1/src/a", "2")]);
        assert_eq!(
            compare(&old, &new, &Compare::default())
                .unwrap()
                .added
                .len(),
            2
        );
        let how = Compare::default().with_ignore_top(true);
        let changes = compare(&old, &new, &how).unwrap();
        assert!(changes.added.is_empty() && changes.removed.is_empty());
        assert_eq!(changes.changed[0].new.path, Path::new("foo-1.1/src/a"));
        // Files beside the directory: there is no one top.
        let flat = fake.open("flat", &[("foo-1.1/README", "r"), ("package.xml", "x")]);
        assert_eq!(compare(&old, &flat, &how).unwrap().added.len(), 2);
        let one = fake.open("one", &[("README", "r")]);
        assert_eq!(paths(&compare(&one, &one, &how).unwrap().added), [""; 0]);
    }

    /// An SRPM of the archive `inner` and a spec.
    fn srpm(fake: &Fake, name: &str, inner: &str, spec: &str) -> Archive {
        let inner = pointer(&fake.base(inner));
        fake.open(name, &[("foo-1.crate", &inner), ("foo.spec", spec)])
    }

    #[test]
    fn a_changed_archive_inside_is_looked_into() {
        let fake = Fake::new();
        fake.tarball("crate-old", &[("foo-1/lib.rs", "1"), ("foo-1/same", "s")]);
        fake.tarball("crate-new", &[("foo-1/lib.rs", "2"), ("foo-1/same", "s")]);
        let old = srpm(&fake, "old", "crate-old", "Release: 1");
        let new = srpm(&fake, "new", "crate-new", "Release: 2");
        let how = Compare::default().with_inside(1);
        let changes = compare(&old, &new, &how).unwrap();
        let [krate, spec] = &changes.changed[..] else {
            panic!("{changes:?}")
        };
        let inside = krate.inside.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(inside.changed.len(), 1);
        assert_eq!(inside.changed[0].new.path, Path::new("foo-1/lib.rs"));
        assert!(spec.inside.is_none(), "a spec is no archive");
        assert_eq!(fake.unpacked(), 4, "the spec was not tried as one");
        let changes = compare(&old, &new, &how.with_inside(0)).unwrap();
        assert!(changes.changed[0].inside.is_none());
    }

    #[test]
    fn an_archive_inside_that_cannot_be_read_does_not_hide_the_rest() {
        let fake = Fake::new();
        fake.tarball("crate-old", &[("foo-1/lib.rs", "1")]);
        fake.tarball("crate-new", &[("foo-1/lib.rs", "2")]);
        fake.set("crate-new", "fail", "truncated");
        let old = srpm(&fake, "old", "crate-old", "Release: 1");
        let new = srpm(&fake, "new", "crate-new", "Release: 2");
        let how = Compare::default().with_inside(1);
        let changes = compare(&old, &new, &how).unwrap();
        assert_eq!(changes.changed.len(), 2);
        let e = changes.changed[0]
            .inside
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err();
        assert!(e.to_string().ends_with(": truncated"), "{e}");
        // One that only starts as an archive.
        fake.set("crate-new", "format", "mtree");
        let changes = compare(&old, &new, &how).unwrap();
        assert!(changes.changed[0].inside.is_none());
    }

    #[test]
    fn archives_inside_share_the_limits_of_the_one_they_are_in() {
        let fake = Fake::new();
        for name in ["one", "two", "three"] {
            fake.tarball(name, &[("f", &format!("{name:>100}"))]);
        }
        let limits = Limits::default().with_bytes(250).with_files(6);
        let open = |name: &str, inner: [&str; 2]| {
            let [a, b] = inner.map(|i| pointer(&fake.base(i)));
            let path = fake.tarball(name, &[("a.gz", &a), ("b.gz", &b)]);
            let reader = fake.reader().with_limits(limits.clone());
            reader.open(path).unwrap()
        };
        let (old, new) = (open("old", ["one", "one"]), open("new", ["two", "three"]));
        let changes = compare(&old, &new, &Compare::default().with_inside(1)).unwrap();
        let inside: Vec<bool> = (changes.changed.iter())
            .map(|c| c.inside.as_ref().unwrap().is_ok())
            .collect();
        // 200 bytes for the first pair, which leaves no room for more.
        assert_eq!(inside, [true, false]);
        let mut none_left = Inner {
            reader: fake.reader(),
            left: 0,
            took: Duration::ZERO,
        };
        let e = none_left.open(new.path()).unwrap_err();
        assert!(e.to_string().starts_with("more than 200 archives"), "{e}");
        none_left.left = 1;
        none_left.took = Duration::from_secs(301);
        let e = none_left.open(new.path()).unwrap_err();
        assert!(e.to_string().contains("took over 300 seconds"), "{e}");
    }

    #[test]
    fn a_link_is_compared_by_where_it_points_even_one_left_out() {
        let fake = Fake::new();
        let open = |name: &str, within: &str, out: &str| {
            let path = fake.tarball(name, &[("a", "x")]);
            let files = fake.base(name).join("files");
            std::os::unix::fs::symlink(within, files.join("in")).unwrap();
            std::os::unix::fs::symlink(out, files.join("out")).unwrap();
            fake.reader().open(path).unwrap()
        };
        let old = open("old", "a", "/etc/passwd");
        let new = open("new", "./a", "/etc/shadow");
        assert_eq!(paths(new.left_out()), ["out"]);
        let changes = compare(&old, &new, &Compare::default()).unwrap();
        let links: Vec<_> = changes
            .changed
            .iter()
            .map(|c| c.new.link.as_deref())
            .collect();
        assert_eq!(
            links,
            [Some(Path::new("./a")), Some(Path::new("/etc/shadow"))]
        );
        assert!(compare(&old, &old, &Compare::default()).unwrap().is_same());
    }
}
