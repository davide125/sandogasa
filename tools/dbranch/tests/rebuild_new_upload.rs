// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch rebuild --stage upload` for a backport and a
//! proposed-update going to the Debian archive: which suites it asks
//! `rmadison` about, and the binary-including upload `--with-binaries`
//! makes. The runs are dry runs, which narrate the commands without
//! running them, so no Debian host is needed; `PATH` holds only git
//! and a stand-in for `debian-distro-info`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// A packaging repository for fnlfmt on `branch`, whose changelog's
/// top entry is `version` for `distribution`, pushed to a bare
/// `origin` beside it.
fn fixture(branch: &str, version: &str, distribution: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("fnlfmt");
    std::fs::create_dir_all(p.join("debian")).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(cwd)
                .status()
                .unwrap()
                .success()
        );
    };
    git(p, &["init", "-q", "-b", branch]);
    git(p, &["config", "user.name", "T"]);
    git(p, &["config", "user.email", "t@x"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    std::fs::write(
        p.join("debian/changelog"),
        format!(
            "fnlfmt ({version}) {distribution}; urgency=medium\n\n  * Rebuild.\n\n \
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
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "init"]);
    git(dir.path(), &["init", "-q", "--bare", "remote.git"]);
    git(p, &["remote", "add", "origin", "../remote.git"]);
    git(p, &["push", "-q", "origin", branch]);
    dir
}

/// A stand-in `debian-distro-info` that knows trixie as 13, and the
/// real git.
fn stubs() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    sandogasa_config::test_support::install_stand_in(
        &dir.path().join("debian-distro-info"),
        "#!/bin/sh\ncase \"$1\" in --series=trixie) echo 13 ;; *) exit 1 ;; esac\n",
    );
    std::os::unix::fs::symlink(which("git"), dir.path().join("git")).unwrap();
    dir
}

/// `dbranch rebuild <branch> --stage upload --upload-target ftp-master
/// --dry-run` with `extra` arguments: success and the combined output.
fn upload(dir: &tempfile::TempDir, branch: &str, extra: &[&str]) -> (bool, String) {
    let bin = stubs();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "rebuild",
            branch,
            "--stage",
            "upload",
            "--upload-target",
            "ftp-master",
            "--remote",
            "origin",
            "--dry-run",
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
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn an_unreleased_entry_to_be_tagged_stops_the_rebuild_before_the_upload() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "UNRELEASED");
    let (ok, out) = upload(&dir, branch, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("is UNRELEASED"), "{out}");
    assert!(!out.contains("dput"), "{out}");
    assert!(!out.contains("uploaded, but"), "{out}");
}

#[test]
fn an_unreleased_target_stops_a_rebuild_of_several_before_the_first_upload() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let p = &dir.path().join("fnlfmt");
    let git = |args: &[&str]| {
        let ok = Command::new("git").args(args).current_dir(p).status();
        assert!(ok.unwrap().success(), "{args:?}");
    };
    let other = "other/trixie-backports";
    git(&["switch", "-q", "-c", other]);
    let changelog = p.join("debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(
        &changelog,
        text.replace(") trixie-backports;", ") UNRELEASED;"),
    )
    .unwrap();
    git(&["commit", "-qam", "unreleased"]);
    git(&["push", "-q", "origin", other]);
    git(&["switch", "-q", branch]);
    let (ok, out) = upload(&dir, branch, &[other, "--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(&format!("{other}: the top changelog entry")),
        "{out}"
    );
    assert!(!out.contains("dput"), "{out}");
    // The same when only the remote has it.
    git(&["branch", "-q", "-D", other]);
    let (ok, out) = upload(&dir, other, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("is UNRELEASED"), "{out}");
}

#[test]
fn a_backport_is_checked_against_its_backports_suite_alone() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("$ rmadison -u debian -s trixie-backports fnlfmt libfnlfmt2"),
        "{out}"
    );
    // A dry run doesn't run the check, so the upload shown is the
    // source-only one.
    assert!(
        out.contains("$ dput ftp-master ../fnlfmt_0.3.2-1~bpo13+1_source.changes"),
        "{out}"
    );
}

