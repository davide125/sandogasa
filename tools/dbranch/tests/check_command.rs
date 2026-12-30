// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch check` as a whole, in a fixture packaging repository, with
//! a stub `patch`. As in the other tests here, each run gets a `PATH`
//! holding only the stubs and git, and the binary runs as a child.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success(),
        "git {args:?}"
    );
}

/// A 3.0 (quilt) package with one patch and a gbp.conf naming an
/// upstream branch that does not exist.
fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("damo");
    std::fs::create_dir_all(p.join("debian/source")).unwrap();
    std::fs::create_dir_all(p.join("debian/patches")).unwrap();
    git(p, &["init", "-q", "-b", "debian/unstable"]);
    git(p, &["config", "user.name", "T"]);
    git(p, &["config", "user.email", "t@x"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    let write = |path: &str, text: &str| std::fs::write(p.join(path), text).unwrap();
    write(
        "debian/changelog",
        "damo (3.2.8-1) unstable; urgency=medium\n\n  * x\n\n \
         -- M <m@x>  Wed, 17 Jun 2026 17:28:43 +0100\n",
    );
    write("debian/source/format", "3.0 (quilt)\n");
    write(
        "debian/control",
        "Source: damo\nMaintainer: M <m@x>\n\nPackage: damo\nArchitecture: all\n",
    );
    write(
        "debian/gbp.conf",
        "[DEFAULT]\ndebian-branch = debian/unstable\nupstream-branch = upstream/latest\n",
    );
    write(
        "debian/patches/fix.patch",
        "From: A <a@x>\nSubject: fix\n\n--- a/damo.py\n+++ b/damo.py\n",
    );
    write("debian/patches/series", "fix.patch\n");
    write("damo.py", "print('damo')\n");
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "packaging"]);
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Stubs: `patch` exits `patch_exit`; git is the real one.
fn stubs(patch_exit: i32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("patch");
    sandogasa_config::test_support::install_stand_in(
        &path,
        &format!("#!/bin/sh\nexit {patch_exit}\n"),
    );
    std::os::unix::fs::symlink(which("git"), dir.path().join("git")).unwrap();
    dir
}

/// Run `dbranch check` with `args`; whether it passed, and its
/// stdout and stderr.
fn check(repo: &Path, bin: &Path, args: &[&str]) -> (bool, String, String) {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "check"])
        .args(args)
        .current_dir(repo)
        .env("PATH", bin)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_patch_that_no_longer_applies_is_a_blocker_with_its_sources() {
    let repo = repo();
    let p = &repo.path().join("damo");
    let bin = stubs(1);
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(!ok, "a blocker fails the run: {out}{err}");
    assert!(
        out.contains("blocker: debian/patches/fix.patch no longer applies"),
        "{out}"
    );
    assert!(
        out.contains("see: dpkg-source(1), under Format: 3.0 (quilt)"),
        "{out}"
    );
    assert!(
        out.contains("upstream/latest"),
        "gbp.conf's missing branch: {out}"
    );
}

#[test]
fn a_dry_run_still_finds_a_patch_that_no_longer_applies() {
    // `patch --dry-run` changes nothing, so a dry run asks it too,
    // rather than taking every patch as applying.
    let repo = repo();
    let p = &repo.path().join("damo");
    let bin = stubs(1);
    let (ok, out, err) = check(p, bin.path(), &["--dry-run"]);
    assert!(!ok, "a blocker fails the run: {out}{err}");
    assert!(out.contains("$ patch -p1 --dry-run"), "{out}");
    assert!(
        out.contains("blocker: debian/patches/fix.patch no longer applies"),
        "{out}"
    );
}

#[test]
fn the_json_report_carries_each_findings_sources() {
    let repo = repo();
    let p = &repo.path().join("damo");
    let bin = stubs(0);
    let (_, out, err) = check(p, bin.path(), &["--json"]);
    let findings: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let findings = findings.as_array().unwrap();
    assert!(
        findings
            .iter()
            .all(|f| f["check"] != "patch-does-not-apply"),
        "the patch applies: {out}"
    );
    let missing = findings
        .iter()
        .find(|f| f["check"] == "gbp-branch-missing")
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(missing["sources"][0]["cite"], "gbp.conf(5)");
}

