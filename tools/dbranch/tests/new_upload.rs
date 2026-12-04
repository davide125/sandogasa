// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch update --stage upload` for an upload that goes through
//! NEW, against stub `rmadison`, `debsign` and `dput`. Each run's
//! `PATH` holds only the stubs and git, so nothing reaches the network
//! or the archive, and `HOME` points at a fixture pbuilder result
//! directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const VERSION: &str = "0.3.2-1";

/// A packaging repository for fnlfmt, its source `.changes` beside it,
/// and, when `binary_changes` is given, pbuilder's binary-including
/// `.changes` with that content under `HOME`.
fn fixture(binary_changes: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("fnlfmt");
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
    git(&["init", "-q", "-b", "debian/unstable"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "user.email", "t@x"]);
    git(&["config", "commit.gpgsign", "false"]);
    std::fs::write(
        p.join("debian/changelog"),
        format!(
            "fnlfmt ({VERSION}) unstable; urgency=medium\n\n  * Initial release.\n\n \
             -- M <m@x>  Wed, 17 Jun 2026 17:28:43 +0100\n"
        ),
    )
    .unwrap();
    std::fs::write(
        p.join("debian/control"),
        "Source: fnlfmt\n\nPackage: fnlfmt\nArchitecture: all\n\n\
         Package: libfnlfmt2\nArchitecture: any\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    std::fs::write(
        dir.path().join(format!("fnlfmt_{VERSION}_source.changes")),
        "Files:\n fnlfmt_0.3.2.orig.tar.gz\n",
    )
    .unwrap();
    if let Some(content) = binary_changes {
        let result = dir.path().join("pbuilder/testing_result");
        std::fs::create_dir_all(&result).unwrap();
        std::fs::write(
            result.join(format!("fnlfmt_{VERSION}_amd64.changes")),
            content,
        )
        .unwrap();
    }
    dir
}

/// Stub tools appending their arguments to `calls`, with `rmadison`
/// printing `archive` and exiting with `rmadison_exit`, plus git.
fn stubs(state: &Path, archive: &str, rmadison_exit: i32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let calls = state.join("calls");
    let calls = calls.display();
    let tools = [
        (
            "rmadison",
            format!("echo \"rmadison $*\" >> {calls}\nprintf '{archive}'\nexit {rmadison_exit}"),
        ),
        ("debsign", format!("echo \"debsign $*\" >> {calls}")),
        ("dput", format!("echo \"dput $*\" >> {calls}")),
        ("dpkg", "echo amd64".to_string()),
    ];
    for (name, body) in tools {
        let path = dir.path().join(name);
        sandogasa_config::test_support::install_stand_in(&path, &format!("#!/bin/sh\n{body}\n"));
    }
    std::os::unix::fs::symlink(which("git"), dir.path().join("git")).unwrap();
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Run `dbranch update --stage upload --upload-target ftp-master` with
/// `extra` arguments, returning success, the combined output and the
/// stub calls. The explicit target keeps the run off the Debian-host
/// check, which the CI host would fail.
fn upload(
    dir: &tempfile::TempDir,
    archive: &str,
    rmadison_exit: i32,
    extra: &[&str],
) -> (bool, String, String) {
    let bin = stubs(dir.path(), archive, rmadison_exit);
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "update",
            "--stage",
            "upload",
            "--upload-target",
            "ftp-master",
        ])
        .args(extra)
        .current_dir(dir.path().join("fnlfmt"))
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

/// What the archive lists for fnlfmt once it has been accepted.
const KNOWN: &str = "fnlfmt | 0.3.1-1 | unstable | source, all\\n\
                     libfnlfmt2 | 0.3.1-1 | unstable | amd64\\n";

/// A binary-including `.changes` offering the orig tarball.
const ORIG: &str = "Files:\n fnlfmt_0.3.2.orig.tar.gz\n";

fn binary_changes(dir: &tempfile::TempDir) -> String {
    dir.path()
        .join(format!(
            "pbuilder/testing_result/fnlfmt_{VERSION}_amd64.changes"
        ))
        .display()
        .to_string()
}

#[test]
fn a_new_package_uploads_the_binaries_with_the_orig() {
    let dir = fixture(Some(ORIG));
    let (ok, out, calls) = upload(&dir, "", 0, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "new to the archive: source package fnlfmt; binary packages fnlfmt, libfnlfmt2"
        ),
        "{out}"
    );
    let changes = binary_changes(&dir);
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(
        calls,
        [
            "rmadison -u debian -s unstable,experimental fnlfmt libfnlfmt2",
            &format!("debsign {changes}"),
            &format!("dput ftp-master {changes}"),
        ]
    );
}