#[test]
fn a_proposed_update_is_checked_against_stable_and_proposed_updates() {
    let branch = "debian/trixie";
    let dir = fixture(branch, "0.3.2-1~deb13u1", "trixie");
    let (ok, out) = upload(&dir, branch, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("$ rmadison -u debian -s trixie,trixie-proposed-updates fnlfmt libfnlfmt2"),
        "{out}"
    );
}

#[test]
fn with_binaries_a_backport_uploads_the_build_stages_changes() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &["--with-binaries"]);
    assert!(ok, "{out}");
    // A backport builds in a chroot of its own, with the backports
    // suite enabled. The name goes on with the architecture dbranch was
    // built for, as a dry run doesn't ask dpkg.
    let changes = dir
        .path()
        .join("pbuilder/backports/trixie_result/fnlfmt_0.3.2-1~bpo13+1_");
    let changes = changes.display();
    assert!(out.contains(&format!("$ debsign {changes}")), "{out}");
    assert!(
        out.contains(&format!("$ dput ftp-master {changes}")),
        "{out}"
    );
}

#[test]
fn a_backport_new_to_its_suite_is_checked_unless_told_not_to() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &["--with-binaries"]);
    assert!(ok, "{out}");
    assert!(out.contains("$ dbranch check --deb"), "{out}");
    assert!(out.contains("pbuilder/backports/trixie_result"), "{out}");
    let (ok, out) = upload(&dir, branch, &["--with-binaries", "--skip-new-check"]);
    assert!(ok, "{out}");
    assert!(!out.contains("dbranch check"), "{out}");
}

#[test]
fn with_binaries_is_refused_for_a_ppa_target() {
    let dir = fixture("noble", "0.3.2-1~noble+1", "noble");
    let (ok, out) = upload(&dir, "noble", &["--with-binaries"]);
    assert!(!ok, "{out}");
    assert!(out.contains("accepts source uploads only"), "{out}");
}

#[test]
fn a_backports_message_names_the_suite_rather_than_the_archive() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Check whether fnlfmt brings anything new to trixie-backports"),
        "{out}"
    );
}

#[test]
fn a_backport_builds_in_the_release_chroot_with_backports_enabled() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &["--stage", "build"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Create the trixie (with trixie-backports enabled) pbuilder chroot"),
        "{out}"
    );
    assert!(
        out.contains(
            "$ env PBUILDFOLDER=~/pbuilder/backports pbuilder-dist trixie create --backports"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "$ env PBUILDFOLDER=~/pbuilder/backports pbuilder-dist trixie \
             ../fnlfmt_0.3.2-1~bpo13+1.dsc --backports"
        ),
        "{out}"
    );
}

#[test]
fn a_backport_build_looks_up_the_version_to_list_changes_since() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.2-1~bpo13+1", "trixie-backports");
    let (ok, out) = upload(&dir, branch, &["--stage", "source,build"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("$ rmadison -u debian -s trixie,trixie-backports -a source fnlfmt"),
        "{out}"
    );
    // A dry run doesn't run the query, and says the builds lack -v.
    assert!(out.contains("the commands below have no -v"), "{out}");
}