#[test]
fn a_clean_tree_with_nothing_to_report_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "debian/unstable"]);
    git(p, &["config", "user.name", "T"]);
    git(p, &["config", "user.email", "t@x"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    std::fs::create_dir_all(p.join("debian/source")).unwrap();
    std::fs::write(p.join("debian/source/format"), "3.0 (native)\n").unwrap();
    std::fs::write(
        p.join("debian/changelog"),
        "damo (3.2.8) unstable; urgency=medium\n\n  * x\n\n \
         -- M <m@x>  Wed, 17 Jun 2026 17:28:43 +0100\n",
    )
    .unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "init"]);
    let bin = stubs(0);
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(ok, "{out}{err}");
}

#[test]
fn copyright_holders_are_checked_when_dfsg_author_check_is_installed() {
    let repo = repo();
    let p = &repo.path().join("damo");
    let bin = stubs(0);
    let (ok, _, err) = check(p, bin.path(), &[]);
    assert!(ok, "{err}");
    assert!(err.contains("install dfsg-author-check"), "{err}");

    let install = |body: &str| {
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join("dfsg-author-check"),
            &format!("#!/bin/sh\n{body}\n"),
        );
    };
    install(
        "echo '{\"declared\": [\"A\"], \"missing\": \
         [{\"holder\": \"B <b@x>\", \"files\": [\"damo.py:1\"]}]}'; exit 1",
    );
    let (ok, out, err) = check(p, bin.path(), &["--json"]);
    assert!(ok, "a missing holder does not fail the run: {out}{err}");
    assert!(!err.contains("not checked"), "{err}");
    assert!(err.contains("read without debian/patches applied"), "{err}");
    let findings: serde_json::Value = serde_json::from_str(&out).unwrap();
    let found = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["check"] == "copyright-holder-unattributed")
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(found["items"][0], "B <b@x>: damo.py:1");

    install("echo 'dfsg-author-check: no debian/copyright' >&2; exit 2");
    let (ok, _, err) = check(p, bin.path(), &[]);
    assert!(ok, "{err}");
    assert!(
        err.contains("not checked: dfsg-author-check: no debian/copyright"),
        "{err}"
    );

    // One that cannot be started is a note too, not the end of the
    // other checks.
    std::fs::write(bin.path().join("dfsg-author-check"), "").unwrap();
    std::fs::set_permissions(
        bin.path().join("dfsg-author-check"),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .unwrap();
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(ok, "{err}");
    assert!(err.contains("note: copyright holders not checked"), "{err}");
    assert!(out.contains("upstream/latest"), "{out}");
}

#[test]
fn copyright_format_and_licenses_are_checked_with_the_tools_installed() {
    let repo = repo();
    let p = &repo.path().join("damo");
    let copyright = |text: &str| std::fs::write(p.join("debian/copyright"), text).unwrap();
    // With a Latin-1 name in it, as an old file may have.
    std::fs::write(
        p.join("debian/copyright"),
        b"Format: https://example.org/\nSource: TODO\n\nFiles: *\n\
          Copyright: Ren\xe9\nLicense: GPL-2\n",
    )
    .unwrap();
    let bin = stubs(0);
    let install = |name: &str, body: &str| {
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join(name),
            &format!("#!/bin/sh\n{body}\n"),
        );
    };
    // Neither installed: a note each, and the placeholder all the same.
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(ok, "{err}");
    assert!(err.contains("copyright format not checked"), "{err}");
    assert!(err.contains("licenses not checked"), "{err}");
    assert!(out.contains("still says TODO"), "{out}");

    install("cme", "echo \"Warning in 'Files:*': odd\"");
    install(
        "lrc",
        "echo 'd/copyright      | licensecheck'; echo; \
         echo 'GPL-2            | Expat             damo.py'; exit 3",
    );
    let (ok, out, err) = check(p, bin.path(), &["--json"]);
    assert!(ok, "a mismatch does not fail the run: {out}{err}");
    assert!(!err.contains("licenses not checked"), "{err}");
    assert!(err.contains("read without debian/patches applied"), "{err}");
    let findings: serde_json::Value = serde_json::from_str(&out).unwrap();
    let items = |check: &str| {
        findings
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["check"] == check)
            .unwrap_or_else(|| panic!("no {check}: {out}"))["items"]
            .clone()
    };
    assert_eq!(items("copyright-syntax")[0], "Warning in 'Files:*': odd");
    assert_eq!(
        items("copyright-license-mismatch")[0],
        "GPL-2            | Expat             damo.py"
    );

    // Policy leaves the format optional: a free-form file isn't run
    // through tools that need it.
    copyright("This package is under the GPL, version 2.\n");
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(ok, "{err}");
    assert!(err.contains("not in the machine-readable format"), "{err}");
    assert!(!out.contains("licensecheck"), "{out}");
}

