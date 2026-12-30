// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch fixup` on the Debian branch: restore the upstream tag,
//! branch and pristine-tar entry the current version's import left
//! out. The repository and its remote are on disk, git and tar are the
//! real ones, and `gbp` and `pristine-tar` are stubs recording their
//! calls, so nothing reaches the network.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// damo 1.0-1 on `main`, with upstream 1.0 imported the way `gbp
/// import-orig` does it (an upstream commit merged by "Update upstream
/// source from tag 'upstream/1.0'"), but no `upstream/1.0` tag, no
/// `upstream` branch and no `pristine-tar` branch: what a maintainer
/// who never pushed them leaves. `../damo_1.0.orig.tar.gz` is the
/// tarball the import came from; `remote.git` is `origin`, holding
/// `main` only.
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("pkg");
    std::fs::create_dir_all(p).unwrap();
    git(dir.path(), &["init", "-q", "--bare", "remote.git"]);
    git(p, &["init", "-q", "-b", "upstream"]);
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@x"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
    ] {
        git(p, &["config", k, v]);
    }
    git(
        p,
        &[
            "remote",
            "add",
            "origin",
            dir.path().join("remote.git").to_str().unwrap(),
        ],
    );
    // The upstream tarball, and its import.
    let src = dir.path().join("src/damo-1.0");
    std::fs::create_dir_all(src.join("lib")).unwrap();
    std::fs::write(src.join("README"), "damo\n").unwrap();
    std::fs::write(src.join("lib/damo.c"), "int main;\n").unwrap();
    // Ignored by a .gitignore in the tarball, and imported anyway.
    std::fs::write(src.join(".gitignore"), "*.o\n").unwrap();
    std::fs::write(src.join("lib/prebuilt.o"), "obj\n").unwrap();
    let ok = Command::new("tar")
        .args(["-czf", "damo_1.0.orig.tar.gz", "-C", "src", "damo-1.0"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    // An older release first, so a branch can be behind 1.0.
    std::fs::write(p.join("README"), "damo 0.9\n").unwrap();
    git(p, &["add", "README"]);
    git(p, &["commit", "-qm", "New upstream version 0.9"]);
    for f in ["README", "lib/damo.c", ".gitignore", "lib/prebuilt.o"] {
        std::fs::create_dir_all(p.join(f).parent().unwrap()).unwrap();
        std::fs::copy(src.join(f), p.join(f)).unwrap();
    }
    git(p, &["add", "-A", "-f"]);
    let ok = Command::new("git")
        .args(["commit", "-qm", "New upstream version 1.0"])
        .env("GIT_AUTHOR_DATE", "1788983049 +0100")
        .env("GIT_COMMITTER_DATE", "1788983049 +0100")
        .current_dir(p)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    // The Debian branch merges it.
    git(p, &["switch", "-q", "-c", "main"]);
    std::fs::create_dir_all(p.join("debian")).unwrap();
    std::fs::write(
        p.join("debian/changelog"),
        "damo (1.0-1) unstable; urgency=medium\n\n  * Initial release.\n\n \
         -- T <t@x>  Fri, 13 Nov 2026 21:19:42 +0000\n",
    )
    .unwrap();
    std::fs::write(
        p.join("debian/control"),
        "Source: damo\nMaintainer: T <t@x>\n\nPackage: damo\nArchitecture: any\n",
    )
    .unwrap();
    std::fs::write(
        p.join("debian/gbp.conf"),
        "[DEFAULT]\ndebian-branch = main\nupstream-branch = upstream\npristine-tar = True\n",
    )
    .unwrap();
    std::fs::write(p.join("debian/salsa-ci.yml"), "---\n").unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "packaging"]);
    git(p, &["branch", "-q", "-D", "upstream"]);
    git(p, &["push", "-q", "-u", "origin", "main"]);
    dir
}

/// The upstream commit the fixture's Debian branch merged.
fn upstream_commit(dir: &tempfile::TempDir) -> String {
    let p = dir.path().join("pkg");
    git_out(
        &p,
        &[
            "log",
            "--format=%H",
            "-1",
            "--grep=New upstream version 1.0",
            "main",
        ],
    )
    .unwrap()
}

/// Make the Debian branch's merge of upstream 1.0 (gbp's, as the
/// fixture lacks one until here): the upstream commit stays the
/// second parent.
fn merge_upstream(dir: &tempfile::TempDir, subject: &str) {
    let p = &dir.path().join("pkg");
    let upstream = upstream_commit(dir);
    // Rebuild main as packaging + merge, the shape gbp leaves.
    git(p, &["checkout", "-q", "--orphan", "packaging"]);
    git(p, &["rm", "-rq", "--cached", "."]);
    for f in ["README", "lib/damo.c", ".gitignore", "lib/prebuilt.o"] {
        let _ = std::fs::remove_file(p.join(f));
    }
    git(p, &["add", "debian"]);
    git(p, &["commit", "-qm", "packaging"]);
    git(
        p,
        &[
            "merge",
            "-q",
            "--allow-unrelated-histories",
            "-m",
            subject,
            &upstream,
        ],
    );
    git(p, &["branch", "-q", "-M", "main"]);
    git(p, &["push", "-q", "-f", "origin", "main"]);
}

/// Stub `gbp`, `pristine-tar` and the like, recording their calls and the dates
/// they were given; git, tar, gzip and env are the real ones.
fn stubs(state: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let calls = state.join("calls");
    let calls = calls.display();
    // With `up-to-date`, `gbp import-orig` answers as gbp does when
    // uscan finds nothing newer.
    let up_to_date = state.join("up-to-date");
    let up_to_date = up_to_date.display();
    // With `makes-refs`, the restore's commands make what they would.
    let makes_refs = state.join("makes-refs");
    let makes_refs = makes_refs.display();
    for name in ["debuild", "dh", "dput", "gbp", "pristine-tar", "uscan"] {
        sandogasa_config::test_support::install_stand_in(
            &dir.path().join(name),
            &format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\n\
                 echo \"{name} $* [$GIT_AUTHOR_DATE]\" >> {calls}\n\
                 if [ \"$1\" = import-orig ] && [ -e {up_to_date} ]; then \
                 echo 'gbp:info: package is up to date, nothing to do.'; exit 4; fi\n\
                 [ -e {makes_refs} ] || exit 0\n\
                 case \"$1 $2\" in\n\
                 'import-orig --uscan') [ -e {makes_refs}-anew ] || exit 0\n\
                 for b in upstream pristine-tar; do\n\
                 git branch -f $b $(git commit-tree -m 2.0 -p $b $b^{{tree}})\n\
                 done;;\n\
                 'import-orig --no-merge') git tag upstream/1.0 upstream;;\n\
                 'commit ../damo_1.0.orig.tar.gz')\n\
                 blob=$(echo x | git hash-object -w --stdin)\n\
                 tree=$(printf '100644 blob %s\\t%s\\n' $blob damo_1.0.orig.tar.gz.id | git mktree)\n\
                 git branch -f pristine-tar $(git commit-tree -m x $tree);;\n\
                 esac\n"
            ),
        );
    }
    // distro-info, for a test that tells branches apart by release.
    if state.join("distro-info").exists() {
        for (name, body) in [
            ("debian", "[ \"$1\" = --series=trixie ] && echo 13"),
            ("ubuntu", "echo noble"),
        ] {
            sandogasa_config::test_support::install_stand_in(
                &dir.path().join(format!("{name}-distro-info")),
                &format!("#!/bin/sh\n{body}\n"),
            );
        }
    }
    for tool in ["git", "tar", "gzip", "env", "rm"] {
        std::os::unix::fs::symlink(which(tool), dir.path().join(tool)).unwrap();
    }
    // The archive, for a test that writes what rmadison and the .dsc say.
    if state.join("rmadison.out").exists() {
        let s = state.display();
        for (name, answer) in [("rmadison", "rmadison.out"), ("curl", "archive.dsc")] {
            sandogasa_config::test_support::install_stand_in(
                &dir.path().join(name),
                &format!(
                    "#!/bin/sh
echo \"{name} $*\" >> {calls}\n\
                     while IFS= read -r l; do echo \"$l\"; done < {s}/{answer}\n"
                ),
            );
        }
        std::os::unix::fs::symlink(which("sha256sum"), dir.path().join("sha256sum")).unwrap();
    }
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Run `dbranch fixup` with `args`, returning success, the output and
/// the stubs' calls.
fn fixup(dir: &tempfile::TempDir, args: &[&str]) -> (bool, String, String) {
    run(dir, "fixup", args)
}