#[test]
fn a_new_binary_alone_suggests_experimental() {
    let dir = fixture(Some(ORIG));
    let archive = "fnlfmt | 0.3.1-1 | unstable | source, all\\n";
    let (ok, out, calls) = upload(&dir, archive, 0, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("new to the archive: binary package libfnlfmt2"),
        "{out}"
    );
    assert!(out.contains("experimental"), "{out}");
    assert!(calls.contains("dput ftp-master /"), "{calls}");
}

#[test]
fn a_known_package_stays_source_only() {
    let dir = fixture(None);
    let (ok, out, calls) = upload(&dir, KNOWN, 0, &[]);
    assert!(ok, "{out}");
    assert!(!calls.contains("debsign"), "{calls}");
    assert!(
        calls.contains(&format!(
            "dput ftp-master ../fnlfmt_{VERSION}_source.changes"
        )),
        "{calls}"
    );
}

#[test]
fn with_binaries_includes_them_for_a_known_package() {
    let dir = fixture(Some(ORIG));
    let (ok, out, calls) = upload(&dir, KNOWN, 0, &["--with-binaries"]);
    assert!(ok, "{out}");
    assert!(out.contains("as --with-binaries asks"), "{out}");
    assert!(
        calls.contains(&format!("dput ftp-master {}", binary_changes(&dir))),
        "{calls}"
    );
}

#[test]
fn a_failed_check_stays_source_only_and_says_so() {
    let dir = fixture(None);
    let (ok, out, calls) = upload(&dir, "", 1, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("rmadison failed (exit 1)"), "{out}");
    assert!(out.contains("--with-binaries"), "{out}");
    assert!(calls.contains("_source.changes"), "{calls}");
}

#[test]
fn a_new_package_without_a_build_names_the_build_stage() {
    let dir = fixture(None);
    let (ok, out, calls) = upload(&dir, "", 0, &[]);
    assert!(!ok);
    assert!(out.contains("no binary .changes for fnlfmt"), "{out}");
    assert!(out.contains("--stage build,upload"), "{out}");
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn the_binary_changes_must_carry_the_orig() {
    let dir = fixture(Some("Files:\n fnlfmt_0.3.2-1.dsc\n"));
    let (ok, out, calls) = upload(&dir, "", 0, &[]);
    assert!(!ok);
    assert!(out.contains("offers no orig tarball"), "{out}");
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn a_dry_run_shows_the_check_without_running_it() {
    let dir = fixture(None);
    let (ok, out, calls) = upload(&dir, "", 0, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("rmadison -u debian -s unstable,experimental fnlfmt libfnlfmt2"),
        "{out}"
    );
    assert!(out.contains("--dry-run doesn't run the check"), "{out}");
    assert!(calls.is_empty(), "{calls}");

    let (ok, out, _) = upload(&dir, "", 0, &["--dry-run", "--with-binaries"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(&format!("debsign {}", binary_changes(&dir))),
        "{out}"
    );
    // The default build suite is testing, which is not what an upload
    // to the archive is built against.
    assert!(out.contains("--build-suite unstable"), "{out}");
}

#[test]
fn an_output_that_is_not_rows_stays_source_only() {
    let dir = fixture(None);
    let (ok, out, calls) = upload(&dir, "<html>502</html>\\n", 0, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("not archive rows"), "{out}");
    assert!(calls.contains("_source.changes"), "{calls}");
}

#[test]
fn a_dput_default_other_than_the_archive_is_not_checked() {
    let dir = fixture(None);
    std::fs::write(
        dir.path().join(".dput.cf"),
        "[DEFAULT]\ndefault_host_main = mentors\n",
    )
    .unwrap();
    let bin = stubs(dir.path(), "", 0);
    // dput's default target, so --dry-run to stay clear of the Debian
    // host check.
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--stage", "upload", "--dry-run"])
        .current_dir(dir.path().join("fnlfmt"))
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
    assert!(!text.contains("rmadison"), "{text}");
    assert!(
        text.contains("dput ../fnlfmt_0.3.2-1_source.changes"),
        "{text}"
    );

    // Without that setting, dput's default is the archive.
    std::fs::remove_file(dir.path().join(".dput.cf")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--stage", "upload", "--dry-run"])
        .current_dir(dir.path().join("fnlfmt"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("rmadison"), "{text}");
}
