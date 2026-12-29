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
        let result = dir.path().join("pbuilder/unstable_result");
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
            "pbuilder/unstable_result/fnlfmt_{VERSION}_amd64.changes"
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
fn a_new_package_built_against_testing_is_not_uploaded() {
    let dir = fixture(Some(ORIG));
    let results = dir.path().join("pbuilder");
    std::fs::rename(
        results.join("unstable_result"),
        results.join("testing_result"),
    )
    .unwrap();
    let (ok, out, calls) = upload(&dir, "", 0, &[]);
    assert!(!ok);
    assert!(out.contains("was against testing"), "{out}");
    assert!(out.contains("--stage build,upload"), "{out}");
    assert!(!calls.contains("dput"), "{calls}");

    // Asked for by name, they are uploaded, with a warning.
    let (ok, out, calls) = upload(&dir, "", 0, &["--build-suite", "testing"]);
    assert!(ok, "{out}");
    assert!(out.contains("should be built against unstable"), "{out}");
    assert!(calls.contains("testing_result"), "{calls}");
}

#[test]
fn an_upload_finds_a_build_under_unstables_other_name() {
    let dir = fixture(Some(ORIG));
    let results = dir.path().join("pbuilder");
    std::fs::rename(results.join("unstable_result"), results.join("sid_result")).unwrap();
    std::fs::write(results.join("unstable-base.tgz"), "").unwrap();
    for extra in [&[][..], &["--build-suite", "sid"]] {
        let (ok, out, calls) = upload(&dir, "", 0, extra);
        assert!(ok, "{out}");
        assert!(
            out.contains("using the build of 0.3.2-1 in ~/pbuilder/sid_result"),
            "{out}"
        );
        assert!(calls.contains("dput ftp-master"), "{calls}");
        assert!(calls.contains("sid_result"), "{calls}");
    }
}

/// Which suite's results a `--stage lint` run, with `extra` arguments,
/// reads.
fn linted(dir: &tempfile::TempDir, extra: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--dry-run", "--stage", "lint"])
        .args(extra)
        .current_dir(dir.path().join("fnlfmt"))
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    let line = text.lines().find(|l| l.contains("lintian -I")).unwrap();
    let (path, _) = line.split_once("_result/").unwrap();
    path.rsplit('/').next().unwrap().to_string()
}

#[test]
fn lint_reads_the_newest_build_whichever_run_made_it() {
    let dir = fixture(Some(ORIG));
    // Built by a run that uploads, linted by one that doesn't.
    assert_eq!(linted(&dir, &[]), "unstable");
    assert_eq!(linted(&dir, &["--build-suite", "testing"]), "testing");

    // Then by a scratch build, linted by a source-only upload.
    let results = dir.path().join("pbuilder");
    let changes = format!("fnlfmt_{VERSION}_amd64.changes");
    std::fs::create_dir(results.join("testing_result")).unwrap();
    std::fs::write(results.join("testing_result").join(&changes), ORIG).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(results.join("unstable_result").join(&changes))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(linted(&dir, &[]), "testing");
    let upload = ["--stage", "upload", "--upload-target", "ftp-master"];
    assert_eq!(linted(&dir, &upload), "testing");
    // An upload of the binaries takes, and lints, unstable's.
    let binaries = [&upload[..], &["--with-binaries"]].concat();
    assert_eq!(linted(&dir, &binaries), "unstable");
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
    // A dry run doesn't ask dpkg, and names the architecture dbranch was
    // built for, which is not amd64 everywhere this test runs.
    let changes = binary_changes(&dir);
    let unsuffixed = changes.strip_suffix("amd64.changes").unwrap();
    assert!(out.contains(&format!("debsign {unsuffixed}")), "{out}");
    // The run uploads, so it builds against unstable without asking.
    assert!(!out.contains("--build-suite unstable"), "{out}");
}

#[test]
fn a_run_that_uploads_builds_against_unstable() {
    let dir = fixture(None);
    let dry = |extra: &[&str]| {
        let args = [&["--dry-run", "--with-binaries", "--stage", "build"], extra].concat();
        let (ok, out, _) = upload(&dir, "", 0, &args);
        assert!(ok, "{out}");
        out
    };
    let out = dry(&[]);
    assert!(out.contains("pbuilder-dist unstable ../fnlfmt"), "{out}");
    assert!(!out.contains("warning:"), "{out}");

    let out = dry(&["--build-suite", "testing"]);
    assert!(out.contains("pbuilder-dist testing ../fnlfmt"), "{out}");
    assert!(out.contains("--build-suite unstable"), "{out}");
}