/// Run `dbranch update --stage import` with `args`, the same way.
fn update(dir: &tempfile::TempDir, args: &[&str]) -> (bool, String, String) {
    let mut all = vec!["--stage", "import"];
    all.extend_from_slice(args);
    run(dir, "update", &all)
}

fn run(dir: &tempfile::TempDir, command: &str, args: &[&str]) -> (bool, String, String) {
    run_with(dir, command, args, "")
}

/// [`run`] with `GBP_CONF_FILES` set; empty is as good as unset.
fn run_with(
    dir: &tempfile::TempDir,
    command: &str,
    args: &[&str],
    gbp_conf_files: &str,
) -> (bool, String, String) {
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", command])
        .args(args)
        .current_dir(dir.path().join("pkg"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .env("GBP_CONF_FILES", gbp_conf_files)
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
fn the_merged_upstream_commit_is_tagged_and_restored_as_gbp_made_it() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let p = &dir.path().join("pkg");
    let main = git_out(p, &["rev-parse", "main"]);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    let upstream = upstream_commit(&dir);
    // The tag: annotated with gbp's message, dated as the import.
    assert_eq!(
        git_out(p, &["rev-parse", "upstream/1.0^{commit}"]).as_deref(),
        Some(upstream.as_str())
    );
    let tag = git_out(p, &["cat-file", "-p", "upstream/1.0"]).unwrap();
    assert!(tag.contains("tagger T <t@x> 1788983049 +0100"), "{tag}");
    assert!(tag.ends_with("Upstream version 1.0"), "{tag}");
    // The branch, and the pristine-tar entry from the tarball.
    assert_eq!(
        git_out(p, &["rev-parse", "upstream"]).as_deref(),
        Some(upstream.as_str())
    );
    assert_eq!(
        calls.trim(),
        "pristine-tar commit ../damo_1.0.orig.tar.gz upstream/1.0 [1788983049 +0100]",
        "{out}"
    );
    // The Debian branch is left alone, and the push suggested.
    assert_eq!(git_out(p, &["rev-parse", "main"]), main);
    // The tag stage picks origin itself, so no --remote is suggested.
    assert!(out.contains("dbranch update --stage tag\n"), "{out}");
}

#[test]
fn a_tag_merged_by_hand_is_recognized() {
    // git leaves " into <branch>" out for master (merge.suppressDest),
    // gbp's merge-mode = merge included.
    for subject in [
        "Merge tag 'upstream/1.0' into main",
        "Merge tag 'upstream/1.0'",
    ] {
        let dir = fixture();
        merge_upstream(&dir, subject);
        let (ok, out, calls) = fixup(&dir, &[]);
        assert!(ok, "{out}");
        assert!(!calls.contains("import-orig"), "{subject}: {calls}");
        let p = &dir.path().join("pkg");
        assert_eq!(
            git_out(p, &["rev-parse", "upstream/1.0^{commit}"]),
            Some(upstream_commit(&dir)),
            "{subject}"
        );
    }
}

#[test]
fn a_merge_of_another_tag_is_not_taken_for_this_one() {
    let dir = fixture();
    merge_upstream(&dir, "Merge tag 'upstream/1.0.1'");
    let p = &dir.path().join("pkg");
    git(p, &["branch", "upstream", "main^2~1"]);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(calls.contains("gbp import-orig --no-merge"), "{calls}");
}

#[test]
fn a_signed_tag_follows_gbps_sign_tags() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::write(
        dir.path().join(".gbp.conf"),
        "[DEFAULT]\nsign-tags = True\n",
    )
    .unwrap();
    let (ok, out, _) = fixup(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("git tag -s -m 'Upstream version 1.0' upstream/1.0"),
        "{out}"
    );
}

#[test]
fn a_dry_run_shows_each_step_and_changes_nothing() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, calls) = fixup(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    for step in [
        "$ git fetch --tags origin",
        "$ tar -xf ../damo_1.0.orig.tar.gz -C ",
        "add -A -f .",
        "write-tree",
        "$ env 'GIT_COMMITTER_DATE=1788983049 +0100' git tag -a -m 'Upstream version 1.0' upstream/1.0 ",
        "$ git branch upstream upstream/1.0",
        "pristine-tar commit ../damo_1.0.orig.tar.gz upstream/1.0",
    ] {
        assert!(out.contains(step), "{step}\n{out}");
    }
    // Which top directory gbp strips is only known once unpacked.
    assert!(out.contains("/unpacked/<top-dir>' --git-dir="), "{out}");
    assert!(
        out.contains("note: a real run adds from the tarball's top directory"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
    let p = &dir.path().join("pkg");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
}

#[test]
fn a_dry_run_without_the_orig_names_it_by_a_placeholder_not_a_glob() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::remove_file(dir.path().join("damo_1.0.orig.tar.gz")).unwrap();
    let (ok, out, _) = fixup(&dir, &["--dry-run", "--remote", "origin"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("$ tar -xf '../damo_1.0.orig.tar.<ext>' -C "),
        "{out}"
    );
    assert!(!out.contains(".orig.tar.*"), "{out}");
    // A remote given is passed on to the tag stage.
    assert!(
        out.contains("dbranch update --stage tag --remote origin\n"),
        "{out}"
    );
}

#[test]
fn a_merged_commit_that_is_not_the_tarball_is_not_tagged() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    // The tarball says otherwise.
    let src = dir.path().join("src/damo-1.0");
    std::fs::write(src.join("README"), "something else\n").unwrap();
    let ok = Command::new("tar")
        .args(["-czf", "damo_1.0.orig.tar.gz", "-C", "src", "damo-1.0"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("is not ../damo_1.0.orig.tar.gz as gbp would have imported it"),
        "{out}"
    );
    let p = &dir.path().join("pkg");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn without_a_merge_the_tarball_is_imported_without_merging() {
    // The fixture's main has the upstream commit as plain history, not
    // gbp's merge.
    let dir = fixture();
    let p = &dir.path().join("pkg");
    // An upstream branch at 0.9 to import onto.
    git(p, &["branch", "upstream", "main~2"]);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert_eq!(
        calls.trim(),
        "gbp import-orig --no-merge ../damo_1.0.orig.tar.gz []",
        "{out}"
    );
}

#[test]
fn without_a_merge_or_an_upstream_branch_it_stops_naming_the_remedy() {
    // gbp import-orig refuses a repository with no upstream branch.
    let dir = fixture();
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("there is no upstream branch to import ../damo_1.0.orig.tar.gz onto"),
        "{out}"
    );
    assert!(out.contains("git branch upstream <commit>"), "{out}");
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn with_several_remotes_and_no_terminal_nothing_is_made() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let p = &dir.path().join("pkg");
    let url = dir.path().join("remote.git");
    git(p, &["remote", "add", "salsa", url.to_str().unwrap()]);
    // Both hold main and it tracks neither, so either could be the
    // packaging remote.
    git(p, &["fetch", "-q", "salsa"]);
    git(p, &["branch", "-q", "--unset-upstream", "main"]);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("the import of upstream 1.0 is incomplete here"),
        "{out}"
    );
    assert!(out.contains("--remote"), "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
    // A remote given settles it.
    let (ok, out, _) = fixup(&dir, &["--remote", "salsa"]);
    assert!(ok, "{out}");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_some());
    assert!(
        out.contains("dbranch update --stage tag --remote salsa"),
        "{out}"
    );
}

#[test]
fn component_tarballs_are_refused_before_anything_is_made() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::write(dir.path().join("damo_1.0.orig-vendor.tar.gz"), "x").unwrap();
    std::fs::write(dir.path().join("damo_1.0.orig-vendor.tar.gz.asc"), "x").unwrap();
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("component tarballs (damo_1.0.orig-vendor.tar.gz), which fixup"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
    let p = &dir.path().join("pkg");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
}

#[test]
fn what_the_remote_has_is_brought_in_rather_than_made_again() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let p = &dir.path().join("pkg");
    let upstream = upstream_commit(&dir);
    // Pushed from elsewhere, with pristine-tar's entry.
    git(p, &["tag", "-a", "-m", "theirs", "upstream/1.0", &upstream]);
    git(p, &["push", "-q", "origin", "upstream/1.0"]);
    git(
        p,
        &[
            "push",
            "-q",
            "origin",
            &format!("{upstream}:refs/heads/upstream"),
        ],
    );
    git(p, &["checkout", "-q", "--orphan", "pristine-tar"]);
    git(p, &["rm", "-rq", "--cached", "."]);
    std::fs::write(p.join("damo_1.0.orig.tar.gz.id"), "x\n").unwrap();
    git(p, &["add", "damo_1.0.orig.tar.gz.id"]);
    git(p, &["commit", "-qm", "pristine-tar data"]);
    git(p, &["push", "-q", "origin", "pristine-tar"]);
    git(p, &["switch", "-q", "-f", "main"]);
    git(p, &["branch", "-q", "-D", "pristine-tar"]);
    git(p, &["tag", "-d", "upstream/1.0"]);
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert!(!out.contains("Restore"), "{out}");
    let tag = git_out(p, &["cat-file", "-p", "upstream/1.0"]).unwrap();
    assert!(tag.ends_with("theirs"), "{tag}");
    assert!(git_out(p, &["rev-parse", "pristine-tar"]).is_some());
}

