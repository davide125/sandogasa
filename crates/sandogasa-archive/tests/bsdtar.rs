// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The crate against the real `bsdtar`, which a packaging sandbox does
//! not have: run with `make bsdtar-test`.

use std::path::{Path, PathBuf};
use std::process::Command;

use sandogasa_archive::{Archive, Compare, Entry, Error, Format, Kind, Limits, Reader, compare};

fn bsdtar(dir: &Path, args: &[&str]) {
    let done = Command::new("bsdtar")
        .args(args)
        .current_dir(dir)
        .env("LC_ALL", "C.UTF-8")
        .status()
        .expect("bsdtar is installed");
    assert!(done.success(), "{args:?}");
}

/// What is stored in a tar made here, which can hold what no `tar`
/// would store.
enum Stored<'a> {
    File(&'a str),
    HardLink(&'a str),
    Symlink(&'a str),
    Dir,
    Pipe,
}

/// A tar in `dir` of `members`, stored as they are given.
fn tar(dir: &Path, name: &str, members: &[(&[u8], Stored)]) -> PathBuf {
    let mut out = Vec::new();
    for (path, stored) in members {
        let (kind, link, contents) = match stored {
            Stored::File(contents) => (b'0', "", *contents),
            Stored::HardLink(to) => (b'1', *to, ""),
            Stored::Symlink(to) => (b'2', *to, ""),
            Stored::Dir => (b'5', "", ""),
            Stored::Pipe => (b'6', "", ""),
        };
        let mut header = [0u8; 512];
        let mut put = |at: usize, bytes: &[u8]| header[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, path);
        put(100, b"0000755\0");
        put(108, b"0000000\0");
        put(116, b"0000000\0");
        put(124, format!("{:011o}\0", contents.len()).as_bytes());
        put(136, b"00000000000\0");
        put(148, b"        ");
        put(156, &[kind]);
        put(157, link.as_bytes());
        put(257, b"ustar\x0000");
        // An owner whose name would move the size to another column.
        put(265, b"a b 0 0");
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend(header);
        out.extend(contents.as_bytes());
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.extend([0; 1024]);
    let file = dir.join(name);
    std::fs::write(&file, out).unwrap();
    file
}

fn open(path: impl AsRef<Path>) -> Archive {
    Reader::default().open(path).unwrap()
}

fn paths(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|e| e.path.to_str().unwrap()).collect()
}

/// Every file under `dir`, links not followed.
fn on_disk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            found.extend(on_disk(&entry.path()));
        }
        found.push(entry.path());
    }
    found
}

#[test]
#[ignore = "needs bsdtar"]
fn a_cpio_and_a_tar_are_listed_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("foo-1");
    std::fs::create_dir(&src).unwrap();
    for (name, text) in [("a b", "one"), ("we[i]rd*$", "two"), ("café", "")] {
        std::fs::write(src.join(name), text).unwrap();
    }
    std::os::unix::fs::symlink("a b", src.join("link")).unwrap();
    std::fs::hard_link(src.join("a b"), src.join("z")).unwrap();
    for (name, compress, format, read_as) in [
        ("foo.cpio.gz", "-czf", "--format=newc", Format::Cpio),
        ("foo.tar.bz2", "-cjf", "--format=ustar", Format::Tar),
        ("foo.tar.xz", "-cJf", "--format=pax", Format::Tar),
        ("foo.tar", "-cf", "--format=gnutar", Format::Tar),
    ] {
        bsdtar(dir.path(), &[compress, name, format, "foo-1"]);
        let archive = open(dir.path().join(name));
        assert_eq!(archive.format(), read_as);
        assert_eq!(
            paths(archive.entries()),
            [
                "foo-1",
                "foo-1/a b",
                "foo-1/café",
                "foo-1/link",
                "foo-1/we[i]rd*$",
                "foo-1/z"
            ]
        );
        assert!(archive.left_out().is_empty());
        assert_eq!(archive.entries()[3].link.as_deref(), Some(Path::new("a b")));
        assert_eq!(archive.read("foo-1/we[i]rd*$", 3).unwrap(), b"two");
        // Each name of a hard-linked file has its contents, whichever
        // one the archive stores them under.
        assert_eq!(archive.read("foo-1/a b", 3).unwrap(), b"one");
        assert_eq!(archive.read("foo-1/z", 3).unwrap(), b"one");
    }
    let [cpio, tar] = ["foo.cpio.gz", "foo.tar.xz"].map(|n| open(dir.path().join(n)));
    let changes = compare(&cpio, &tar, &Compare::default()).unwrap();
    assert!(changes.is_same(), "{changes:?}");
    let home = dir.path().join("unpacked");
    Reader::default()
        .open_in(dir.path().join("foo.tar"), &home)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(home.join("foo-1/z")).unwrap(),
        "one"
    );
}

