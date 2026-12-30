// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Unpacking an archive once, and listing and reading its files.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::run::{Error, Output, STDOUT_MAX, run};
use crate::tree::{Entry, Kind, Workdir, settle};

/// What an archive holds its files in, compressed or not. Others will
/// follow (see the crate's planned formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// An RPM or SRPM, or a bare cpio.
    Cpio,
    /// A tarball, or a `.crate`.
    Tar,
}

impl Format {
    /// The format `bsdtar` names so (`GNU tar format`, `POSIX pax
    /// interchange format`, `ASCII cpio (SVR4 with no CRC)`), when it is
    /// one of ours. Any other is refused, not only unknown: `bsdtar`
    /// also reads an mtree file, a list of files that can name others on
    /// this machine.
    fn named(name: &str) -> Option<Self> {
        let is = |word: &str| name.split(' ').any(|w| w.eq_ignore_ascii_case(word));
        match () {
            _ if is("cpio") => Some(Format::Cpio),
            _ if is("tar") || is("ustar") || is("pax") => Some(Format::Tar),
            _ => None,
        }
    }
}

/// How much an archive may unpack to. The defaults are far above any
/// package's.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The size of all its files, in bytes: 4 GiB.
    pub bytes: u64,
    /// How many files it may hold: 500,000.
    pub files: usize,
    /// The processor time one pass over it may take, in seconds: 300.
    /// Opening an archive takes two.
    pub seconds: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 4 << 30,
            files: 500_000,
            seconds: 300,
        }
    }
}

impl Limits {
    /// The same limits, with this one on the size of all the files.
    pub fn with_bytes(mut self, bytes: u64) -> Self {
        self.bytes = bytes;
        self
    }

    /// The same limits, with this one on the number of files.
    pub fn with_files(mut self, files: usize) -> Self {
        self.files = files;
        self
    }

    /// The same limits, with this one on the processor time of a pass.
    pub fn with_seconds(mut self, seconds: u64) -> Self {
        self.seconds = seconds;
        self
    }
}

/// Opens archives with `bsdtar`, within [`Limits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    argv: Vec<String>,
    limits: Limits,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new(vec!["bsdtar".to_string()])
    }
}

impl Reader {
    /// A reader that runs `argv` for `bsdtar`: a test's stand-in.
    pub fn new(argv: Vec<String>) -> Self {
        Self {
            argv,
            limits: Limits::default(),
        }
    }

    /// The same reader, under `limits`.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The archive at `path`, unpacked into a temporary directory that
    /// no other user can read, and that is removed with it.
    pub fn open(&self, path: impl AsRef<Path>) -> Result<Archive, Error> {
        self.unpack(path.as_ref(), Workdir::new_in(&std::env::temp_dir())?)
    }

    /// The archive at `path`, unpacked into `dir`, which stays. It must
    /// not exist yet, or be empty, and is only there with every file in
    /// it: nothing is left of an archive that cannot be unpacked.
    pub fn open_in(&self, path: impl AsRef<Path>, dir: &Path) -> Result<Archive, Error> {
        let dir = absolute(dir)?;
        let workdir = Workdir::new_in(dir.parent().unwrap_or(&dir))?;
        let mut archive = self.unpack(path.as_ref(), workdir)?;
        // One that is there already keeps its permissions.
        if let Ok(there) = std::fs::metadata(&dir) {
            std::fs::set_permissions(&archive.dir, there.permissions())
                .map_err(Error::io(format!("making {}", dir.display())))?;
        }
        // Fails when `dir` is there with anything in it.
        std::fs::rename(&archive.dir, &dir)
            .map_err(Error::io(format!("making {}", dir.display())))?;
        archive.dir = dir;
        archive.temporary = None;
        Ok(archive)
    }

    fn unpack(&self, path: &Path, workdir: Workdir) -> Result<Archive, Error> {
        // A path `bsdtar` cannot take for an option or a remote host.
        let path = absolute(path)?;
        std::fs::File::open(&path).map_err(Error::io(format!("opening {}", path.display())))?;
        let format = self.survey(&path)?;
        let dir = workdir.files()?;
        let mut args = vec![OsStr::new("-xf"), path.as_os_str()];
        args.extend([OsStr::new("-C"), dir.as_os_str()]);
        args.extend(
            [
                "--no-same-owner",
                "--no-same-permissions",
                "--no-acls",
                "--no-fflags",
                "--no-xattrs",
            ]
            .map(OsStr::new),
        );
        let out = self.bsdtar(&args)?;
        self.succeeded(&path, &out)?;
        let tree = settle(&dir).map_err(|e| match e {
            Error::Failed { why, .. } => Error::Failed {
                path: path.clone(),
                why,
            },
            e => e,
        })?;
        // As measured beforehand, or `bsdtar` made something else of it.
        self.within(&path, tree.kept.len() + tree.left_out.len(), tree.bytes)?;
        Ok(Archive {
            path,
            format,
            dir,
            temporary: Some(workdir),
            entries: tree.kept,
            left_out: tree.left_out,
            reader: self.clone(),
        })
    }