#[test]
fn what_is_restored_is_published_where_it_was_missing_not_on_a_fork() {
    for (command, note) in [
        (&["fixup"][..], "dbranch update --stage tag --remote origin"),
        (
            &["update", "--stage", "import", "--yes"],
            "to publish it: git push origin upstream tag upstream/1.0",
        ),
    ] {
        let dir = fixture();
        merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
        let p = &dir.path().join("pkg");
        git(dir.path(), &["init", "-q", "--bare", "fork.git"]);
        let fork = dir.path().join("fork.git");
        git(p, &["remote", "add", "fork", fork.to_str().unwrap()]);
        git(p, &["config", "branch.main.pushRemote", "fork"]);
        let (ok, out, _) = run(&dir, command[0], &command[1..]);
        assert!(ok, "{out}");
        assert!(out.contains(note), "{out}");
    }
}

#[test]
fn a_fork_pushed_to_is_not_where_a_missing_import_is_looked_for() {
    for command in [&["fixup"][..], &["update", "--stage", "import,tag"]] {
        // The import is complete on origin, which main tracks, and
        // missing here and on the fork.
        let dir = complete_import();
        let p = &dir.path().join("pkg");
        git(
            p,
            &[
                "push",
                "-q",
                "origin",
                "upstream",
                "pristine-tar",
                "upstream/1.0",
            ],
        );
        let entry = git_out(p, &["rev-parse", "pristine-tar"]);
        git(p, &["branch", "-q", "-D", "upstream", "pristine-tar"]);
        git(p, &["tag", "-d", "upstream/1.0"]);
        git(dir.path(), &["init", "-q", "--bare", "fork.git"]);
        let fork = dir.path().join("fork.git");
        git(p, &["remote", "add", "fork", fork.to_str().unwrap()]);
        git(p, &["push", "-q", "fork", "main"]);
        git(p, &["config", "branch.main.pushRemote", "fork"]);
        // Without --yes or a terminal, an update that had anything to
        // restore would stop.
        let (_, out, calls) = run(&dir, command[0], &command[1..]);
        assert!(!out.contains("is incomplete"), "{out}");
        assert!(!calls.contains("pristine-tar commit"), "{calls}");
        assert_eq!(git_out(p, &["rev-parse", "pristine-tar"]), entry, "{out}");
    }
}

#[test]
fn an_upstream_branch_behind_the_tag_is_fast_forwarded() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let p = &dir.path().join("pkg");
    let upstream = upstream_commit(&dir);
    git(p, &["branch", "upstream", &format!("{upstream}^")]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert_eq!(git_out(p, &["rev-parse", "upstream"]), Some(upstream));
}

#[test]
fn a_diverged_upstream_branch_is_left_with_a_warning() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let p = &dir.path().join("pkg");
    let upstream = upstream_commit(&dir);
    let other = git_out(
        p,
        &[
            "commit-tree",
            "-m",
            "someone else's",
            &format!("{upstream}^{{tree}}"),
        ],
    )
    .unwrap();
    git(p, &["branch", "upstream", &other]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("upstream has diverged from upstream/1.0"),
        "{out}"
    );
    assert_eq!(git_out(p, &["rev-parse", "upstream"]), Some(other));
}