/// `bsdtar` reads an mtree list as an archive, and fills in what it
/// leaves out from the files it names on this machine.
#[test]
#[ignore = "needs bsdtar"]
fn a_list_of_files_on_this_machine_is_no_archive() {
    let dir = tempfile::tempdir().unwrap();
    let list = "#mtree\n./x type=file contents=/etc/passwd\n";
    for (name, contents) in [("foo.src.rpm", list), ("text", "hello\n"), ("empty", "")] {
        let path = dir.path().join(name);
        std::fs::write(&path, contents).unwrap();
        for path in [&path, &gzipped(&path)] {
            let e = Reader::default().open(path).unwrap_err();
            assert!(matches!(e, Error::NotAnArchive { .. }), "{e:?}");
        }
    }
}

fn gzipped(path: &Path) -> PathBuf {
    let out = Command::new("gzip").arg("-c").arg(path).output().unwrap();
    let zipped = path.with_extension("gz");
    std::fs::write(&zipped, out.stdout).unwrap();
    zipped
}

/// `bsdtar` has `lrzip` and others read what starts as theirs.
#[test]
#[ignore = "needs bsdtar"]
fn no_other_program_is_run() {
    let dir = tempfile::tempdir().unwrap();
    for start in [
        &b"LRZI\x00\x06"[..],
        b"\x89LZO\x00\x0d\x0a\x1a\x0a",
        b"GRZipII\x00\x02\x04:)",
    ] {
        let path = dir.path().join("foo.src.rpm");
        std::fs::write(&path, [start, &[b'a'; 600]].concat()).unwrap();
        assert!(Reader::default().open(&path).is_err());
    }
}

#[test]
#[ignore = "needs bsdtar"]
fn nothing_is_written_or_linked_outside_the_directory() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secret"), "secret").unwrap();
    let up = dir.path().display().to_string();
    let secret = format!("{up}/secret");
    for (what, members) in [
        ("up", vec![(&b"../new"[..], File("x"))]),
        (
            "through a link",
            vec![(&b"out"[..], Symlink(&up)), (b"out/new", File("x"))],
        ),
        ("a hard link up", vec![(&b"h"[..], HardLink("../secret"))]),
        (
            "a hard link by its full path",
            vec![(&b"h"[..], HardLink(&secret))],
        ),
        (
            "over a hard link",
            vec![(&b"h"[..], HardLink("../secret")), (b"h", File("new"))],
        ),
    ] {
        let path = tar(dir.path(), "evil.tar", &members);
        // Beside the secret, on the same file system.
        let into = dir.path().join("into");
        let opened = Reader::default().open_in(path, &into);
        assert!(opened.is_err(), "{what}: {opened:?}");
        assert!(!into.exists(), "{what}");
        let mut left = paths_in(dir.path());
        left.sort();
        assert_eq!(left, ["evil.tar", "secret"], "{what}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret");
    }
}

fn paths_in(dir: &Path) -> Vec<String> {
    let names = on_disk(dir).into_iter();
    names
        .map(|p| p.strip_prefix(dir).unwrap().display().to_string())
        .collect()
}

