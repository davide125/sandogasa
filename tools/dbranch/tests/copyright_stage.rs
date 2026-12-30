// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The copyright stage of `dbranch update`, end to end, against stub
//! `cme`, `lrc`, `decopy` and `dpkg-source` scripts.
//!
//! Each run gets a `PATH` holding only the stubs and git, so what the
//! host has installed cannot change the outcome, and the binary runs
//! as a child process, so the stubs never reach other tests through
//! the environment. stdin is not a terminal, so nothing is offered.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A packaging repository on `debian/unstable` whose
/// `debian/copyright` says `copyright` (none when `None`), at
/// `foofmt/` inside the returned directory: the stage writes its scan
/// beside the repository, which has to be somewhere the test owns.
fn repo(copyright: Option<&str>, patches: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("foofmt");
    std::fs::create_dir(p).unwrap();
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
    std::fs::create_dir_all(p.join("debian")).unwrap();
    std::fs::write(
        p.join("debian/changelog"),
        "foofmt (0.3.2-1) unstable; urgency=medium\n\n  * x\n\n \
         -- M <m@x>  Wed, 17 Jun 2026 17:28:43 +0100\n",
    )
    .unwrap();
    if let Some(text) = copyright {
        std::fs::write(p.join("debian/copyright"), text).unwrap();
    }
    if patches {
        std::fs::create_dir_all(p.join("debian/patches")).unwrap();
        std::fs::write(p.join("debian/patches/series"), "").unwrap();
    }
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    dir
}