#[test]
fn a_complete_import_is_left_alone() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    // pristine-tar is a stub, so add its entry by hand.
    let p = &dir.path().join("pkg");
    git(p, &["checkout", "-q", "--orphan", "pristine-tar"]);
    git(p, &["rm", "-rq", "--cached", "."]);
    std::fs::write(p.join("damo_1.0.orig.tar.gz.delta"), "x\n").unwrap();
    git(p, &["add", "damo_1.0.orig.tar.gz.delta"]);
    git(p, &["commit", "-qm", "pristine-tar data"]);
    git(p, &["switch", "-q", "-f", "main"]);
    std::fs::remove_file(dir.path().join("calls")).unwrap();
    // Complete here, so the remote isn't fetched: an unreachable one
    // doesn't matter.
    git(
        p,
        &["remote", "set-url", "origin", "/nonexistent/remote.git"],
    );
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert!(!out.contains("Restore"), "{out}");
    assert!(!out.contains("git fetch"), "{out}");
}

#[test]
fn without_a_terminal_a_missing_orig_stops_with_the_download_commands() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let orig = dir.path().join("damo_1.0.orig.tar.gz");
    let sum = Command::new("sha256sum").arg(&orig).output().unwrap();
    let sum = String::from_utf8_lossy(&sum.stdout);
    let sum = sum.split_whitespace().next().unwrap();
    std::fs::remove_file(&orig).unwrap();
    std::fs::write(
        dir.path().join("rmadison.out"),
        "damo | 1.0-1 | unstable | source\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("archive.dsc"),
        format!(
            "Format: 3.0 (quilt)\nSource: damo\nVersion: 1.0-1\nChecksums-Sha256:\n \
             {sum} 10 damo_1.0.orig.tar.gz\n"
        ),
    )
    .unwrap();
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    // Worded for the restore, with nothing of ours to move aside.
    assert!(
        out.contains("and here there is no orig tarball: the restored refs are made from"),
        "{out}"
    );
    assert!(
        out.contains("there is no orig tarball here; run, from the repository:"),
        "{out}"
    );
    assert!(
        out.contains("-o ../damo_1.0.orig.tar.gz.dbranch-download"),
        "{out}"
    );
    assert!(!out.contains("dbranch-replaced"), "{out}");
    assert!(!out.contains("this build"), "{out}");
    assert!(!calls.contains("pristine-tar"), "{calls}");
    let p = &dir.path().join("pkg");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
}

#[test]
fn an_update_without_a_terminal_stops_before_importing_on_an_incomplete_import() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, calls) = update(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("the import of upstream 1.0 is incomplete (the tag upstream/1.0, "),
        "{out}"
    );
    assert!(out.contains("restore it first (dbranch fixup)"), "{out}");
    assert!(!calls.contains("import-orig"), "{calls}");
    let p = &dir.path().join("pkg");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_none());
}

#[test]
fn an_update_with_yes_restores_the_last_import_then_imports() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, calls) = update(&dir, &["--yes"]);
    assert!(ok, "{out}");
    let p = &dir.path().join("pkg");
    assert_eq!(
        git_out(p, &["rev-parse", "upstream/1.0^{commit}"]),
        Some(upstream_commit(&dir))
    );
    // Restored first, then the new upstream imported on top.
    let restored = calls.find("pristine-tar commit").expect(&calls);
    let imported = calls.find("gbp import-orig --uscan").expect(&calls);
    assert!(restored < imported, "{calls}");
}

#[test]
fn an_update_dry_run_narrates_the_restore_before_the_import() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, calls) = update(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    let tag = out
        .find("git tag -a -m 'Upstream version 1.0'")
        .expect(&out);
    let import = out.find("gbp import-orig --uscan").expect(&out);
    assert!(tag < import, "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert!(
        out.contains("note: a real run ends with the command"),
        "{out}"
    );
}