    /// The format of the archive at `path`, once it is known to be one
    /// of ours and to unpack to no more than the limits.
    ///
    /// Each line of the listing is a file as it is stored, so one stored
    /// again under the same name counts again. The last names the format.
    fn survey(&self, path: &Path) -> Result<Format, Error> {
        // Numbers for owners: a name could hold spaces, and move the
        // size to another column.
        let args = [
            OsStr::new("-tvvf"),
            path.as_os_str(),
            OsStr::new("--numeric-owner"),
        ];
        let out = self.bsdtar(&args)?;
        if out.cut {
            return Err(Error::too_much(format!(
                "{} lists too many files to read",
                path.display()
            )));
        }
        if out.stopped {
            return Err(self.too_long(path));
        }
        let listing = String::from_utf8_lossy(&out.stdout);
        let mut lines: Vec<&str> = listing.lines().filter(|l| !l.is_empty()).collect();
        let format = lines.pop().and_then(|last| {
            let name = last.strip_prefix("Archive Format: ")?;
            Some(name.split(',').next().unwrap_or(name).trim().to_string())
        });
        let Some(ours) = format.as_deref().and_then(Format::named) else {
            let path = path.to_path_buf();
            return Err(match starts_with(&path, RPM) {
                true => Error::Failed {
                    path,
                    why: "bsdtar cannot read this RPM, which may be in the v6 format".to_string(),
                },
                false => Error::NotAnArchive { path, format },
            });
        };
        // One of ours, but cut short or damaged.
        self.succeeded(path, &out)?;
        let (mut files, mut bytes) = (0, 0u64);
        // Its directories, listed or only on the way to a file: each is
        // made.
        let mut dirs = HashSet::new();
        for line in lines {
            let refuse = |why: &str| Error::Failed {
                path: path.to_path_buf(),
                why: format!("{why}: {}", shortened(line)),
            };
            let (size, name) =
                size_and_name(line).ok_or_else(|| refuse("it lists a file in no known way"))?;
            match line.as_bytes()[0] {
                b'-' | b'h' => {
                    let size: u64 = size.parse().map_err(|_| refuse("it lists no size for"))?;
                    bytes = bytes.saturating_add(size);
                }
                b'd' | b'l' | b'p' => {}
                b'b' | b'c' => return Err(refuse("it holds a device")),
                _ => return Err(refuse("it holds a file of an unknown kind")),
            }
            let name = match line.as_bytes()[0] {
                b'l' => name.split(" -> ").next().unwrap_or(name),
                b'h' => name.split(" link to ").next().unwrap_or(name),
                _ => name,
            };
            let name = name.trim_start_matches("./").trim_end_matches('/');
            if name.len() > NAME_MAX || name.matches('/').count() > DEPTH_MAX {
                return Err(refuse(
                    "it holds a file too many directories deep, or with too long a name",
                ));
            }
            let mut dir = match line.starts_with('d') {
                true => Some(name).filter(|n| !matches!(*n, "" | ".")),
                false => {
                    files += 1;
                    parent(name)
                }
            };
            while let Some(new) = dir.filter(|d| dirs.insert(*d)) {
                dir = parent(new);
            }
            self.within(path, files + dirs.len(), bytes)?;
        }
        Ok(ours)
    }

    /// Whether so many files and bytes are within the limits.
    fn within(&self, path: &Path, files: usize, bytes: u64) -> Result<(), Error> {
        let over = |what: String| Err(Error::too_much(format!("{} {what}", path.display())));
        if files > self.limits.files {
            return over(format!("holds more than {} files", self.limits.files));
        }
        if bytes > self.limits.bytes {
            return over(format!("unpacks to more than {} bytes", self.limits.bytes));
        }
        Ok(())
    }

    fn bsdtar(&self, args: &[&OsStr]) -> Result<Output, Error> {
        let mut argv: Vec<OsString> = self.argv.iter().map(OsString::from).collect();
        argv.extend(args.iter().map(|a| a.to_os_string()));
        run(&argv, self.limits.seconds, self.limits.bytes, STDOUT_MAX)
    }