#[test]
fn sid_builds_in_the_unstable_chroot_unless_only_its_own_exists() {
    let dir = fixture(None);
    let args = |suite| {
        [
            "--dry-run",
            "--with-binaries",
            "--stage",
            "build",
            "--build-suite",
            suite,
        ]
    };
    let (ok, out, _) = upload(&dir, "", 0, &args("sid"));
    assert!(ok, "{out}");
    assert!(out.contains("pbuilder-dist unstable ../fnlfmt"), "{out}");
    assert!(
        out.contains("sid and unstable are the same suite; using the unstable chroot"),
        "{out}"
    );
    assert!(!out.contains("warning:"), "{out}");

    std::fs::create_dir_all(dir.path().join("pbuilder")).unwrap();
    std::fs::write(dir.path().join("pbuilder/sid-base.tgz"), "").unwrap();
    let (ok, out, _) = upload(&dir, "", 0, &args("unstable"));
    assert!(ok, "{out}");
    assert!(out.contains("pbuilder-dist sid ../fnlfmt"), "{out}");
    assert!(out.contains("using the sid chroot"), "{out}");
    assert!(!out.contains("warning:"), "{out}");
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

/// A `.changes` listing the orig and one built package, which the
/// result directory holds when `built` is set.
fn with_deb(dir: &tempfile::TempDir, built: bool) -> PathBuf {
    let changes = PathBuf::from(binary_changes(dir));
    let name = format!("fnlfmt_{VERSION}_all.deb");
    std::fs::write(
        &changes,
        format!(
            "Files:\n 1 1 devel optional {name}\n 1 1 devel optional fnlfmt_0.3.2.orig.tar.gz\n"
        ),
    )
    .unwrap();
    let deb = changes.with_file_name(name);
    if built {
        std::fs::write(&deb, "").unwrap();
    }
    deb
}

/// Make the source state another version than the changelog, which
/// `dbranch check` calls a blocker.
fn add_blocker(dir: &tempfile::TempDir) {
    std::fs::write(
        dir.path().join("fnlfmt/Cargo.toml"),
        "[package]\nversion = \"9.9.9\"\n",
    )
    .unwrap();
}

const CHECK: &str = "Checking the built packages and debian/copyright";

#[test]
fn a_blocker_stops_a_new_upload_before_the_push_even_with_yes() {
    let dir = fixture(Some(ORIG));
    add_blocker(&dir);
    let git = |cwd: PathBuf, args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let remote = dir.path().join("remote.git");
    git(
        dir.path().to_path_buf(),
        &["init", "-q", "--bare", "remote.git"],
    );
    git(
        dir.path().join("fnlfmt"),
        &["remote", "add", "origin", "../remote.git"],
    );
    let (ok, out, calls) = upload(&dir, "", 0, &["--stage", "push", "--nowait", "--yes"]);
    assert!(!ok, "{out}");
    assert!(out.contains(CHECK), "{out}");
    assert!(out.contains("the source is 9.9.9"), "{out}");
    assert!(
        out.contains("found a blocker, so fnlfmt 0.3.2-1 was not uploaded"),
        "{out}"
    );
    assert!(out.contains("--skip-new-check"), "{out}");
    assert!(!calls.contains("dput"), "{calls}");
    assert!(!calls.contains("debsign"), "{calls}");
    assert_eq!(git(remote, &["branch"]), "", "{out}");
}

#[test]
fn skip_new_check_uploads_despite_a_blocker() {
    let dir = fixture(Some(ORIG));
    add_blocker(&dir);
    let (ok, out, calls) = upload(&dir, "", 0, &["--skip-new-check"]);
    assert!(ok, "{out}");
    assert!(!out.contains(CHECK), "{out}");
    assert!(calls.contains("dput ftp-master /"), "{calls}");
}

#[test]
fn an_upload_that_skips_new_is_not_checked() {
    let dir = fixture(Some(ORIG));
    add_blocker(&dir);
    for extra in [&[][..], &["--with-binaries"]] {
        let (ok, out, calls) = upload(&dir, KNOWN, 0, extra);
        assert!(ok, "{out}");
        assert!(!out.contains(CHECK), "{out}");
        assert!(calls.contains("dput ftp-master"), "{calls}");
    }
}

#[test]
fn with_binaries_stands_for_new_when_the_archive_cannot_be_asked() {
    let dir = fixture(Some(ORIG));
    add_blocker(&dir);
    let (ok, out, calls) = upload(&dir, "", 1, &["--with-binaries"]);
    assert!(!ok, "{out}");
    assert!(out.contains("found a blocker"), "{out}");
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn the_packages_the_changes_lists_are_checked() {
    // One it lists is gone, so what would be uploaded can't be checked.
    let dir = fixture(Some(ORIG));
    let deb = with_deb(&dir, false);
    let (ok, out, calls) = upload(&dir, "", 0, &[]);
    assert!(!ok, "{out}");
    assert!(out.contains("could not be checked before NEW"), "{out}");
    assert!(
        out.contains(&format!("{}: no such file", deb.display())),
        "{out}"
    );
    assert!(!calls.contains("dput"), "{calls}");
}

/// Upload a new package that depends on libfoo and installs the shell
/// script `program`, on a host whose `dpkg-query` prints `installed` and
/// whose `dpkg --compare-versions` exits with `compare`.
fn upload_program(
    dir: &tempfile::TempDir,
    program: &str,
    installed: &str,
    compare: i32,
) -> (bool, String, String) {
    with_deb(dir, true);
    let bin = stubs(dir.path(), "", 0);
    let calls = dir.path().join("calls");
    let source = dir.path().join("program");
    sandogasa_config::test_support::install_stand_in(&source, &format!("#!/bin/sh\n{program}\n"));
    let stub = |name: &str, body: String| {
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join(name),
            &format!("#!/bin/sh\n{body}\n"),
        );
    };
    stub(
        "dpkg-deb",
        format!(
            "echo \"dpkg-deb $*\" >> {}\ncase \"$1 $3\" in\n\
             '-f Version') echo {VERSION} ;;\n\
             '-f Source') echo 'Package: fnlfmt' ;;\n\
             '-f Package') echo fnlfmt ;;\n\
             '-f Depends') echo 'libfoo (>= 2.0) | libbar' ;;\n\
             '-c ') echo '-rwxr-xr-x root/root 1 2026-06-17 17:28 ./usr/bin/fnlfmt' ;;\n\
             '-x '*) mkdir -p \"$3/usr/bin\" && cp -p {} \"$3/usr/bin/fnlfmt\" ;;\n\
             esac",
            calls.display(),
            source.display()
        ),
    );
    stub("dpkg-query", format!("printf '{installed}'"));
    stub("dpkg", format!("exit {compare}"));
    for tool in ["cp", "env", "mkdir", "timeout"] {
        std::os::unix::fs::symlink(which(tool), bin.path().join(tool)).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--stage", "upload"])
        .args(["--upload-target", "ftp-master"])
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
    let calls = std::fs::read_to_string(calls).unwrap();
    (out.status.success(), text, calls)
}

#[test]
fn a_new_uploads_warnings_are_shown_and_it_goes_on() {
    let dir = fixture(Some(ORIG));
    std::fs::write(
        dir.path().join("fnlfmt/debian/copyright"),
        "License: TODO\n",
    )
    .unwrap();
    // The program runs, away from the user's own files.
    let (ok, out, calls) = upload_program(&dir, "echo x > \"$HOME/written\"", "", 0);
    assert!(ok, "{out}");
    assert!(out.contains("TODO"), "{out}");
    assert!(!dir.path().join("written").exists(), "{out}");
    let deb = with_deb(&dir, true);
    assert!(
        calls.contains(&format!("dpkg-deb -c {}", deb.display())),
        "{calls}"
    );
    assert!(calls.contains("dput ftp-master /"), "{calls}");
}

#[test]
fn a_program_that_fails_stops_a_new_upload_unless_the_host_lacks_something() {
    let fails = "echo 'no module' >&2; exit 1";
    let has = "libfoo|install ok installed|2.1|\\n";
    let dir = fixture(Some(ORIG));
    let (ok, out, calls) = upload_program(&dir, fails, has, 0);
    assert!(!ok, "{out}");
    assert!(
        out.contains("/usr/bin/fnlfmt --help exited 1: no module"),
        "{out}"
    );
    assert!(!calls.contains("dput"), "{calls}");

    // Too old here, then not here at all.
    for (installed, compare) in [(has, 1), ("", 0)] {
        let dir = fixture(Some(ORIG));
        let (ok, out, calls) = upload_program(&dir, fails, installed, compare);
        assert!(ok, "{out}");
        let words = out.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            words.contains("libfoo (>= 2.0) | libbar is not installed here"),
            "{out}"
        );
        assert!(calls.contains("dput ftp-master /"), "{calls}");
    }
}

#[test]
fn a_dry_run_shows_the_new_check_as_a_command() {
    let dir = fixture(None);
    let (ok, out, _) = upload(&dir, "", 0, &["--dry-run", "--with-binaries"]);
    assert!(ok, "{out}");
    let check = out.find("$ dbranch check --deb").expect(&out);
    assert!(out.contains("<package>_0.3.2-1_<arch>.deb"), "{out}");
    assert!(check < out.find("$ dput").unwrap(), "{out}");
}