/// An incomplete import, whose restore makes the refs it should, with
/// the Debian tag made already, and a fork `main` is pushed to.
fn incomplete_with_a_fork() -> tempfile::TempDir {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::write(dir.path().join("makes-refs"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["tag", "debian/1.0-1"]);
    git(dir.path(), &["init", "-q", "--bare", "fork.git"]);
    let fork = dir.path().join("fork.git");
    git(p, &["remote", "add", "fork", fork.to_str().unwrap()]);
    git(p, &["config", "branch.main.pushRemote", "fork"]);
    dir
}

/// The command that publishes all of the import on `origin`.
const PUBLISH_ALL: &str = "note: origin still lacks part of upstream 1.0's import; to \
                           publish it: git push origin upstream pristine-tar tag upstream/1.0";

#[test]
fn an_update_ends_with_what_its_push_left_unpublished() {
    // Pushed to the fork: origin has nothing of it.
    let dir = incomplete_with_a_fork();
    let (ok, out, _) = run(&dir, "update", &["--stage", "import,tag", "--yes"]);
    assert!(ok, "{out}");
    let pushed = out.find("fork.git").expect(&out);
    assert!(out.find(PUBLISH_ALL).expect(&out) > pushed, "{out}");

    // Pushed to origin, which has all of it then.
    let dir = incomplete_with_a_fork();
    let args = ["--stage", "import,tag", "--yes", "--remote", "origin"];
    let (ok, out, _) = run(&dir, "update", &args);
    assert!(ok, "{out}");
    assert!(out.contains("remote.git"), "{out}");
    assert!(!out.contains("still lacks part"), "{out}");
    let refs = git_out(&dir.path().join("remote.git"), &["show-ref"]).unwrap();
    assert!(refs.contains("refs/tags/upstream/1.0"), "{refs}");

    // No tag stage, so nothing is pushed.
    let dir = incomplete_with_a_fork();
    let (ok, out, _) = update(&dir, &["--yes", "--remote", "origin"]);
    assert!(ok, "{out}");
    assert!(out.contains(PUBLISH_ALL), "{out}");
}

#[test]
fn an_update_of_an_nmu_says_how_to_publish_what_it_restored() {
    // Its tag stage pushes nothing.
    let dir = incomplete_with_a_fork();
    let p = &dir.path().join("pkg");
    let changelog = std::fs::read_to_string(p.join("debian/changelog")).unwrap();
    let nmu = changelog
        .replace("1.0-1", "1.0-1.1")
        .replace("Initial release.", "Non-maintainer upload.")
        .replace("T <t@x>", "N <n@x>");
    std::fs::write(p.join("debian/changelog"), format!("{nmu}\n{changelog}")).unwrap();
    git(p, &["commit", "-qam", "NMU"]);
    git(p, &["tag", "debian/1.0-1.1"]);
    let args = ["--stage", "import,tag", "--yes", "--remote", "origin"];
    let (ok, out, _) = run(&dir, "update", &args);
    assert!(ok, "{out}");
    assert!(out.contains("an NMU's release is not pushed"), "{out}");
    assert!(out.contains(PUBLISH_ALL), "{out}");
}

#[test]
fn an_update_that_stops_after_the_restore_says_how_to_publish_it() {
    // The stand-in for gbp makes no Debian tag, which stops the run.
    let dir = incomplete_with_a_fork();
    let p = &dir.path().join("pkg");
    git(p, &["tag", "-d", "debian/1.0-1"]);
    let args = ["--stage", "import,tag", "--yes", "--remote", "origin"];
    let (ok, out, _) = run(&dir, "update", &args);
    assert!(!ok, "{out}");
    let note = out.find(PUBLISH_ALL).expect(&out);
    assert!(
        note < out.find("gbp tag did not make").expect(&out),
        "{out}"
    );
}

#[test]
fn only_what_the_packaging_remote_lacks_is_named() {
    // Someone pushed the upstream branch, and no more.
    let dir = incomplete_with_a_fork();
    let p = &dir.path().join("pkg");
    let upstream = format!("{}:refs/heads/upstream", upstream_commit(&dir));
    git(p, &["push", "-q", "origin", &upstream]);
    let (ok, out, _) = update(&dir, &["--yes"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("git push origin pristine-tar tag upstream/1.0"),
        "{out}"
    );

    // The new upstream, imported on top, isn't published along with it.
    let dir = incomplete_with_a_fork();
    std::fs::write(dir.path().join("makes-refs-anew"), "").unwrap();
    let p = &dir.path().join("pkg");
    let (ok, out, _) = update(&dir, &["--yes"]);
    assert!(ok, "{out}");
    let entry = git_out(p, &["rev-parse", "pristine-tar^"]).unwrap();
    let publish = format!(
        "git push origin 'upstream/1.0^{{commit}}:refs/heads/upstream' \
         {entry}:refs/heads/pristine-tar tag upstream/1.0"
    );
    assert!(out.contains(&publish), "{out}");

    // With no remote at all, there is none to ask.
    let dir = incomplete_with_a_fork();
    let p = &dir.path().join("pkg");
    git(p, &["remote", "remove", "origin"]);
    git(p, &["remote", "remove", "fork"]);
    let (ok, out, _) = update(&dir, &["--yes"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("note: no remote has part of") && out.contains("git push <remote> upstream"),
        "{out}"
    );
}

/// The fixture with its upstream 1.0 import complete: tag, upstream
/// branch and `pristine-tar` entry, and no calls recorded yet.
fn complete_import() -> tempfile::TempDir {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    let p = &dir.path().join("pkg");
    git(p, &["checkout", "-q", "--orphan", "pristine-tar"]);
    git(p, &["rm", "-rq", "--cached", "."]);
    std::fs::write(p.join("damo_1.0.orig.tar.gz.delta"), "x\n").unwrap();
    git(p, &["add", "damo_1.0.orig.tar.gz.delta"]);
    git(p, &["commit", "-qm", "pristine-tar data"]);
    git(p, &["switch", "-q", "-f", "main"]);
    std::fs::remove_file(dir.path().join("calls")).unwrap();
    dir
}

/// Link imports to upstream's git tags in `debian/gbp.conf`, the way
/// distribution-gpg-keys does, committed.
fn link_imports_to_upstream_tags(dir: &tempfile::TempDir) {
    let p = &dir.path().join("pkg");
    std::fs::write(
        p.join("debian/gbp.conf"),
        "[DEFAULT]\ndebian-branch = main\nupstream-branch = upstream\npristine-tar = True\n\n\
         [import-orig]\nupstream-vcs-tag = damo-%(version)s\n",
    )
    .unwrap();
    git(p, &["commit", "-qam", "link imports to upstream's tags"]);
}

/// Upstream's repository as the `github` remote, holding the tag of
/// the release to import, `damo-1.1`.
fn add_upstream_remote(dir: &tempfile::TempDir) {
    let upstream = dir.path().join("upstream.git");
    git(
        dir.path(),
        &["init", "-q", "-b", "main", upstream.to_str().unwrap()],
    );
    for (k, v) in [
        ("user.name", "U"),
        ("user.email", "u@x"),
        ("commit.gpgsign", "false"),
    ] {
        git(&upstream, &["config", k, v]);
    }
    git(
        &upstream,
        &["commit", "-q", "--allow-empty", "-m", "release 1.1"],
    );
    git(&upstream, &["tag", "damo-1.1"]);
    let p = &dir.path().join("pkg");
    git(p, &["remote", "add", "github", upstream.to_str().unwrap()]);
}

#[test]
fn an_update_linked_to_upstream_tags_fetches_them_before_importing() {
    let dir = complete_import();
    link_imports_to_upstream_tags(&dir);
    add_upstream_remote(&dir);
    let p = &dir.path().join("pkg");
    // A fork main pushes to, which is not the packaging remote either,
    // and a remote that can't be fetched.
    git(
        p,
        &[
            "remote",
            "add",
            "fork",
            dir.path().join("remote.git").to_str().unwrap(),
        ],
    );
    git(p, &["config", "branch.main.pushRemote", "fork"]);
    git(
        p,
        &[
            "remote",
            "add",
            "stale",
            dir.path().join("gone.git").to_str().unwrap(),
        ],
    );
    let (ok, out, calls) = update(&dir, &["--explain"]);
    assert!(ok, "{out}");
    assert!(out.contains("Fetch fork's tags"), "{out}");
    assert!(
        out.contains(
            "warning: could not fetch stale's tags; the import needs upstream's tag for the \
             new version (damo-%(version)s)"
        ),
        "{out}"
    );
    let fetch = out
        .find("Fetch github's tags, which gbp.conf's upstream-vcs-tag links the import to")
        .expect(&out);
    let import = out.find("gbp import-orig --uscan").expect(&out);
    assert!(fetch < import, "{out}");
    assert!(git_out(p, &["rev-parse", "-q", "--verify", "refs/tags/damo-1.1"]).is_some());
    // Only upstream's remote: origin is the packaging one.
    assert!(!out.contains("Fetch origin's tags"), "{out}");
    assert!(calls.starts_with("gbp import-orig --uscan"), "{calls}");
}

#[test]
fn an_update_linked_to_upstream_tags_with_no_upstream_remote_fetches_the_packaging_ones() {
    let dir = complete_import();
    link_imports_to_upstream_tags(&dir);
    let (ok, out, calls) = update(&dir, &["--explain"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "note: gbp.conf links each import to upstream's git tag \
             (upstream-vcs-tag = damo-%(version)s), and there is no remote besides origin \
             holding upstream's repository; if the import can't find the tag, add it \
             (git remote add upstream-git <url>) and rerun; not as \"upstream\""
        ),
        "{out}"
    );
    let fetch = out.find("$ git fetch --tags origin").expect(&out);
    let import = out.find("gbp import-orig --uscan").expect(&out);
    assert!(fetch < import, "{out}");
    // Fetched before any work, and not again.
    assert_eq!(out.matches("$ git fetch --tags origin").count(), 1, "{out}");
    assert!(calls.starts_with("gbp import-orig --uscan"), "{calls}");
}

#[test]
fn an_update_on_a_complete_import_just_imports() {
    let dir = complete_import();
    let (ok, out, calls) = update(&dir, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("Restore"), "{out}");
    assert!(calls.starts_with("gbp import-orig --uscan"), "{calls}");
}

#[test]
fn an_update_that_imports_the_last_upstream_afresh_names_its_tag_push() {
    // No merge names the tag, so the restore imports the tarball.
    let dir = fixture();
    std::fs::write(dir.path().join("makes-refs"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["branch", "upstream", "main~2"]);
    let (ok, out, calls) = update(&dir, &["--yes"]);
    assert!(ok, "{out}");
    let restored = calls.find("gbp import-orig --no-merge").expect(&calls);
    let imported = calls.find("gbp import-orig --uscan").expect(&calls);
    assert!(restored < imported, "{calls}");
    assert!(
        out.contains("git push origin upstream tag upstream/1.0"),
        "{out}"
    );
    // And fixup says how to publish it, too.
    let dir = fixture();
    git(&dir.path().join("pkg"), &["branch", "upstream", "main~2"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("dbranch update --stage tag"), "{out}");
}

#[test]
fn fixup_fetches_upstream_tags_before_importing_the_last_tarball() {
    let dir = fixture();
    let p = &dir.path().join("pkg");
    git(p, &["branch", "upstream", "main~2"]);
    link_imports_to_upstream_tags(&dir);
    add_upstream_remote(&dir);
    let (ok, out, calls) = fixup(&dir, &["--explain"]);
    assert!(ok, "{out}");
    let fetch = out.find("Fetch github's tags").expect(&out);
    let import = out.find("gbp import-orig --no-merge").expect(&out);
    assert!(fetch < import, "{out}");
    assert!(calls.contains("gbp import-orig --no-merge"), "{calls}");
}

#[test]
fn an_update_after_an_import_done_earlier_goes_on_without_another_entry() {
    // `--stage import` imported 1.0 and wrote 1.0-1, not yet released.
    let dir = complete_import();
    std::fs::write(dir.path().join("up-to-date"), "").unwrap();
    let (ok, out, calls) = update(&dir, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "note: 1.0 was imported already (upstream/1.0), and debian/changelog's 1.0-1 is \
             not released yet (no debian/1.0-1): keeping that import and its changelog \
             entry, and going on"
        ),
        "{out}"
    );
    assert!(!calls.contains("gbp dch"), "{calls}");
}

/// Mark the top changelog entry as not released yet.
fn unrelease(dir: &tempfile::TempDir) {
    let p = &dir.path().join("pkg");
    let changelog = p.join("debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace(") unstable;", ") UNRELEASED;")).unwrap();
    git(p, &["commit", "-qam", "not released yet"]);
}

#[test]
fn an_unreleased_entry_imported_earlier_is_not_built_or_uploaded() {
    let dir = complete_import();
    std::fs::write(dir.path().join("up-to-date"), "").unwrap();
    unrelease(&dir);
    for last in ["upload", "tag"] {
        let stages = format!("import,source,{last}");
        let args = ["--stage", &stages, "--upload-target", "x"];
        let (ok, out, calls) = run(&dir, "update", &args);
        assert!(!ok, "{out}");
        assert!(!calls.contains("debuild"), "{calls}");
        assert!(!calls.contains("dput"), "{calls}");
        assert!(
            out.contains(
                "the top changelog entry, damo 1.0-1, is UNRELEASED, and only a release is \
                 uploaded or tagged; release it (dch -r ''), commit, then rerun"
            ),
            "{out}"
        );
    }
    // An import alone, to go on working on the entry, is fine.
    let (ok, out, _) = update(&dir, &[]);
    assert!(ok, "{out}");
}

#[test]
fn a_dry_run_goes_past_an_unreleased_entry_the_import_would_release() {
    let dir = complete_import();
    unrelease(&dir);
    let args = ["--stage", "import,tag", "--dry-run"];
    let (ok, out, _) = run(&dir, "update", &args);
    assert!(ok, "{out}");
    assert!(
        out.contains("note: unless an earlier stage releases it: the top changelog entry"),
        "{out}"
    );
    assert!(out.contains("$ gbp tag"), "{out}");
}

#[test]
fn an_update_with_nothing_newer_than_a_release_stops() {
    let dir = complete_import();
    std::fs::write(dir.path().join("up-to-date"), "").unwrap();
    git(&dir.path().join("pkg"), &["tag", "debian/1.0-1"]);
    let (ok, out, calls) = update(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "uscan finds no upstream release newer than 1.0, and 1.0-1 is already released \
             (debian/1.0-1): there is nothing to update"
        ),
        "{out}"
    );
    assert!(!calls.contains("gbp dch"), "{calls}");
}

#[test]
fn an_update_of_a_native_version_with_nothing_newer_stops() {
    let dir = complete_import();
    std::fs::write(dir.path().join("up-to-date"), "").unwrap();
    let p = &dir.path().join("pkg");
    let changelog = std::fs::read_to_string(p.join("debian/changelog")).unwrap();
    std::fs::write(
        p.join("debian/changelog"),
        changelog.replacen("damo (1.0-1)", "damo (1.0)", 1),
    )
    .unwrap();
    git(p, &["commit", "-qam", "native"]);
    let (ok, out, _) = update(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("uscan finds no upstream release newer than 1.0: there is nothing to update"),
        "{out}"
    );
}

#[test]
fn the_packaging_branch_is_known_whatever_files_gbp_is_told_to_read() {
    // GBP_CONF_FILES leaves out the repository's own gbp.conf, which
    // still says which branch is the Debian one: fixing it up restores
    // the import, which a rebuild branch's fixup doesn't.
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let home = dir.path().join(".gbp.conf");
    std::fs::write(&home, "[DEFAULT]\npristine-tar = True\n").unwrap();
    let (ok, out, _) = run_with(&dir, "fixup", &["--dry-run"], home.to_str().unwrap());
    assert!(ok, "{out}");
    assert!(out.contains("$ git branch upstream upstream/1.0"), "{out}");
}

#[test]
fn a_rebuild_branch_is_not_the_debian_branch_once_fixed_up() {
    // The import is incomplete, which only the Debian branch's fixup
    // restores.
    for branch in ["ubuntu/noble", "trixie"] {
        rebuild_branch_fixed_up_twice(branch);
    }
}

fn rebuild_branch_fixed_up_twice(branch: &str) {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", branch]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    let conf = std::fs::read_to_string(p.join("debian/gbp.conf")).unwrap();
    assert!(
        conf.contains(&format!("debian-branch = {branch}")),
        "{conf}"
    );
    let tip = git_out(p, &["rev-parse", "HEAD"]);
    let (ok, out, calls) = fixup(&dir, &["--explain"]);
    assert!(ok, "{out}");
    assert!(!out.contains("Restore"), "{out}");
    assert!(!out.contains("git fetch"), "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert_eq!(git_out(p, &["rev-parse", "HEAD"]), tip, "{out}");
}

#[test]
fn the_debian_branch_is_known_from_a_rebuild_branch() {
    let dir = complete_import();
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    let tip = git_out(p, &["rev-parse", "main"]);
    git(p, &["switch", "-q", "-c", "ubuntu/noble"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    // main stays as it is: no PPA settings are committed to it.
    let (ok, out, _) = fixup(&dir, &["main"]);
    assert!(ok, "{out}");
    assert_eq!(git_out(p, &["rev-parse", "main"]), tip, "{out}");
    // The same when only remotes have it: the one --remote names.
    git(p, &["push", "-q", "origin", "main"]);
    git(dir.path(), &["init", "-q", "--bare", "fork.git"]);
    let fork = dir.path().join("fork.git");
    git(p, &["remote", "add", "fork", fork.to_str().unwrap()]);
    git(p, &["push", "-q", "fork", "ubuntu/noble:main"]);
    git(p, &["switch", "-q", "ubuntu/noble"]);
    git(p, &["branch", "-q", "-D", "main"]);
    let (ok, out, _) = fixup(&dir, &["main", "--remote", "origin"]);
    assert!(ok, "{out}");
    assert_eq!(git_out(p, &["rev-parse", "main"]), tip, "{out}");
}

#[test]
fn a_rebuild_branch_is_repaired_from_the_debian_branch_whatever_its_name() {
    // Each names itself in its gbp.conf, as dbranch leaves it, and
    // lacks the CI settings of its kind.
    for (branch, tag, setting) in [
        ("debian/trixie", "", "RELEASE: \"trixie\""),
        (
            "debian/trixie-backports",
            "",
            "RELEASE: \"trixie-backports\"",
        ),
        (
            "ubuntu/devel",
            "debian-tag = ubuntu/%(version)s\n",
            "SALSA_CI_DISABLE_VERSION_BUMP",
        ),
    ] {
        let dir = complete_import();
        std::fs::write(dir.path().join("distro-info"), "").unwrap();
        let p = &dir.path().join("pkg");
        git(p, &["switch", "-q", "-c", branch]);
        let conf = p.join("debian/gbp.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        let own = text.replace("= main\n", &format!("= {branch}\n{tag}"));
        std::fs::write(&conf, own).unwrap();
        git(p, &["rm", "-q", "debian/salsa-ci.yml"]);
        git(p, &["commit", "-qam", "a rebuild branch"]);
        git(p, &["switch", "-q", "main"]);
        let (ok, out, _) = fixup(&dir, &[branch]);
        assert!(ok, "{out}");
        let ci = git_out(p, &["show", &format!("{branch}:debian/salsa-ci.yml")]).unwrap();
        assert!(ci.contains(setting), "{branch}: {ci}");
    }
}

#[test]
fn a_rebuild_branch_is_known_by_a_tag_format_in_its_own_section() {
    let dir = complete_import();
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "trixie"]);
    let conf = p.join("debian/gbp.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    let tag = "
[tag]
debian-tag = debian/%(version)s
";
    std::fs::write(&conf, text + tag).unwrap();
    git(p, &["commit", "-qam", "tags"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    // Fixed up again, without its CI settings: the PPA's are added.
    git(p, &["rm", "-q", "debian/salsa-ci.yml"]);
    git(p, &["commit", "-qm", "no CI"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    let ci = std::fs::read_to_string(p.join("debian/salsa-ci.yml")).unwrap();
    assert!(ci.contains("SALSA_CI_DISABLE_VERSION_BUMP"), "{ci}");
}

#[test]
fn a_maintainers_branch_named_just_after_a_debian_release_is_a_debian_branch() {
    let dir = complete_import();
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "trixie"]);
    let conf = p.join("debian/gbp.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, text.replace("= main\n", "= trixie\n")).unwrap();
    git(p, &["commit", "-qam", "for trixie"]);
    let tip = git_out(p, &["rev-parse", "trixie"]);
    git(p, &["push", "-q", "-u", "origin", "trixie"]);
    // No PPA settings are committed to it, whatever is checked out.
    for checked_out in ["trixie", "main"] {
        git(p, &["switch", "-q", checked_out]);
        let (ok, out, _) = fixup(&dir, &["trixie"]);
        assert!(ok, "{out}");
        assert_eq!(git_out(p, &["rev-parse", "trixie"]), tip, "{out}");
    }
    // Nor when only the remote has it, from a detached HEAD.
    git(p, &["switch", "-q", "--detach", "main"]);
    git(p, &["branch", "-q", "-D", "trixie"]);
    let (ok, out, _) = fixup(&dir, &["trixie"]);
    assert!(ok, "{out}");
    assert_eq!(git_out(p, &["rev-parse", "trixie"]), tip, "{out}");
}

#[test]
fn a_debian_branch_named_in_an_uncommitted_gbp_conf_counts() {
    let dir = complete_import();
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    let conf = p.join("debian/gbp.conf");
    let named = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, named.replace("debian-branch = main\n", "")).unwrap();
    git(p, &["commit", "-qam", "no debian-branch"]);
    git(p, &["push", "-q", "origin", "main"]);
    std::fs::write(&conf, named).unwrap();
    let tip = git_out(p, &["rev-parse", "main"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert_eq!(git_out(p, &["rev-parse", "main"]), tip, "{out}");
}

#[test]
fn a_debian_branch_for_a_stable_release_has_its_import_restored() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    std::fs::write(dir.path().join("distro-info"), "").unwrap();
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "debian/trixie"]);
    let conf = p.join("debian/gbp.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, text.replace("= main", "= debian/trixie")).unwrap();
    git(p, &["commit", "-qam", "for trixie"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(
        git_out(p, &["rev-parse", "-q", "--verify", "upstream/1.0"]).is_some(),
        "{out}"
    );
}

/// Take the local `main` back to its first commit, so it is behind
/// `origin`'s, which has everything.
fn fall_behind(dir: &tempfile::TempDir) -> String {
    let p = &dir.path().join("pkg");
    let tip = git_out(p, &["rev-parse", "main"]).unwrap();
    // An entry for a release this checkout does not have yet.
    let changelog = p.join("debian/changelog");
    let old = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(
        &changelog,
        format!("{}\n{old}", old.replace("1.0-1", "1.0-2")),
    )
    .unwrap();
    git(p, &["commit", "-qam", "release 1.0-2"]);
    git(p, &["push", "-q", "origin", "main"]);
    git(p, &["reset", "-q", "--hard", &tip]);
    // As after a clone that has not fetched since.
    git(p, &["update-ref", "refs/remotes/origin/main", &tip]);
    tip
}

#[test]
fn a_checkout_behind_its_remote_stops_with_the_command_that_catches_up() {
    let dir = complete_import();
    let tip = fall_behind(&dir);
    let p = &dir.path().join("pkg");
    for command in ["fixup", "update"] {
        let (ok, out, calls) = match command {
            "fixup" => fixup(&dir, &[]),
            _ => update(&dir, &[]),
        };
        assert!(!ok, "{out}");
        assert!(
            out.contains(
                "main is 1 commit behind origin/main; fast-forward it first \
                 (git merge --ff-only --no-stat origin/main), then rerun"
            ),
            "{out}"
        );
        assert!(calls.is_empty(), "{calls}");
        assert_eq!(git_out(p, &["rev-parse", "main"]).as_ref(), Some(&tip));
    }
}

#[test]
fn an_update_with_yes_catches_up_before_importing() {
    let dir = complete_import();
    fall_behind(&dir);
    let p = &dir.path().join("pkg");
    let (ok, out, calls) = update(&dir, &["--yes", "--explain"]);
    assert!(ok, "{out}");
    let forward = out
        .find("git merge --ff-only --no-stat origin/main")
        .expect(&out);
    let import = out.find("gbp import-orig --uscan").expect(&out);
    assert!(forward < import, "{out}");
    assert!(calls.starts_with("gbp import-orig --uscan"), "{calls}");
    assert_eq!(
        git_out(p, &["rev-parse", "main"]),
        git_out(p, &["rev-parse", "origin/main"])
    );
}

#[test]
fn a_branch_not_checked_out_is_caught_up_too() {
    let dir = complete_import();
    fall_behind(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "other"]);
    let (ok, out, _) = update(&dir, &["--yes", "--explain", "main"]);
    assert!(ok, "{out}");
    assert!(out.contains("git fetch origin main:main"), "{out}");
}

#[test]
fn a_dry_run_behind_the_remote_narrates_catching_up() {
    let dir = complete_import();
    let tip = fall_behind(&dir);
    let p = &dir.path().join("pkg");
    // A dry run fetches nothing, so goes by the last fetch.
    git(p, &["fetch", "-q", "origin"]);
    let (ok, out, _) = fixup(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("git merge --ff-only --no-stat origin/main"),
        "{out}"
    );
    assert!(
        out.contains("the steps below are for main as it is"),
        "{out}"
    );
    assert_eq!(git_out(p, &["rev-parse", "main"]), Some(tip));
}

#[test]
fn a_branch_that_diverged_from_its_remote_stops_before_any_change() {
    let dir = complete_import();
    fall_behind(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["commit", "-q", "--allow-empty", "-m", "local"]);
    let tip = git_out(p, &["rev-parse", "main"]);
    // What fixup would otherwise commit.
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(out.contains("main and origin/main have diverged"), "{out}");
    assert_eq!(git_out(p, &["rev-parse", "main"]), tip);
}

#[test]
fn a_remote_that_cannot_be_fetched_is_a_warning() {
    let dir = complete_import();
    let p = &dir.path().join("pkg");
    let gone = dir.path().join("gone.git");
    git(p, &["remote", "set-url", "origin", gone.to_str().unwrap()]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("warning: could not fetch origin"), "{out}");
    // And without a remote, there is nothing to compare with.
    git(p, &["remote", "remove", "origin"]);
    let (ok, out, _) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("note: no packaging remote to compare main with"),
        "{out}"
    );
}

#[test]
fn the_remote_is_fetched_once() {
    let dir = fixture();
    merge_upstream(&dir, "Update upstream source from tag 'upstream/1.0'");
    let (ok, out, _) = fixup(&dir, &["--explain"]);
    assert!(ok, "{out}");
    assert_eq!(out.matches("$ git fetch --tags origin").count(), 1, "{out}");
}

#[test]
fn a_branch_pushed_to_a_fork_is_compared_with_the_remote_it_tracks() {
    let dir = complete_import();
    fall_behind(&dir);
    let p = &dir.path().join("pkg");
    // The fork has what the local branch has, and no more.
    let fork = dir.path().join("fork.git");
    git(dir.path(), &["init", "-q", "--bare", "fork.git"]);
    git(p, &["remote", "add", "fork", fork.to_str().unwrap()]);
    git(p, &["push", "-q", "fork", "main"]);
    git(p, &["config", "branch.main.pushRemote", "fork"]);
    let (ok, out, calls) = run(&dir, "update", &["--stage", "import,tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("main is 1 commit behind origin/main"), "{out}");
    assert!(calls.is_empty(), "{calls}");
    // Caught up, the fork is looked at too.
    let (_, out, _) = run(
        &dir,
        "update",
        &["--stage", "import,tag", "--yes", "--explain"],
    );
    assert!(out.contains("Fetch fork, to check"), "{out}");
}

/// Have the archive list `orig`, with the checksum of the local file of
/// that name, as damo 1.0-1's.
fn archive_has(dir: &tempfile::TempDir, orig: &str) {
    // Its signature is listed too, as if it had the same contents.
    let signature = dir.path().join(format!("{orig}.asc"));
    std::fs::copy(dir.path().join(orig), signature).unwrap();
    let sum = Command::new("sha256sum")
        .arg(dir.path().join(orig))
        .output()
        .unwrap();
    let sum = String::from_utf8_lossy(&sum.stdout);
    let sum = sum.split_whitespace().next().unwrap();
    std::fs::write(
        dir.path().join("rmadison.out"),
        "damo | 1.0-1 | unstable | source\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("archive.dsc"),
        format!(
            "Format: 3.0 (quilt)\nSource: damo\nVersion: 1.0-1\nChecksums-Sha256:\n \
             {sum} 10 {orig}\n {sum} 10 {orig}.asc\n {sum} 10 damo_1.0-1.debian.tar.xz\n"
        ),
    )
    .unwrap();
}

/// [`complete_import`], whose `pristine-tar` entry is the `.tar.gz`'s,
/// with the archive's orig being the `.tar.xz` next to the repository.
fn entry_in_another_compression() -> tempfile::TempDir {
    let dir = complete_import();
    let orig = "damo_1.0.orig.tar.xz";
    std::fs::rename(
        dir.path().join("damo_1.0.orig.tar.gz"),
        dir.path().join(orig),
    )
    .unwrap();
    archive_has(&dir, orig);
    dir
}

#[test]
fn an_entry_in_another_compression_than_the_archives_is_not_enough() {
    let dir = entry_in_another_compression();
    let (ok, out, calls) = fixup(&dir, &["--explain"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("pristine-tar's entry for the archive's damo_1.0.orig.tar.xz"),
        "{out}"
    );
    assert!(
        calls.contains("pristine-tar commit ../damo_1.0.orig.tar.xz upstream/1.0"),
        "{calls}"
    );
    // The archive is asked once.
    assert_eq!(calls.matches("rmadison").count(), 1, "{calls}");
    // The tag and branch were there, so are left alone.
    assert!(!out.contains("git tag"), "{out}");
}

#[test]
fn an_update_stops_at_an_entry_in_another_compression_too() {
    let dir = entry_in_another_compression();
    let (ok, out, calls) = update(&dir, &[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "the import of upstream 1.0 is incomplete (pristine-tar's entry for the \
             archive's damo_1.0.orig.tar.xz)"
        ),
        "{out}"
    );
    assert!(!calls.contains("import-orig"), "{calls}");
}

#[test]
fn an_entry_for_the_archives_orig_is_complete() {
    let dir = complete_import();
    archive_has(&dir, "damo_1.0.orig.tar.gz");
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("Restore"), "{out}");
    assert!(!calls.contains("pristine-tar"), "{calls}");
}

#[test]
fn an_entry_counts_when_the_archive_has_no_such_version() {
    let dir = entry_in_another_compression();
    std::fs::write(
        dir.path().join("rmadison.out"),
        "damo | 0.9-1 | unstable | source\n",
    )
    .unwrap();
    let (ok, out, calls) = fixup(&dir, &[]);
    assert!(ok, "{out}");
    assert!(!calls.contains("pristine-tar"), "{calls}");
}

#[test]
fn a_dry_run_says_when_an_entry_would_be_added() {
    let dir = entry_in_another_compression();
    let (ok, out, calls) = fixup(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Check that pristine-tar has an entry for the archive's orig tarball"),
        "{out}"
    );
    assert!(
        out.contains("a real run adds one (pristine-tar commit)"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
}
