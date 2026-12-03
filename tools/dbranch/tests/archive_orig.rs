// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch update --stage source,upload` for an upload that leaves the
//! orig tarball out: the build has to use the archive's own orig.
//! Stub `rmadison`, `curl`, `debuild` and `dput`, with the real `git`,
//! `mv` and `sha256sum`, so nothing reaches the network or the archive.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The archive's orig for libfoo 1.0, as the stub pool serves it.
const ARCHIVE_ORIG: &str = "the archive's tarball\n";

fn sha256(data: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    std::fs::write(&path, data).unwrap();
    let out = Command::new("sha256sum").arg(&path).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

/// A libfoo packaging repository at 1.0-1.1, inside a directory that
/// also holds the stubs' state.
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("libfoo");
    std::fs::create_dir_all(p.join("debian")).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(p)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q", "-b", "debian/latest"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "user.email", "t@x"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(
        p.join("debian/changelog"),
        "libfoo (1.0-1.1) unstable; urgency=medium\n\n  * Fix.\n\n \
         -- Foo Maintainer <foo@x>  Fri, 13 Nov 2026 21:19:42 +0000\n",
    )
    .unwrap();
    std::fs::write(
        p.join("debian/control"),
        "Source: libfoo\nMaintainer: Foo Maintainer <foo@x>\n\nPackage: libfoo\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    // What the archive has: libfoo 1.0-1, with an .xz orig.
    std::fs::write(
        dir.path().join("rmadison.out"),
        "libfoo | 1.0-1 | unstable | source, amd64\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("archive.dsc"),
        format!(
            "Format: 3.0 (quilt)\nSource: libfoo\nVersion: 1.0-1\nChecksums-Sha256:\n \
             {} 22 libfoo_1.0.orig.tar.xz\n \
             0000000000000000000000000000000000000000000000000000000000000000 9 libfoo_1.0-1.debian.tar.xz\n",
            sha256(ARCHIVE_ORIG)
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("download.out"), ARCHIVE_ORIG).unwrap();
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Stubs reading their answers from `state` and appending their calls
/// to `state/calls`, plus the real git, mv and sha256sum.
fn stubs(state: &Path) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let s = state.display();
    let tools = [
        (
            "rmadison",
            format!(
                "echo \"rmadison $*\" >> {s}/calls\nwhile read -r l; do echo \"$l\"; done < {s}/rmadison.out"
            ),
        ),
        (
            // curl -o PATH URL downloads; curl URL prints the .dsc.
            "curl",
            format!(
                "echo \"curl $*\" >> {s}/calls\n\
                 out=; prev=\n\
                 for a; do [ \"$prev\" = -o ] && out=$a; prev=$a; done\n\
                 if [ -n \"$out\" ]; then\n\
                 while IFS= read -r l; do echo \"$l\"; done < {s}/download.out > \"$out\"\n\
                 else\n\
                 while IFS= read -r l; do echo \"$l\"; done < {s}/archive.dsc\n\
                 fi"
            ),
        ),
        (
            "debuild",
            format!(
                "echo \"debuild $*\" >> {s}/calls\necho changes > ../libfoo_1.0-1.1_source.changes"
            ),
        ),
        ("dput", format!("echo \"dput $*\" >> {s}/calls")),
    ];
    for (name, body) in tools {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for real in ["git", "mv", "sha256sum"] {
        std::os::unix::fs::symlink(which(real), dir.path().join(real)).unwrap();
    }
    dir
}

/// Run `dbranch update --stage source,upload --upload-target
/// ftp-master` with `extra` arguments (the explicit target keeps the
/// run off the Debian-host check); success, output and the calls.
fn run(dir: &tempfile::TempDir, extra: &[&str]) -> (bool, String, String) {
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "update",
            "--stage",
            "source,upload",
            "--upload-target",
            "ftp-master",
        ])
        .args(extra)
        .current_dir(dir.path().join("libfoo"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text, calls)
}

#[test]
fn another_orig_is_set_aside_for_the_archive_s() {
    let dir = fixture();
    // pristine-tar's .tar.gz, where the archive has .tar.xz.
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    let (ok, out, calls) = run(&dir, &["--yes"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("The archive has libfoo_1.0.orig.tar.xz"),
        "{out}"
    );
    assert!(
        out.contains("this build would use libfoo_1.0.orig.tar.gz"),
        "{out}"
    );
    // Kept, not deleted; the archive's downloaded beside it.
    assert!(
        dir.path()
            .join("libfoo_1.0.orig.tar.gz.dbranch-replaced")
            .exists()
    );
    assert!(!dir.path().join("libfoo_1.0.orig.tar.gz").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("libfoo_1.0.orig.tar.xz")).unwrap(),
        ARCHIVE_ORIG
    );
    assert!(
        calls.contains(
            "curl -fsSL --max-time 300 -o ../libfoo_1.0.orig.tar.xz.dbranch-download \
             https://deb.debian.org/debian/pool/main/libf/libfoo/libfoo_1.0.orig.tar.xz"
        ),
        "{calls}"
    );
    // The download comes before the build, and the upload after it.
    let debuild = calls.find("debuild").unwrap();
    assert!(
        calls.find("-o ../libfoo_1.0.orig.tar.xz").unwrap() < debuild,
        "{calls}"
    );
    assert!(calls.find("dput").unwrap() > debuild, "{calls}");
}

#[test]
fn the_archive_s_orig_is_left_alone() {
    let dir = fixture();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.xz"), ARCHIVE_ORIG).unwrap();
    let (ok, out, calls) = run(&dir, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("libfoo_1.0.orig.tar.xz is the archive's orig tarball"),
        "{out}"
    );
    assert!(!calls.contains(" -o "), "{calls}");
    assert!(calls.contains("dput"), "{calls}");
}

#[test]
fn without_a_terminal_or_yes_it_stops_with_the_commands() {
    let dir = fixture();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    let (ok, out, calls) = run(&dir, &[]);
    assert!(!ok);
    assert!(
        out.contains("mv ../libfoo_1.0.orig.tar.gz ../libfoo_1.0.orig.tar.gz.dbranch-replaced"),
        "{out}"
    );
    assert!(
        out.contains("curl -fsSL --max-time 300 -o ../libfoo_1.0.orig.tar.xz"),
        "{out}"
    );
    assert!(!calls.contains("debuild"), "{calls}");
    assert!(!calls.contains("dput"), "{calls}");
    assert!(dir.path().join("libfoo_1.0.orig.tar.gz").exists());
}

#[test]
fn a_new_upstream_version_is_not_compared() {
    let dir = fixture();
    std::fs::write(
        dir.path().join("rmadison.out"),
        "libfoo | 0.9-1 | unstable | source, amd64\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    let (ok, out, calls) = run(&dir, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("The archive has"), "{out}");
    assert!(!calls.contains("curl"), "{calls}");
    assert!(calls.contains("dput"), "{calls}");
}

#[test]
fn a_download_with_the_wrong_checksum_stops_the_upload() {
    let dir = fixture();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    std::fs::write(dir.path().join("download.out"), "something else\n").unwrap();
    let (ok, out, calls) = run(&dir, &["--yes"]);
    assert!(!ok);
    assert!(
        out.contains("does not have the checksum the archive's .dsc lists"),
        "{out}"
    );
    assert!(!calls.contains("debuild"), "{calls}");
    // The bad download is removed, and ours was never moved.
    assert!(out.contains("this build's orig is untouched"), "{out}");
    assert!(dir.path().join("libfoo_1.0.orig.tar.gz").exists());
    assert!(
        !dir.path()
            .join("libfoo_1.0.orig.tar.gz.dbranch-replaced")
            .exists()
    );
    assert!(!dir.path().join("libfoo_1.0.orig.tar.xz").exists());
    assert!(
        !dir.path()
            .join("libfoo_1.0.orig.tar.xz.dbranch-download")
            .exists()
    );
}

#[test]
fn an_earlier_copy_set_aside_is_kept_and_a_stale_signature_goes_too() {
    let dir = fixture();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz.asc"), "sig\n").unwrap();
    std::fs::write(
        dir.path().join("libfoo_1.0.orig.tar.gz.dbranch-replaced"),
        "an earlier run's\n",
    )
    .unwrap();
    let (ok, out, _) = run(&dir, &["--yes"]);
    assert!(ok, "{out}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("libfoo_1.0.orig.tar.gz.dbranch-replaced"))
            .unwrap(),
        "an earlier run's\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("libfoo_1.0.orig.tar.gz.dbranch-replaced.1"))
            .unwrap(),
        "ours\n"
    );
    assert!(
        dir.path()
            .join("libfoo_1.0.orig.tar.gz.asc.dbranch-replaced")
            .exists()
    );
    assert!(!dir.path().join("libfoo_1.0.orig.tar.gz.asc").exists());
}

#[test]
fn a_source_package_built_earlier_is_rebuilt_with_the_archive_s_orig() {
    let dir = fixture();
    std::fs::write(dir.path().join("libfoo_1.0.orig.tar.gz"), "ours\n").unwrap();
    // Built by an earlier `--stage source`, naming the .gz.
    std::fs::write(
        dir.path().join("libfoo_1.0-1.1.dsc"),
        format!(
            "Format: 3.0 (quilt)\nSource: libfoo\nVersion: 1.0-1.1\nChecksums-Sha256:\n \
             {} 5 libfoo_1.0.orig.tar.gz\n",
            sha256("ours\n")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("libfoo_1.0-1.1_source.changes"),
        "changes\n",
    )
    .unwrap();
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "update",
            "--stage",
            "upload",
            "--upload-target",
            "ftp-master",
            "--yes",
        ])
        .current_dir(dir.path().join("libfoo"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("names another orig tarball than the archive's; rebuilding"),
        "{text}"
    );
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    let debuild = calls.find("debuild").expect("rebuilt");
    assert!(calls.find("dput").unwrap() > debuild, "{calls}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("libfoo_1.0.orig.tar.xz")).unwrap(),
        ARCHIVE_ORIG
    );
}