/// Links `bsdtar` leaves behind, some of which its own mtree listing
/// does not show.
#[test]
#[ignore = "needs bsdtar"]
fn no_link_out_stays_whatever_the_archive_calls_it() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    let path = tar(
        dir.path(),
        "evil.tar",
        &[
            // A link, then a directory of the same name.
            (b"s", Symlink("x")),
            (b"s", Dir),
            (b"s/hidden", Symlink("/etc/passwd")),
            // Another name of a link, and of a pipe.
            (b"a", Symlink("/etc/passwd")),
            (b"b", HardLink("a")),
            (b"p", Pipe),
            (b"q", HardLink("p")),
            // Names that are not UTF-8.
            (b"l\xe9", Symlink("/etc/passwd")),
            (b"p\xe9", Pipe),
            (b"f\xe9", File("x")),
            (b"ok", Symlink("f")),
        ],
    );
    let archive = open(path);
    assert_eq!(archive.left_out().len(), 7);
    assert_eq!(archive.entries().len(), 3, "{:?}", archive.entries());
    for path in on_disk(archive.dir()) {
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(
            meta.is_dir() || meta.is_file() || path.ends_with("ok"),
            "{path:?}"
        );
    }
    let odd = archive
        .entries()
        .iter()
        .find(|e| e.kind == Kind::File)
        .unwrap();
    assert_eq!(archive.read(&odd.path, 9).unwrap(), b"x");
}

#[test]
#[ignore = "needs bsdtar"]
fn a_name_stored_twice_reads_as_the_file_that_is_unpacked() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    let twice = [
        (&b"foo.spec"[..], File("first")),
        (b"./foo.spec", File("second")),
    ];
    let archive = open(tar(dir.path(), "two.tar", &twice));
    let read = archive.read("foo.spec", 9).unwrap();
    assert_eq!(read, b"second");
    assert_eq!(std::fs::read(archive.dir().join("foo.spec")).unwrap(), read);
}

#[test]
#[ignore = "needs bsdtar"]
fn an_archive_is_measured_by_all_it_stores() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    // Each copy stays, under another name, once the next replaces it.
    let copy = "x".repeat(1000);
    let names: Vec<String> = (0..20).map(|n| format!("h{n}")).collect();
    let members: Vec<(&[u8], Stored)> = names
        .iter()
        .flat_map(|h| [(&b"f"[..], File(&copy)), (h.as_bytes(), HardLink("f"))])
        .collect();
    let path = tar(dir.path(), "copies.tar", &members);
    let within = |bytes: u64| Reader::default().with_limits(Limits::default().with_bytes(bytes));
    let e = within(19_999).open(&path).unwrap_err();
    assert!(
        e.to_string().ends_with("unpacks to more than 19999 bytes"),
        "{e}"
    );
    within(20_000).open(&path).unwrap();
    // A small file of a huge one.
    let huge = std::fs::File::create(dir.path().join("huge")).unwrap();
    huge.set_len(200 << 20).unwrap();
    bsdtar(dir.path(), &["-czf", "huge.tar.gz", "huge"]);
    let e = within(100 << 20)
        .open(dir.path().join("huge.tar.gz"))
        .unwrap_err();
    assert!(matches!(e, Error::TooMuch { .. }), "{e:?}");
}

/// What unpacks to more than it lists, or takes more to remove than to
/// make.
#[test]
#[ignore = "needs bsdtar"]
fn what_is_not_listed_as_a_file_is_counted_too() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    // A file 200,000 directories deep, under one GNU long name.
    let deep = format!("{}f", "a/".repeat(200_000));
    let long: [(&[u8], Stored); 1] = [(b"././@LongLink", File(&deep))];
    let path = tar(dir.path(), "deep.tar", &long);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[156] = b'L';
    fix_sum(&mut bytes);
    bytes.truncate(bytes.len() - 1024);
    bytes.extend(std::fs::read(tar(dir.path(), "f.tar", &[(b"f", File("x"))])).unwrap());
    std::fs::write(&path, bytes).unwrap();
    let e = Reader::default().open(&path).unwrap_err();
    assert!(e.to_string().contains("too many directories deep"), "{e}");

    // Directories no line of the listing is about.
    let names: Vec<String> = (0..10).map(|n| format!("{n}/a/b/c/d/f")).collect();
    let members: Vec<(&[u8], Stored)> = names.iter().map(|n| (n.as_bytes(), File("x"))).collect();
    let path = tar(dir.path(), "dirs.tar", &members);
    let within = |files| Reader::default().with_limits(Limits::default().with_files(files));
    assert!(matches!(within(59).open(&path), Err(Error::TooMuch { .. })));
    assert_eq!(within(60).open(&path).unwrap().entries().len(), 60);

    // A file whose mode does not say it is one, which is unpacked as one.
    let odd = cpio(dir.path(), "odd.cpio", 0o644, "x");
    let e = Reader::default().open(odd).unwrap_err();
    assert!(e.to_string().contains("of an unknown kind"), "{e}");
    let device = cpio(dir.path(), "device.cpio", 0o020_644, "");
    let e = Reader::default().open(device).unwrap_err();
    assert!(e.to_string().contains("it holds a device"), "{e}");
    assert_eq!(
        open(cpio(dir.path(), "ok.cpio", 0o100_644, "x"))
            .entries()
            .len(),
        1
    );
}