/// Policy's upgrading checklist and the manual it is part of, laid out
/// as the debian-policy package installs them. Returns the checklist.
fn policy(dir: &Path) -> PathBuf {
    let sources = dir.join("policy.html/_sources");
    std::fs::create_dir_all(&sources).unwrap();
    let write = |name: &str, text: &str| std::fs::write(sources.join(name), text).unwrap();
    write(
        "index.rst.txt",
        ".. toctree::\n   :numbered:\n\n   ch-files\n",
    );
    write(
        "ch-files.rst.txt",
        "Files\n=====\n\n.. _s1.1:\n\nBinaries\n--------\n",
    );
    write(
        "upgrading-checklist.rst.txt",
        "Version 4.7.3\n-------------\n\nReleased.\n\n5.6.6\n    The ``Priority`` field.\n\n\
         Version 4.7.1\n-------------\n\nReleased.\n\n1.1\n    Something about binaries.\n",
    );
    std::fs::write(dir.join("policy.html/upgrading-checklist.html"), "").unwrap();
    sources.join("upgrading-checklist.rst.txt")
}

#[test]
fn the_policy_changes_since_standards_version_are_listed() {
    let repo = repo();
    let p = &repo.path().join("damo");
    let bin = stubs(0);
    let checklist = policy(repo.path()).display().to_string();
    let control = |standards: &str| {
        let text = format!(
            "Source: damo\nPriority: optional\nStandards-Version: {standards}\n\n\
             Package: damo\nArchitecture: all\n"
        );
        std::fs::write(p.join("debian/control"), text).unwrap();
    };
    control("4.7.0");
    let args = ["--policy-checklist", &checklist];
    let (ok, out, err) = check(p, bin.path(), &args);
    assert!(ok, "an old Standards-Version is only a note: {out}{err}");
    let base = format!("file://{}", repo.path().join("policy.html").display());
    assert!(
        out.contains(&format!(
            "    - 4.7.3, 5.6.6: The Priority field.\n      \
             checked, needs a fix: the source stanza of debian/control has Priority:\n      \
             optional, the default; remove it (lintian:\n      \
             redundant-priority-optional-field)\n      \
             {base}/upgrading-checklist.html#version-4-7-3\n    \
             - 4.7.1, 1.1: Something about binaries.\n      \
             {base}/ch-files.html#s1-1\n"
        )),
        "{out}"
    );
    assert!(out.contains("see: Debian Policy 4.1"), "{out}");

    let (_, out, _) = check(p, bin.path(), &[&args[..], &["--json"]].concat());
    let findings: serde_json::Value = serde_json::from_str(&out).unwrap();
    let behind = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["check"] == "standards-version-behind")
        .unwrap();
    assert_eq!(
        behind["policy_changes"][0]["checked"]["result"],
        "needs-fix"
    );
    assert_eq!(behind["policy_changes"][1]["version"], "4.7.1");

    control("4.7.3");
    let (_, out, _) = check(p, bin.path(), &args);
    assert!(!out.contains("is behind Debian Policy"), "{out}");
}