/// A directory of stub tools, `(name, shell body)`, plus git.
fn stubs(tools: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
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

/// Run `dbranch update --stage copyright` and return its stderr.
fn copyright_stage(repo: &Path, bin: &Path) -> String {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--stage", "copyright"])
        .current_dir(repo)
        .env("PATH", bin)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{stderr}");
    stderr
}

const COPYRIGHT: &str = "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n\n\
                         Files: *\nCopyright: 2019-2024 Jane Example\nLicense: Expat\n";

#[test]
fn a_license_mismatch_and_a_rejected_file_are_reported_with_their_sources() {
    let repo = repo(Some(COPYRIGHT), false);
    let bin = stubs(&[
        (
            "cme",
            "echo 'INFO: Model Dpkg::Copyright class: x'; echo \"Warning in 'Files:*': odd\"",
        ),
        ("lrc", "echo 'x.c: GPL-2+ != Expat'; exit 3"),
    ]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(err.contains("Warning in 'Files:*': odd"), "{err}");
    assert!(err.contains("warning: cme reports problems"), "{err}");
    assert!(
        err.contains("see: DEP-5, Machine-readable debian/copyright file"),
        "{err}"
    );
    assert!(err.contains("x.c: GPL-2+ != Expat"), "{err}");
    assert!(
        err.contains("warning: debian/copyright disagrees with the source"),
        "{err}"
    );
    assert!(
        err.contains("https://wiki.debian.org/CopyrightReviewTools#licenserecon"),
        "{err}"
    );
}

#[test]
fn a_patch_is_named_last_and_only_for_a_wrong_source_file() {
    let repo = repo(Some(COPYRIGHT), false);
    let p = &repo.path().join("foofmt");
    std::fs::create_dir(p.join("debian/source")).unwrap();
    std::fs::write(p.join("debian/source/format"), "3.0 (quilt)\n").unwrap();
    let bin = stubs(&[("lrc", "echo 'x.c: GPL-2+ != Expat'; exit 3")]);
    let err = copyright_stage(p, bin.path());
    let at = |text: &str| {
        err.find(text)
            .unwrap_or_else(|| panic!("no {text:?}: {err}"))
    };
    assert!(
        at("disagrees with the source") < at("if a source file's own notice is wrong"),
        "{err}"
    );
    assert!(at("own notice is wrong") < at("gbp pq import"), "{err}");
}

#[test]
fn a_passing_file_is_still_checked_for_placeholders_holders_and_years() {
    let repo = repo(
        Some(&COPYRIGHT.replace("License: Expat", "License: Expat\nComment: TODO")),
        true,
    );
    // decopy writes its scan to the path after -o.
    let bin = stubs(&[
        ("cme", ""),
        ("lrc", "exit 0"),
        ("dpkg-source", "exit 0"),
        (
            "decopy",
            "while [ \"$1\" != -o ]; do shift; done\n\
             printf 'Files: *\\nCopyright: 2019-2026, Jane Example\\n           2020, John Sample\\n' > \"$2\"",
        ),
    ]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(err.contains("still says TODO"), "{err}");
    assert!(err.contains("claims 2024 at the latest"), "{err}");
    assert!(err.contains("names John Sample"), "{err}");
    assert!(err.contains("../foofmt.copyright.decopy"), "{err}");
    assert!(repo.path().join("foofmt.copyright.decopy").is_file());
    assert!(
        err.contains("https://wiki.debian.org/CopyrightReviewTools#decopy"),
        "{err}"
    );
    assert!(!err.contains("cme reports"), "silence is a pass: {err}");
}

#[test]
fn a_failed_scan_is_a_note() {
    let repo = repo(Some(COPYRIGHT), false);
    let bin = stubs(&[("lrc", "exit 0"), ("decopy", "exit 1")]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(
        err.contains("decopy failed; copyright holders not compared"),
        "{err}"
    );
}

#[test]
fn without_lrc_or_a_copyright_file_the_stage_only_notes_it() {
    let bin = stubs(&[]);
    let repo_without_file = repo(None, false);
    let err = copyright_stage(&repo_without_file.path().join("foofmt"), bin.path());
    assert!(err.contains("note: no debian/copyright to check"), "{err}");

    let repo_with_file = repo(Some(COPYRIGHT), false);
    let err = copyright_stage(&repo_with_file.path().join("foofmt"), bin.path());
    assert!(err.contains("install licenserecon for lrc"), "{err}");
}

/// A `dfsg-author-check` that finds one holder missing. Its shell
/// builtins are all the stub `PATH` has.
const AUTHOR_CHECK: &str = "[ \"$1\" = -json ] || exit 2\n\
     echo '{\"declared\": [\"Jane Example\"], \"possible\": [], \"missing\": \
     [{\"holder\": \"John Sample\", \"files\": [\"foolib:1\"]}]}'\nexit 1";

#[test]
fn missing_holders_are_listed_even_when_the_licenses_disagree() {
    let repo = repo(Some(COPYRIGHT), false);
    let bin = stubs(&[
        ("dfsg-author-check", AUTHOR_CHECK),
        ("lrc", "echo 'x.c: GPL-2+ != Expat'; exit 3"),
    ]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(err.contains("names 1 copyright holder that"), "{err}");
    assert!(err.contains("\n    - John Sample: foolib:1\n"), "{err}");
    assert!(
        err.find("x.c: GPL-2+") < err.find("John Sample"),
        "below lrc's table: {err}"
    );
    assert!(err.contains("see: dfsg-author-check(1)"), "{err}");
    assert!(!err.contains("debian/patches was applied"), "{err}");
    assert!(err.contains("disagrees with the source"), "{err}");
}

#[test]
fn decopys_holders_are_left_out_when_dfsg_author_check_has_looked() {
    let decopy = "while [ \"$1\" != -o ]; do shift; done\n\
                  printf 'Files: *\\nCopyright: 2019-2026, Released\\n' > \"$2\"";
    let run = |author_check: &str| {
        let repo = repo(Some(COPYRIGHT), false);
        let bin = stubs(&[
            ("dfsg-author-check", author_check),
            ("lrc", "exit 0"),
            ("decopy", decopy),
        ]);
        copyright_stage(&repo.path().join("foofmt"), bin.path())
    };
    let err = run(AUTHOR_CHECK);
    assert!(err.contains("John Sample: foolib:1"), "{err}");
    assert!(err.contains("claims 2024 at the latest"), "{err}");
    assert!(!err.contains("Released"), "{err}");

    // One that could not check leaves the holders to decopy, and so
    // does a file it reads no holder from.
    let err = run("echo '{\"missing\": [{\"holder\": \"X\"}]}'; exit 1");
    assert!(err.contains("none could be compared"), "{err}");
    assert!(err.contains("names Released"), "{err}");
    let err = run("echo 'dfsg-author-check: broken' >&2; exit 2");
    assert!(
        err.contains("could not check the holders: dfsg-author-check: broken"),
        "{err}"
    );
    assert!(err.contains("names Released"), "{err}");
}

#[test]
fn a_failed_scan_for_the_years_says_the_years_were_not_compared() {
    let repo = repo(Some(COPYRIGHT), false);
    let bin = stubs(&[
        ("dfsg-author-check", "echo '{}'"),
        ("lrc", "exit 0"),
        ("decopy", "exit 1"),
    ]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(err.contains("copyright years not compared"), "{err}");
}

#[test]
fn holders_read_with_the_patches_applied_say_how_to_do_that_by_hand() {
    let repo = repo(Some(COPYRIGHT), true);
    let p = &repo.path().join("foofmt");
    std::fs::write(p.join("debian/patches/series"), "fix.patch\n").unwrap();
    let bin = stubs(&[
        ("dfsg-author-check", AUTHOR_CHECK),
        ("dpkg-source", "exit 0"),
        ("lrc", "exit 0"),
    ]);
    let err = copyright_stage(p, bin.path());
    assert!(
        err.contains("run `dpkg-source --before-build .` first"),
        "{err}"
    );
}

#[test]
fn without_dfsg_author_check_a_license_mismatch_says_holders_were_not_read() {
    let repo = repo(Some(COPYRIGHT), false);
    let bin = stubs(&[("lrc", "echo 'x.c: GPL-2+ != Expat'; exit 3")]);
    let err = copyright_stage(&repo.path().join("foofmt"), bin.path());
    assert!(err.contains("dfsg-author-check is not installed"), "{err}");
}