    fn succeeded(&self, path: &Path, out: &Output) -> Result<(), Error> {
        // It passes over a tar's damaged header, and what it was for,
        // and succeeds.
        let damaged = |l: &&str| l.contains("Damaged") || l.contains("Truncated");
        // It unpacks a file with a name in another encoding all the same,
        // and says it failed.
        let harmless = |l: &str| {
            l.contains("can't be converted from UTF-8")
                // With a full stop before bsdtar 3.8.9.
                || l.trim_end_matches('.') == "bsdtar: Error exit delayed from previous errors"
        };
        let mut said = out.stderr.lines().map(str::trim).filter(|l| !l.is_empty());
        let only_harmless = !out.stopped && !out.stderr.is_empty() && said.all(harmless);
        if (out.ok || only_harmless) && !out.stderr.lines().any(|l| damaged(&l)) {
            return Ok(());
        }
        if out.stopped {
            return Err(self.too_long(path));
        }
        let said = out.stderr.lines().map(str::trim).find(|l| !l.is_empty());
        Err(Error::Failed {
            path: path.to_path_buf(),
            why: said
                .unwrap_or("bsdtar failed")
                .trim_start_matches("bsdtar: ")
                .to_string(),
        })
    }

    fn too_long(&self, path: &Path) -> Error {
        Error::too_much(format!(
            "{} takes over {} seconds or {} bytes to unpack",
            path.display(),
            self.limits.seconds,
            self.limits.bytes
        ))
    }
}

/// An archive a [`Reader`] unpacked.
#[derive(Debug)]
pub struct Archive {
    path: PathBuf,
    format: Format,
    dir: PathBuf,
    /// Removes the directory, when it is a temporary one.
    temporary: Option<Workdir>,
    entries: Vec<Entry>,
    left_out: Vec<Entry>,
    reader: Reader,
}

impl Archive {
    /// The archive itself.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// The directory its files are in. A temporary one goes when the
    /// archive is dropped.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Its files, by path.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The files that are not in its directory: symbolic links that lead
    /// outside, and pipes.
    pub fn left_out(&self) -> &[Entry] {
        &self.left_out
    }

    /// The contents of the regular file `name`, a path as [`Entry`] has
    /// it, when it is no more than `max` bytes.
    pub fn read(&self, name: impl AsRef<Path>, max: u64) -> Result<Vec<u8>, Error> {
        let name = name.as_ref();
        let found = self
            .entries
            .binary_search_by(|e| e.path.as_path().cmp(name))
            .ok()
            .map(|i| &self.entries[i])
            .filter(|e| e.kind == Kind::File);
        let entry = found.ok_or_else(|| Error::NoFile {
            name: name.to_path_buf(),
        })?;
        if entry.size > max {
            return Err(Error::too_much(format!(
                "{} is {} bytes, over the limit of {max}",
                name.display(),
                entry.size
            )));
        }
        let path = self.dir.join(&entry.path);
        let reading = || format!("reading {}", path.display());
        let file = std::fs::File::open(&path).map_err(Error::io(reading()))?;
        let mut contents = Vec::new();
        file.take(max)
            .read_to_end(&mut contents)
            .map_err(Error::io(reading()))?;
        Ok(contents)
    }

    /// What opened it, for opening an archive found inside.
    pub(crate) fn reader(&self) -> &Reader {
        &self.reader
    }
}

/// How many directories deep a file may be. The deepest in Fedora's
/// packages are some 30 deep, and removing them takes a step into each.
const DEPTH_MAX: usize = 200;

/// How long a path may be, in bytes, with room for the directory it is
/// unpacked in below the 4096 a path can have.
const NAME_MAX: usize = 3000;

/// The first bytes of an RPM.
pub(crate) const RPM: &[u8] = b"\xed\xab\xee\xdb";

/// Whether the file at `path` starts with `bytes`.
fn starts_with(path: &Path, bytes: &[u8]) -> bool {
    let mut start = Vec::new();
    let read =
        std::fs::File::open(path).and_then(|f| f.take(bytes.len() as u64).read_to_end(&mut start));
    read.is_ok() && start == bytes
}

/// The directory of a path, unless that is the top.
fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(dir, _)| dir)
}

/// The size and the name in a line of `bsdtar`'s listing: `-rw-r--r--  0
/// 0  0  1433 Dec  9 00:00 rust-clubcard.spec`. A link's name is
/// followed by where it points.
fn size_and_name(line: &str) -> Option<(&str, &str)> {
    let mut rest = line;
    let mut size = "";
    for column in 0..8 {
        let (word, after) = rest.trim_start().split_once(' ')?;
        if column == 4 {
            size = word;
        }
        rest = after;
    }
    Some((size, rest))
}

