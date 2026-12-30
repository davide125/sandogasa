# sandogasa-archive

Lists, reads, unpacks and compares the files in package archives,
whatever format is inside.

An RPM or SRPM holds a cpio, and a source tarball or a `.crate` a tar,
each compressed in one of several ways. A tool that wants a spec out of
an SRPM, or to know what changed between two of them, needn't know:

```rust,no_run
use sandogasa_archive::{Compare, Reader, compare};

let reader = Reader::default();
let old = reader.open("foo-1.0-1.fc46.src.rpm")?;
let new = reader.open("foo-1.0-2.fc46.src.rpm")?;

// One file, of up to 1 MiB.
let spec = new.read("foo.spec", 1 << 20)?;

// What changed, and what changed in the tarball or crate inside.
let changes = compare(&old, &new, &Compare::default().with_inside(1))?;
for change in &changes.changed {
    println!("{} changed", change.new.path.display());
}
# Ok::<(), sandogasa_archive::Error>(())
```

- **`Reader::open`** unpacks an archive into a temporary directory that
  goes with it, and **`Reader::open_in`** into one that stays.
- **`Archive::entries`** lists the files, with their type, size and link
  target.
- **`Archive::read`** gives one file, up to a size, and
  **`Archive::dir`** the directory they are all in.
- **`compare`** tells which files were added, removed and changed. It can
  leave out the one directory a tarball has everything in, so that
  `foo-1.0/README` and `foo-1.1/README` are the same file, and look into
  the changed archives inside. Permissions are not compared, as an SRPM's
  follow the umask of whoever built it.

What the files mean is left to the caller. For an RPM's header, see
`sandogasa-pkgref`.

## Untrusted archives

An archive may come from anyone, such as an SRPM linked on a review bug:

- Nothing in it is run, and `bsdtar` is kept from running other programs
  on it, as it would for some compressions.
- It is unpacked once, and what it holds is read from the disk, never
  from a listing: an archive can list one thing and unpack to another.
- Opening fails on a path that leads outside the directory, on a device,
  and on a tar with a damaged header, which `bsdtar` passes over.
  Symbolic links that lead out of the directory are not left there, nor
  are pipes: `Archive::left_out` lists them.
- `Limits` bound the size and number of its files, the directories on the
  way to them included, and the processor time spent on it, since a few
  megabytes can unpack to any size. The archives inside one, when they
  are compared, get as much between them.
- A temporary directory can be read by its owner alone.
- Only the formats below are opened. `bsdtar` reads others, among them a
  list of files (mtree) that can name any file on this machine.

## Formats

| Format | Holds | |
|---|---|---|
| RPM, SRPM | a cpio | supported, but for v6 packages |
| `.crate`, source tarball | a tar | supported |
| `.deb` | an ar with two tars | planned |
| Debian source package | tarballs and a diff, listed in a `.dsc` | planned |

`bsdtar` 3.8.9 cannot read an RPM in the v6 format, which `rpmbuild` makes
when asked to. Opening one says so.

The planned ones come when a tool needs them, and `Format` is
non-exhaustive so that they break no caller. A Debian source package will
be shown as the files it ships, with its patches not applied: only
`dpkg-source` does that right.

## External tools

- `bsdtar`: `sudo dnf install bsdtar` on Fedora and EL, `sudo apt install
  libarchive-tools` on Debian and Ubuntu. `TOOL` has it as
  `sandogasa_cli::require_tools` takes it.

Most tests use a stand-in for it. `make bsdtar-test` runs the ones that
need the real one, with archives made to break out of their directory.

## License

This project is licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