#[test]
fn a_named_checklist_that_is_not_there_is_an_error() {
    let repo = repo();
    let p = &repo.path().join("damo");
    std::fs::write(
        p.join("debian/control"),
        "Source: damo\nStandards-Version: 4.7.0\n",
    )
    .unwrap();
    let bin = stubs(0);
    // `patch` leaves a mark when it runs: the path is checked first.
    let mark = repo.path().join("checked");
    sandogasa_config::test_support::install_stand_in(
        &bin.path().join("patch"),
        &format!("#!/bin/sh\necho > {}\n", mark.display()),
    );
    let (ok, _, err) = check(p, bin.path(), &["--policy-checklist", "nope.rst"]);
    assert!(!ok);
    assert!(!mark.exists());
    assert!(err.contains("--policy-checklist: nope.rst"), "{err}");
}

/// [`repo`] as a package that keeps its changes in git: no patch of its
/// own, and `options` in `debian/source/local-options`.
fn repo_with_changes_in_git(options: &str) -> tempfile::TempDir {
    let dir = repo();
    let p = &dir.path().join("damo");
    std::fs::write(p.join("debian/source/local-options"), options).unwrap();
    git(p, &["rm", "-q", "-r", "debian/patches"]);
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "changes in git"]);
    dir
}

#[test]
fn a_package_with_single_debian_patch_takes_direct_changes() {
    let bin = stubs(1);
    let dir = repo_with_changes_in_git("single-debian-patch\n");
    let p = &dir.path().join("damo");
    std::fs::write(p.join("damo.py"), "print('fixed')\n").unwrap();
    let (_, out, err) = check(p, bin.path(), &[]);
    assert!(!out.contains("changed outside debian/"), "{out}{err}");
    // But it would be in the source package without being in git.
    assert!(out.contains("these are not committed"), "{out}");
    assert!(out.contains("- damo.py"), "{out}");
    // Nothing to say to its maintainer.
    assert!(!out.contains("keeps its changes"), "{out}");
    assert!(!out.contains("was generated by a build"), "{out}");
    // Nor does a file moved out of debian/ go unnoticed.
    git(p, &["mv", "debian/gbp.conf", "moved.conf"]);
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("- moved.conf"), "{out}");
    git(p, &["mv", "moved.conf", "debian/gbp.conf"]);
    // Before the first build, no patch is there yet.
    let options = "single-debian-patch\nunapply-patches\n";
    std::fs::write(p.join("debian/source/local-options"), options).unwrap();
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("sed -i -E"), "{out}");
    // Without the option, the same change stops the build.
    std::fs::remove_file(p.join("debian/source/local-options")).unwrap();
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("damo.py changed outside debian/"), "{out}");
}

#[test]
fn the_patch_a_build_generated_is_not_to_be_committed() {
    let bin = stubs(1);
    let dir = repo_with_changes_in_git("single-debian-patch\n");
    let p = &dir.path().join("damo");
    std::fs::create_dir_all(p.join("debian/patches")).unwrap();
    std::fs::write(p.join("debian/patches/debian-changes"), "x\n").unwrap();
    std::fs::write(p.join("debian/patches/series"), "debian-changes\n").unwrap();
    let (ok, out, err) = check(p, bin.path(), &[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("was generated by a build"), "{out}");
    // Unapplying it would take the committed changes out of the tree.
    assert!(!out.contains("unapply-patches"), "{out}");
    assert!(!out.contains("no longer applies"), "{out}");
    std::fs::write(
        p.join("debian/source/local-options"),
        "single-debian-patch\nunapply-patches\n",
    )
    .unwrap();
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("sed -i -E"), "{out}");
    // A maintainer who commits it does so on purpose.
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "with the patch"]);
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(!out.contains("was generated by a build"), "{out}");
}

#[test]
fn an_nmu_of_a_package_with_changes_in_git_is_told_how() {
    let bin = stubs(0);
    let dir = repo_with_changes_in_git("single-debian-patch\n");
    let p = &dir.path().join("damo");
    let changelog = std::fs::read_to_string(p.join("debian/changelog")).unwrap();
    let nmu = changelog
        .replace("M <m@x>", "N <n@x>")
        .replace("3.2.8-1", "3.2.8-1.1")
        .replace("* x", "* Non-maintainer upload.");
    std::fs::write(p.join("debian/changelog"), format!("{nmu}\n{changelog}")).unwrap();
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("change the file directly"), "{out}");
    // The archive's source package: no option, only the patch.
    std::fs::remove_file(p.join("debian/source/local-options")).unwrap();
    std::fs::create_dir_all(p.join("debian/patches")).unwrap();
    std::fs::write(p.join("debian/patches/debian-changes"), "x\n").unwrap();
    std::fs::write(p.join("debian/patches/series"), "debian-changes\n").unwrap();
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("dpkg-source --commit"), "{out}");
}