/// A line cut to a length to show.
fn shortened(line: &str) -> String {
    let mut short: String = line.chars().take(200).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

fn absolute(path: &Path) -> Result<PathBuf, Error> {
    std::path::absolute(path).map_err(Error::io(format!("finding {}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;

    fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.path.to_str().unwrap()).collect()
    }

    #[test]
    fn only_a_cpio_or_a_tar_is_opened() {
        for (named, format) in [
            ("ASCII cpio (SVR4 with no CRC)", Some(Format::Cpio)),
            ("GNU tar format", Some(Format::Tar)),
            ("POSIX pax interchange format", Some(Format::Tar)),
            ("POSIX ustar format", Some(Format::Tar)),
            ("restricted POSIX pax interchange format", Some(Format::Tar)),
            ("tar", Some(Format::Tar)),
            ("mtree", None),
            ("ar (GNU/SVR4)", None),
            ("Empty file", None),
        ] {
            assert_eq!(Format::named(named), format, "{named}");
        }
        let fake = Fake::new();
        let path = fake.tarball("a", &[("f", "x")]);
        let archive = fake.reader().open(&path).unwrap();
        assert_eq!((archive.path(), archive.format()), (&*path, Format::Tar));
        fake.set("a", "format", "mtree");
        let e = fake.reader().open(&path).unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "{} is not an RPM or a tarball (bsdtar reads it as mtree)",
                path.display()
            )
        );
        std::fs::write(&path, [RPM, &std::fs::read(&path).unwrap()].concat()).unwrap();
        let e = fake.reader().open(&path).unwrap_err();
        assert!(e.to_string().ends_with("may be in the v6 format"), "{e}");
        let e = fake.reader().open("/no/such/archive").unwrap_err();
        assert!(
            e.to_string().starts_with("opening /no/such/archive: "),
            "{e}"
        );
    }

    #[test]
    fn an_archive_is_unpacked_where_it_is_asked_to_be() {
        let fake = Fake::new();
        let path = fake.tarball("a", &[("foo-1/README", "r"), ("foo-1/src/b", "bb")]);
        let archive = fake.reader().open(&path).unwrap();
        assert_eq!(
            paths(archive.entries()),
            ["foo-1", "foo-1/README", "foo-1/src", "foo-1/src/b"]
        );
        let temporary = archive.dir().to_path_buf();
        assert!(temporary.join("foo-1/README").is_file());
        drop(archive);
        assert!(!temporary.exists());

        let home = tempfile::tempdir().unwrap();
        let into = home.path().join("a");
        let archive = fake.reader().open_in(&path, &into).unwrap();
        assert_eq!(archive.dir(), into);
        assert_eq!(archive.read("foo-1/src/b", 2).unwrap(), b"bb");
        drop(archive);
        assert!(into.join("foo-1/src/b").is_file());
        // Not over what is there, which stays as it is.
        let e = fake.reader().open_in(&path, &into).unwrap_err();
        assert!(e.to_string().starts_with("making "), "{e}");
        assert!(into.join("foo-1/src/b").is_file());
        // Nor is anything left of one that fails.
        fake.set("a", "fail", "foo-1/x: truncated");
        let e = fake
            .reader()
            .open_in(&path, &home.path().join("b"))
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            format!("cannot unpack {}: foo-1/x: truncated", path.display())
        );
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_is_read_by_its_own_name_up_to_a_size() {
        let fake = Fake::new();
        let archive = fake.open(
            "a",
            &[("d/f", "x"), ("foo.spec", "Name: foo"), ("w*$", "w")],
        );
        assert_eq!(archive.read("foo.spec", 9).unwrap(), b"Name: foo");
        assert_eq!(archive.read("w*$", u64::MAX).unwrap(), b"w");
        let e = archive.read("foo.spec", 8).unwrap_err();
        assert_eq!(e.to_string(), "foo.spec is 9 bytes, over the limit of 8");
        for none in ["bar", "d", "../a", "/etc/passwd", ""] {
            let e = archive.read(none, 9).unwrap_err();
            assert!(
                matches!(&e, Error::NoFile { name } if name == Path::new(none)),
                "{e:?}"
            );
        }
    }

    #[test]
    fn an_archive_over_a_limit_is_not_unpacked() {
        let fake = Fake::new();
        let path = fake.tarball("a", &[("one", "12345"), ("two", "67890")]);
        let limited = |limits: Limits| {
            let reader = fake.reader().with_limits(limits);
            reader.open(&path).unwrap_err().to_string()
        };
        assert_eq!(
            limited(Limits::default().with_bytes(9)),
            format!("{} unpacks to more than 9 bytes", path.display())
        );
        assert_eq!(
            limited(Limits::default().with_files(1)),
            format!("{} holds more than 1 files", path.display())
        );
        assert_eq!(fake.unpacked(), 0);
        let limits = Limits::default()
            .with_bytes(10)
            .with_files(2)
            .with_seconds(9);
        assert_eq!(fake.reader().with_limits(limits).limits().seconds, 9);
        // A listing that does not say how large a file is.
        fake.set("a", "list", "-rw-r--r-- 0 0 0 who knows 30 17:00 a\n");
        let e = fake.reader().open(&path).unwrap_err();
        assert!(e.to_string().contains("it lists no size for: -rw"), "{e}");
        for (line, why) in [
            ("-rw-r--r-- 0 0 0 1 Dec", "in no known way"),
            ("crw-r--r-- 0 0 0 1,3 Dec 30 17:00 null", "a device"),
            ("?rw-r--r-- 0 0 0 9999 Dec 30 17:00 odd", "an unknown kind"),
        ] {
            fake.set("a", "list", &format!("{line}\n"));
            let e = fake.reader().open(&path).unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        }
        assert_eq!(fake.unpacked(), 0);
    }

    #[test]
    fn directories_on_the_way_to_a_file_count_as_files() {
        let fake = Fake::new();
        let path = fake.tarball("a", &[("a/b/c/f", "x"), ("a/b/d/f", "x")]);
        let within = |files| {
            let limits = Limits::default().with_files(files);
            fake.reader().with_limits(limits).open(&path)
        };
        // Four directories, though none is listed.
        assert!(within(5).is_err());
        assert_eq!(within(6).unwrap().entries().len(), 6);
        // Listed ones count once, and where a link points not at all.
        let list = "drwxr-xr-x 0 0 0 0 Dec 30 17:00 ./\n\
                    drwxr-xr-x 0 0 0 0 Dec 30 17:00 ./a/\n\
                    drwxr-xr-x 0 0 0 0 Dec 30 17:00 ./a/b/\n\
                    drwxr-xr-x 0 0 0 0 Dec 30 17:00 ./a/b/c/\n\
                    -rw-r--r-- 0 0 0 1 Dec 30 17:00 ./a/b/c/f\n\
                    lrwxr-xr-x 0 0 0 0 Dec 30 17:00 ./a/b/d/f -> ../../x/y/z\n";
        fake.set("a", "list", list);
        assert!(within(5).is_err());
        assert!(within(6).is_ok());
        let deep = format!("{}f", "d/".repeat(DEPTH_MAX + 1));
        fake.set(
            "a",
            "list",
            &format!("-rw-r--r-- 0 0 0 1 Dec 30 17:00 {deep}\n"),
        );
        let e = fake.reader().open(&path).unwrap_err().to_string();
        assert!(
            e.contains("too many directories deep") && e.ends_with('…'),
            "{e}"
        );
    }

    #[test]
    fn an_archive_with_a_damaged_header_is_not_taken_for_a_whole_one() {
        let fake = Fake::new();
        let path = fake.tarball("a", &[("f", "x")]);
        // Unlike a name it cannot show, for which it says it failed.
        let odd = "f: Pathname can't be converted from UTF-8 to current locale.";
        fake.set("a", "warn", odd);
        for closing in ["", "."] {
            let closing = format!("Error exit delayed from previous errors{closing}");
            fake.set("a", "fail", &closing);
            assert!(fake.reader().open(&path).is_ok(), "{closing}");
        }
        fake.set("a", "fail", "f: No space left on device");
        assert!(fake.reader().open(&path).is_err());
        std::fs::remove_file(fake.base("a").join("fail")).unwrap();
        fake.set("a", "warn", "Damaged tar archive (bad header checksum)");
        let e = fake.reader().open(&path).unwrap_err();
        assert!(
            e.to_string()
                .ends_with(": Damaged tar archive (bad header checksum)"),
            "{e}"
        );
    }

    #[test]
    fn an_archive_that_takes_too_long_is_given_up_on() {
        let fake = Fake::new();
        let path = fake.tarball("a", &[("f", "x")]);
        fake.set("a", "spin", "");
        let limits = Limits::default().with_seconds(1);
        let e = fake.reader().with_limits(limits).open(&path).unwrap_err();
        assert!(
            matches!(&e, Error::TooMuch { what } if what.contains("over 1 seconds")),
            "{e:?}"
        );
    }
}