/// Set a tar header's sum again after changing it.
fn fix_sum(header: &mut [u8]) {
    header[148..156].copy_from_slice(b"        ");
    let sum: u32 = header[..512].iter().map(|b| u32::from(*b)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

/// A cpio of one file `f`, of any mode.
fn cpio(dir: &Path, name: &str, mode: u32, contents: &str) -> PathBuf {
    let mut out = Vec::new();
    for (path, mode, contents) in [("f", mode, contents), ("TRAILER!!!", 0, "")] {
        out.extend(b"070701");
        let sizes = [1, mode, 0, 0, 1, 0, contents.len() as u32, 0, 0, 1, 3];
        for field in sizes.into_iter().chain([path.len() as u32 + 1, 0]) {
            out.extend(format!("{field:08x}").as_bytes());
        }
        out.extend(path.as_bytes());
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(contents.as_bytes());
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let file = dir.join(name);
    std::fs::write(&file, out).unwrap();
    file
}

#[test]
#[ignore = "needs bsdtar"]
fn a_tar_with_a_damaged_header_is_not_opened_without_its_file() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    let three = [(&b"a"[..], File("1")), (b"b", File("2")), (b"c", File("3"))];
    let path = tar(dir.path(), "three.tar", &three);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[1024] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    let e = Reader::default().open(&path).unwrap_err();
    assert!(e.to_string().contains("Damaged tar archive"), "{e}");
}

/// A directory the archive makes read-only, in one that then fails.
#[test]
#[ignore = "needs bsdtar"]
fn nothing_is_left_of_an_archive_that_fails() {
    use Stored::*;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = tar(
        dir.path(),
        "shut.tar",
        &[(b"d", Dir), (b"d/f", File("x")), (b"../up", File("x"))],
    );
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[100..108].copy_from_slice(b"0000555\0");
    fix_sum(&mut bytes[..512]);
    std::fs::write(&path, &bytes).unwrap();
    assert!(
        Reader::default()
            .open_in(&path, &dir.path().join("into"))
            .is_err()
    );
    assert_eq!(paths_in(dir.path()), ["shut.tar"]);
    // Without what fails, it is opened, and removed in the end.
    bytes.truncate(3 * 512);
    bytes.extend([0; 1024]);
    std::fs::write(&path, &bytes).unwrap();
    let archive = open(&path);
    let home = archive.dir().parent().unwrap().to_path_buf();
    let mode = std::fs::metadata(&home).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "nobody else can read it");
    drop(archive);
    assert!(!home.exists());
}

/// A file inside whose name is not UTF-8 must not be mistaken for the
/// one its name is shown as.
#[test]
#[ignore = "needs bsdtar"]
fn an_archive_inside_is_the_one_of_that_very_name() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    let inner = |text: &str| {
        let path = tar(dir.path(), "inner.tar", &[(b"f", File(text))]);
        String::from_utf8(std::fs::read(path).unwrap()).unwrap()
    };
    let (one, two) = (inner("one"), inner("two"));
    let outer = |name: &str, contents: &str| {
        let decoy = "f\u{fffd}.tar".as_bytes();
        let members = [(&b"f\xe9.tar"[..], File(contents)), (decoy, File(&one))];
        open(tar(dir.path(), name, &members))
    };
    let (old, new) = (outer("old.tar", &one), outer("new.tar", &two));
    let changes = compare(&old, &new, &Compare::default().with_inside(1)).unwrap();
    assert_eq!(changes.changed.len(), 1);
    let inside = changes.changed[0]
        .inside
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap();
    assert_eq!(inside.changed.len(), 1, "{inside:?}");
}