#[test]
fn a_real_backport_build_passes_v_with_the_archives_newest_backport() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.3-1~bpo13+1", "trixie-backports");
    // rmadison as the archive answers: suite aliases rather than the
    // codenames asked for, and several versions a suite, oldest first.
    let bin = stubs();
    let calls = dir.path().join("calls");
    let calls = calls.display();
    for (name, body) in [
        (
            "rmadison",
            format!(
                "echo \"rmadison $*\" >> {calls}\n\
                 printf 'fnlfmt | 0.3.0-2+deb13u1 | stable | source\\n\
                 fnlfmt | 0.3.1-1~bpo13+1 | stable-backports | source\\n\
                 fnlfmt | 0.3.2-1~bpo13+1 | stable-backports | source\\n'"
            ),
        ),
        ("debuild", format!("echo \"debuild $*\" >> {calls}")),
        (
            "pbuilder-dist",
            format!("echo \"pbuilder-dist $*\" >> {calls}"),
        ),
    ] {
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join(name),
            &format!("#!/bin/sh\n{body}\n"),
        );
    }
    std::os::unix::fs::symlink(which("env"), bin.path().join("env")).unwrap();
    // A base tarball already there, so the build stage needs no create.
    let chroot = dir.path().join("pbuilder/backports");
    std::fs::create_dir_all(&chroot).unwrap();
    std::fs::write(chroot.join("trixie-base.tgz"), "").unwrap();
    // A real backport run needs a Debian host; `SANDOGASA_ETC` points
    // dbranch's host check at an os-release that says so, whatever the
    // host (CI's runners are Ubuntu).
    let etc = dir.path().join("etc");
    std::fs::create_dir_all(&etc).unwrap();
    std::fs::write(etc.join("os-release"), "ID=debian\n").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "rebuild",
            branch,
            "--stage",
            "source,build",
            "--remote",
            "origin",
            "--no-refresh-chroot",
        ])
        .current_dir(dir.path().join("fnlfmt"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("SANDOGASA_ETC", &etc)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(
        calls.contains("rmadison -u debian -s trixie,trixie-backports -a source fnlfmt"),
        "{calls}"
    );
    assert!(
        calls.contains("debuild -S -si -d -nc -v0.3.2-1~bpo13+1"),
        "{calls}\n{text}"
    );
    assert!(
        calls.contains(
            "pbuilder-dist trixie ../fnlfmt_0.3.3-1~bpo13+1.dsc \
             --debbuildopts -v0.3.2-1~bpo13+1 --backports"
        ),
        "{calls}\n{text}"
    );
}

#[test]
fn a_backport_refuses_a_host_whose_os_release_is_not_debian() {
    // The same seam the test above uses: the host check reads
    // os-release under `SANDOGASA_ETC`, so this refuses even on a
    // Debian host.
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.3-1~bpo13+1", "trixie-backports");
    let bin = stubs();
    let etc = dir.path().join("etc");
    std::fs::create_dir_all(&etc).unwrap();
    std::fs::write(etc.join("os-release"), "ID=ubuntu\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "rebuild",
            branch,
            "--stage",
            "source",
            "--remote",
            "origin",
        ])
        .current_dir(dir.path().join("fnlfmt"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("SANDOGASA_ETC", &etc)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("this host is 'ubuntu'"), "{err}");
}

#[test]
fn a_debusine_upload_refuses_the_classic_dput_before_building() {
    let branch = "debian/trixie-backports";
    let dir = fixture(branch, "0.3.3-1~bpo13+1", "trixie-backports");
    let bin = stubs();
    let calls = dir.path().join("calls");
    let calls_file = calls.display();
    // The classic dput's help, which has no --override; anything else
    // it is asked, and any build, is recorded.
    for (name, body) in [
        (
            "dput",
            format!(
                "[ \"$1\" = --help ] || {{ echo \"dput $*\" >> {calls_file}; exit 1; }}\n\
                 echo 'Usage: dput [options] [host] <package(s).changes>'\n\
                 echo '   -o: Only check the package.'"
            ),
        ),
        ("debuild", format!("echo \"debuild $*\" >> {calls_file}")),
    ] {
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join(name),
            &format!("#!/bin/sh\n{body}\n"),
        );
    }
    let etc = dir.path().join("etc");
    std::fs::create_dir_all(&etc).unwrap();
    std::fs::write(etc.join("os-release"), "ID=debian\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "rebuild",
            branch,
            "--stage",
            "source,upload",
            "--debusine",
            "nobody",
            "--remote",
            "origin",
        ])
        .current_dir(dir.path().join("fnlfmt"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("SANDOGASA_ETC", &etc)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("apt install dput-ng"), "{err}");
    // The token, which this HOME lacks, is named in the same run.
    assert!(err.contains("debusine setup"), "{err}");
    assert!(!calls.exists(), "{err}");
}