#[test]
fn commits_to_upstreams_files_since_the_last_version_are_listed() {
    let bin = stubs(0);
    let dir = repo_with_changes_in_git("single-debian-patch\n");
    let p = &dir.path().join("damo");
    let commit = |file: &str, text: &str, name: &str, subject: &str| {
        std::fs::write(p.join(file), text).unwrap();
        git(p, &["add", "-A"]);
        let (name, email) = (format!("user.name={name}"), format!("user.email={name}@x"));
        git(p, &["-c", &name, "-c", &email, "commit", "-qm", subject]);
    };
    let entry = |version: &str| {
        let old = std::fs::read_to_string(p.join("debian/changelog")).unwrap();
        let top = old.split_inclusive("+0100\n").next().unwrap();
        let first = top.split(['(', ')']).nth(1).unwrap();
        format!("{}\n{old}", top.replace(first, version))
    };
    let listed = "these commits changed files outside debian/";
    // No earlier version is tagged, and then nothing changed since.
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(!out.contains(listed), "{out}");
    git(p, &["tag", "upstream/3.2.8"]);
    git(p, &["tag", "debian/3.2.8-1"]);
    commit("debian/changelog", &entry("3.2.8-2"), "T", "new entry");
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(!out.contains(listed), "{out}");

    commit("damo.py", "print('fixed')\n", "N", "Fix the greeting");
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains(listed), "{out}");
    let item = "N: Fix the greeting [1 file, +1 -1; 0 earlier commits]";
    assert!(out.contains(item), "{out}");
    assert!(out.contains("refs/tags/debian/3.2.8-1..HEAD"), "{out}");

    // A change slipped into a merge is one of the merge's own.
    git(p, &["switch", "-qc", "topic"]);
    commit("other.py", "1\n", "T", "Add other");
    git(p, &["switch", "-q", "debian/unstable"]);
    git(p, &["merge", "-q", "--no-ff", "--no-commit", "topic"]);
    commit("damo.py", "print('slipped in')\n", "T", "Merge topic");
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("T: Merge topic [1 file, +1 -1;"), "{out}");
    assert!(
        out.contains("T: Add other [1 file, +1 -0; 2 earlier"),
        "{out}"
    );

    // git can't show that for a merge of several branches at once.
    for (branch, file) in [("a", "a.py"), ("b", "b.py")] {
        git(p, &["switch", "-qc", branch, "debian/unstable"]);
        commit(file, "1\n", "T", "Add a file");
    }
    git(p, &["switch", "-q", "debian/unstable"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "diverge"]);
    git(p, &["merge", "-q", "--no-commit", "a", "b"]);
    commit("evil.py", "1\n", "N", "Merge both");
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("N: Merge both [merge of several"), "{out}");

    // A new upstream version's own commits aren't listed, given its tag.
    git(
        p,
        &["switch", "-q", "-c", "upstream/latest", "upstream/3.2.8"],
    );
    commit("new.py", "2\n", "U", "Upstream's work");
    git(p, &["switch", "-q", "debian/unstable"]);
    git(p, &["merge", "-q", "--no-edit", "upstream/latest"]);
    commit(
        "debian/changelog",
        &entry("3.3-1"),
        "T",
        "New upstream version",
    );
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("isn't in this branch's history"), "{out}");
    // Nor with a tag from another import of it.
    git(p, &["switch", "-q", "--orphan", "elsewhere"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "import"]);
    git(p, &["tag", "upstream/3.3"]);
    git(p, &["switch", "-q", "debian/unstable"]);
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains("isn't in this branch's history"), "{out}");
    git(p, &["tag", "-f", "upstream/3.3", "upstream/latest"]);
    let (_, out, _) = check(p, bin.path(), &[]);
    assert!(out.contains(item), "{out}");
    assert!(!out.contains("Upstream's work"), "{out}");
}