/// Every compression `bsdtar` reads by itself is looked for inside.
#[test]
#[ignore = "needs bsdtar"]
fn an_archive_inside_is_found_whatever_it_is_compressed_with() {
    let dir = tempfile::tempdir().unwrap();
    for (name, args) in [
        ("gz", &["-z"][..]),
        ("bz2", &["-j"]),
        ("xz", &["-J"]),
        ("lzma", &["--lzma"]),
        ("zst", &["--zstd"]),
        ("lz4", &["--lz4"]),
        ("Z", &["-Z"]),
        ("lz", &["--lzip"]),
        ("v7", &["--format=v7tar"]),
        ("cpio", &["--format=newc"]),
        ("odc", &["--format=odc"]),
        ("bin", &["--format=bin"]),
    ] {
        let outer: Vec<Archive> = ["1", "22"]
            .iter()
            .map(|text| {
                std::fs::write(dir.path().join("f"), text).unwrap();
                bsdtar(dir.path(), &[args, &["-cf", "inner", "f"]].concat());
                bsdtar(dir.path(), &["-cf", "outer.tar", "inner"]);
                open(dir.path().join("outer.tar"))
            })
            .collect();
        let changes = compare(&outer[0], &outer[1], &Compare::default().with_inside(1)).unwrap();
        let inside = &changes.changed[0].inside;
        assert!(
            matches!(inside, Some(Ok(c)) if c.changed.len() == 1),
            "{name}: {inside:?}"
        );
    }
}

#[test]
#[ignore = "needs bsdtar"]
fn a_link_that_goes_out_and_back_in_does_not_stay() {
    use Stored::*;
    let dir = tempfile::tempdir().unwrap();
    // `files` is what the directory is called while it is unpacked.
    let members = [
        (&b"secret"[..], File("x")),
        (b"x", Symlink("../files/secret")),
        (b"all", Symlink("../files")),
        (b"ok", Symlink("secret")),
    ];
    let path = tar(dir.path(), "back.tar", &members);
    let archive = Reader::default()
        .open_in(path, &dir.path().join("d"))
        .unwrap();
    assert_eq!(paths(archive.left_out()), ["all", "x"]);
    assert_eq!(paths(archive.entries()), ["ok", "secret"]);
}

#[test]
#[ignore = "needs bsdtar"]
fn a_directory_that_was_there_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = tar(dir.path(), "a.tar", &[(b"f", Stored::File("x"))]);
    let into = dir.path().join("private");
    std::fs::create_dir(&into).unwrap();
    std::fs::set_permissions(&into, private()).unwrap();
    Reader::default().open_in(path, &into).unwrap();
    assert_eq!(
        std::fs::metadata(&into).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

fn private() -> std::fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    // check-stand-ins: allow (a directory, not a stand-in)
    std::fs::Permissions::from_mode(0o700)
}

/// GNU tar's pax format says names are UTF-8 when they are not.
#[test]
#[ignore = "needs bsdtar"]
fn a_name_in_another_encoding_does_not_fail_the_rest() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("s");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join(std::ffi::OsStr::from_bytes(b"f\xe9")), "x").unwrap();
    std::fs::write(src.join("plain"), "y").unwrap();
    let made = Command::new("tar")
        .args(["--format=posix", "-cf", "s.tar", "s"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(made.success());
    let archive = open(dir.path().join("s.tar"));
    assert_eq!(archive.entries().len(), 3);
    assert_eq!(archive.read("s/plain", 1).unwrap(), b"y");
}

/// Paths too long to give permissions back to by name.
#[test]
#[ignore = "needs bsdtar"]
fn a_path_too_long_to_clean_up_is_refused_first() {
    let dir = tempfile::tempdir().unwrap();
    let name = "n".repeat(250);
    let long = format!("{}f", format!("{name}/").repeat(16));
    let src = dir.path().join("list");
    std::fs::write(
        &src,
        format!("#mtree\n./{long} type=file mode=644 size=0\n"),
    )
    .unwrap();
    bsdtar(dir.path(), &["-cf", "long.tar", "--format=pax", "@list"]);
    let e = Reader::default()
        .open(dir.path().join("long.tar"))
        .unwrap_err();
    assert!(e.to_string().contains("too many directories deep"), "{e}");
}
