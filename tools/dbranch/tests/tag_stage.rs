// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch update --stage tag`: bring in the release branches the
//! packaging remote has, tag, then push the release with `git push`.
//! The remote is a bare repository on disk that the real git pushes
//! to, and `gbp`, `dput` and `rmadison` are stubs recording their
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

/// A damo 1.0-1 packaging repository, `pkg`, on `debian/unstable`,
/// pushed to a bare `remote.git` as `origin`, with only the Debian
/// branch on either: what a plain `git clone` leaves. `maintainer` is
/// the control file's Maintainer; the changelog is signed by T <t@x>.
fn fixture(maintainer: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let remote = dir.path().join("remote.git");
    let p = &dir.path().join("pkg");
    std::fs::create_dir_all(p.join("debian")).unwrap();
    git(dir.path(), &["init", "-q", "--bare", "remote.git"]);
    git(p, &["init", "-q", "-b", "debian/unstable"]);
    git(p, &["config", "user.name", "T"]);
    git(p, &["config", "user.email", "t@x"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    git(p, &["config", "tag.gpgsign", "false"]);
    git(p, &["remote", "add", "origin", remote.to_str().unwrap()]);
    std::fs::write(
        p.join("debian/changelog"),
        "damo (1.0-1) unstable; urgency=medium\n\n  * Initial release.\n\n \
         -- T <t@x>  Fri, 13 Nov 2026 21:19:42 +0000\n",
    )
    .unwrap();
    std::fs::write(
        p.join("debian/control"),
        format!("Source: damo\nMaintainer: {maintainer}\n\nPackage: damo\nArchitecture: any\n"),
    )
    .unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "init"]);
    git(p, &["push", "-q", "-u", "origin", "debian/unstable"]);
    std::fs::write(
        dir.path().join("damo_1.0-1_source.changes"),
        "Files:\n damo_1.0-1.dsc\n",
    )
    .unwrap();
    dir
}

/// A maintainer's repository.
fn maintained() -> tempfile::TempDir {
    fixture("T <t@x>")
}

/// Stub `gbp` (`gbp tag` makes `debian/1.0-1`, or the name in
/// `state/tag-name`), `dput` and `rmadison`, plus
/// git, rm and the tools `update` checks for before it starts.
fn stubs(state: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let calls = state.join("calls");
    let calls = calls.display();
    let state = state.display();
    let tools = [
        (
            "gbp",
            format!(
                "[ \"$1\" = --version ] && exit 0\n\
                 echo \"gbp $*\" >> {calls}\n\
                 name=debian/1.0-1\n\
                 [ -e {state}/tag-name ] && read -r name < {state}/tag-name\n\
                 [ \"$1\" = tag ] && git tag \"$name\"\n\
                 exit 0"
            ),
        ),
        ("dput", format!("echo \"dput $*\" >> {calls}")),
        // Checked for up front; the tree is clean, so never run.
        ("dh", "exit 1".to_string()),
        ("pristine-tar", "exit 1".to_string()),
        ("uscan", "exit 1".to_string()),
        (
            "rmadison",
            "printf 'damo | 0.9-1 | unstable | source\\ndamo | 0.9-1 | unstable | amd64\\n'"
                .to_string(),
        ),
    ];
    for (name, body) in tools {
        let path = dir.path().join(name);
        sandogasa_config::test_support::install_stand_in(&path, &format!("#!/bin/sh\n{body}\n"));
    }
    // The clean before tagging runs `rm -f debian/files`.
    for tool in ["git", "rm"] {
        std::os::unix::fs::symlink(which(tool), dir.path().join(tool)).unwrap();
    }
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Run `dbranch update` with `args`, returning success, the output and
/// the stubs' calls.
fn update(dir: &tempfile::TempDir, args: &[&str]) -> (bool, String, String) {
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update"])
        .args(args)
        .current_dir(dir.path().join("pkg"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .env_remove("GBP_CONF_FILES")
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

/// Give the repository the upstream branch and tag, on HEAD.
fn add_upstream(dir: &tempfile::TempDir) {
    let p = &dir.path().join("pkg");
    git(p, &["branch", "upstream"]);
    git(p, &["tag", "upstream/1.0"]);
}

/// The upstream branch and tag, and `pristine-tar`, on the remote only,
/// as a plain `git clone` of it leaves them; gbp.conf turns
/// pristine-tar on.
fn on_the_remote_only(dir: &tempfile::TempDir) {
    let p = &dir.path().join("pkg");
    std::fs::write(
        p.join("debian/gbp.conf"),
        "[DEFAULT]\ndebian-branch = debian/unstable\npristine-tar = True\n",
    )
    .unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "gbp.conf"]);
    git(p, &["push", "-q"]);
    for b in ["upstream", "pristine-tar"] {
        git(p, &["branch", b]);
        git(p, &["push", "-q", "origin", b]);
        git(p, &["branch", "-D", "-q", b]);
    }
    git(p, &["tag", "upstream/1.0"]);
    git(p, &["push", "-q", "origin", "upstream/1.0"]);
    git(p, &["tag", "-d", "upstream/1.0"]);
}

fn local_branch(dir: &tempfile::TempDir, branch: &str) -> Option<String> {
    let out = Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ])
        .current_dir(dir.path().join("pkg"))
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Someone else pushes a commit to the remote's Debian branch.
fn push_on_top(dir: &tempfile::TempDir) {
    let other = dir.path().join("other");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            "-b",
            "debian/unstable",
            "remote.git",
            "other",
        ],
    );
    git(&other, &["config", "user.name", "O"]);
    git(&other, &["config", "user.email", "o@x"]);
    git(&other, &["config", "commit.gpgsign", "false"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(&other, &["push", "-q"]);
}

/// What `rev` is on the remote, if it has it.
fn remote_ref(dir: &tempfile::TempDir, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "-q", &format!("{rev}^{{commit}}")])
        .current_dir(dir.path().join("remote.git"))
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Have the remote refuse every push.
fn refuse_pushes(dir: &tempfile::TempDir) {
    let hook = dir.path().join("remote.git/hooks/pre-receive");
    sandogasa_config::test_support::install_stand_in(&hook, "#!/bin/sh\nexit 1\n");
}

fn remote_tags(dir: &tempfile::TempDir) -> String {
    let out = Command::new("git")
        .args(["tag", "-l"])
        .current_dir(dir.path().join("remote.git"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn the_release_is_tagged_then_pushed_with_its_upstream() {
    let dir = maintained();
    add_upstream(&dir);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(calls.trim(), "gbp tag", "{out}");
    assert!(!out.contains("warning"), "{out}");
    let head = local_branch(&dir, "debian/unstable");
    assert_eq!(remote_ref(&dir, "debian/1.0-1"), head);
    assert_eq!(remote_ref(&dir, "upstream/1.0"), head);
    assert_eq!(remote_ref(&dir, "refs/heads/upstream"), head);
    // In one push, of what the remote lacks: its Debian branch is
    // already there.
    let (_, out, _) = update(&dir, &["--stage", "tag", "--dry-run"]);
    assert!(
        out.contains("$ git push origin tag debian/1.0-1 tag upstream/1.0\n"),
        "{out}"
    );
}

#[test]
fn a_dry_run_pushes_the_upstream_branch_up_to_its_tag() {
    let dir = maintained();
    add_upstream(&dir);
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "$ git push origin tag debian/1.0-1 tag upstream/1.0 \
             \'upstream/1.0^{commit}:refs/heads/upstream\'\n"
        ),
        "{out}"
    );
}

#[test]
fn a_release_with_no_upstream_branch_or_tag_is_pushed_without_them() {
    let dir = maintained();
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(remote_ref(&dir, "debian/1.0-1").is_some());
    assert!(
        out.contains(
            "warning: not here or on origin, so not pushed: upstream tag \
             upstream/1.0, upstream branch upstream; recreate them"
        ),
        "{out}"
    );
}

#[test]
fn a_new_debian_branch_commit_is_pushed_with_the_tags() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["commit", "-q", "--allow-empty", "-m", "release"]);
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    let head = local_branch(&dir, "debian/unstable");
    assert_eq!(remote_ref(&dir, "refs/heads/debian/unstable"), head);
    assert_eq!(remote_ref(&dir, "debian/1.0-1"), head);
}

#[test]
fn a_rerun_after_a_failed_push_pushes_without_tagging_again() {
    let dir = maintained();
    add_upstream(&dir);
    git(&dir.path().join("pkg"), &["tag", "debian/1.0-1"]);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert!(remote_ref(&dir, "debian/1.0-1").is_some());
    // A dry run narrates why.
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("debian/1.0-1 already tags HEAD; not tagging again"),
        "{out}"
    );
}

#[test]
fn a_debian_tag_on_another_commit_stops_the_stage_with_the_remedy() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["tag", "debian/1.0-1"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "later"]);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("debian/1.0-1 already exists, on "), "{out}");
    assert!(out.contains("git tag -d debian/1.0-1"), "{out}");
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn a_remote_ahead_of_an_untagged_release_stops_the_stage() {
    let dir = maintained();
    add_upstream(&dir);
    push_on_top(&dir);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("origin/debian/unstable has commits debian/unstable lacks"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
    assert!(remote_tags(&dir).is_empty());
}

#[test]
fn a_rerun_with_the_remote_ahead_of_the_tagged_release_pushes_what_it_lacks() {
    // Tagged in an earlier run, then pushed on top of: the branch is
    // left as the remote has it, and the rest goes.
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["tag", "debian/1.0-1"]);
    push_on_top(&dir);
    let theirs = remote_ref(&dir, "refs/heads/debian/unstable");
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(calls.is_empty(), "{calls}");
    assert_eq!(remote_ref(&dir, "refs/heads/debian/unstable"), theirs);
    let tags = remote_tags(&dir);
    assert!(tags.contains("debian/1.0-1"), "{tags}");
    assert!(tags.contains("upstream/1.0"), "{tags}");
    assert!(remote_ref(&dir, "refs/heads/upstream").is_some());
}

#[test]
fn a_remote_diverged_from_the_debian_branch_stops_the_stage_before_tagging() {
    let dir = maintained();
    add_upstream(&dir);
    push_on_top(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["commit", "-q", "--allow-empty", "-m", "ours"]);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("origin/debian/unstable has commits debian/unstable lacks"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn remote_names_the_packaging_remote_among_several() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(
        p,
        &[
            "remote",
            "add",
            "fork",
            dir.path().join("remote.git").to_str().unwrap(),
        ],
    );
    git(p, &["fetch", "-q", "fork"]);
    git(p, &["branch", "--unset-upstream", "debian/unstable"]);
    // Both remotes hold the branch, and there is no terminal to ask at.
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("pass --remote <name>"), "{out}");
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--remote", "origin"]);
    assert!(ok, "{out}");
    assert!(remote_ref(&dir, "debian/1.0-1").is_some());
}

#[test]
fn branches_and_tags_only_on_the_remote_are_brought_in_before_the_push() {
    let dir = maintained();
    on_the_remote_only(&dir);
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert!(local_branch(&dir, "upstream").is_some());
    assert!(local_branch(&dir, "pristine-tar").is_some());
    assert!(remote_ref(&dir, "debian/1.0-1").is_some());
}

#[test]
fn a_dry_run_shows_how_the_missing_branches_are_brought_in() {
    let dir = maintained();
    on_the_remote_only(&dir);
    // What a fetch would have brought: the remote-tracking branches.
    git(&dir.path().join("pkg"), &["fetch", "-q", "origin"]);
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("$ git fetch --tags origin"), "{out}");
    assert!(
        out.contains("$ git branch --track upstream origin/upstream"),
        "{out}"
    );
    assert!(
        out.contains("$ git branch --track pristine-tar origin/pristine-tar"),
        "{out}"
    );
    // The branches tracked are what the remote has already.
    assert!(
        out.contains("$ git push origin tag debian/1.0-1 tag upstream/1.0\n"),
        "{out}"
    );
    assert!(!out.contains("warning"), "{out}");
    assert!(local_branch(&dir, "upstream").is_none());
}

#[test]
fn a_branch_behind_the_remote_is_fast_forwarded() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    let old = local_branch(&dir, "upstream").unwrap();
    // The remote's upstream is a commit ahead of the local one.
    git(p, &["switch", "-q", "upstream"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "upstream 1.0"]);
    git(p, &["push", "-q", "origin", "upstream"]);
    git(p, &["reset", "-q", "--hard", &old]);
    git(p, &["switch", "-q", "debian/unstable"]);
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_ne!(local_branch(&dir, "upstream").unwrap(), old);
}

#[test]
fn a_diverged_upstream_branch_stops_the_stage_before_tagging() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    let old = local_branch(&dir, "upstream").unwrap();
    git(p, &["switch", "-q", "upstream"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(p, &["push", "-q", "origin", "upstream"]);
    git(p, &["reset", "-q", "--hard", &old]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "ours"]);
    git(p, &["switch", "-q", "debian/unstable"]);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("upstream and origin/upstream have diverged"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn a_pristine_tar_behind_the_remote_is_fast_forwarded() {
    let dir = maintained();
    on_the_remote_only(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["fetch", "-q", "origin"]);
    git(
        p,
        &[
            "branch",
            "--no-track",
            "pristine-tar",
            "origin/pristine-tar~1",
        ],
    );
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(
        local_branch(&dir, "pristine-tar"),
        remote_ref(&dir, "refs/heads/pristine-tar")
    );
}

#[test]
fn a_local_pristine_tar_ahead_of_the_remote_is_pushed() {
    // A new upstream's tarball, imported here: whatever the Debian
    // branch tracks, the remote gets it.
    let dir = maintained();
    on_the_remote_only(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["fetch", "-q", "origin"]);
    git(
        p,
        &["branch", "--track", "pristine-tar", "origin/pristine-tar"],
    );
    git(p, &["switch", "-q", "pristine-tar"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "damo_1.0.orig"]);
    git(p, &["switch", "-q", "debian/unstable"]);
    git(p, &["branch", "--unset-upstream", "debian/unstable"]);
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(
        remote_ref(&dir, "refs/heads/pristine-tar"),
        local_branch(&dir, "pristine-tar")
    );
}

#[test]
fn an_nmu_needs_no_packaging_remote_to_be_tagged() {
    let dir = fixture("Someone Else <else@x>");
    git(&dir.path().join("pkg"), &["remote", "remove", "origin"]);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(calls.trim(), "gbp tag", "{out}");
    assert!(
        out.contains("to push it there: git push <remote> tag debian/1.0-1 debian/unstable"),
        "{out}"
    );
}

#[test]
fn an_nmu_is_tagged_but_its_push_is_only_printed() {
    let dir = fixture("Someone Else <else@x>");
    add_upstream(&dir);
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(calls.trim(), "gbp tag", "{out}");
    assert!(remote_tags(&dir).is_empty());
    assert!(
        out.contains(
            "note: an NMU's release is not pushed to the maintainer's \
             repository; to push it there: git push origin tag debian/1.0-1 \
             tag upstream/1.0 'upstream/1.0^{commit}:refs/heads/upstream'"
        ),
        "{out}"
    );
}

#[test]
fn a_failed_push_after_the_upload_warns_then_fails_the_run_at_the_end() {
    let dir = maintained();
    add_upstream(&dir);
    refuse_pushes(&dir);
    let (ok, out, calls) = update(
        &dir,
        &["--stage", "upload,tag", "--upload-target", "ftp-master"],
    );
    assert!(!ok, "{out}");
    assert!(calls.contains("dput ftp-master"), "{calls}");
    assert!(
        out.contains("warning: uploaded, but the tag stage failed"),
        "{out}"
    );
    assert!(
        out.contains("uploaded, but the tag stage failed for:\n  debian/unstable: "),
        "{out}"
    );
    assert!(out.contains("rerun only it (--stage tag)"), "{out}");
}

#[test]
fn a_failed_push_without_an_upload_fails_the_run() {
    let dir = maintained();
    add_upstream(&dir);
    refuse_pushes(&dir);
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(!out.contains("tag stage failed for"), "{out}");
}

#[test]
fn an_upstream_branch_on_the_remote_past_the_release_is_not_pushed() {
    // A backport, or upstream's own mainline: the remote's upstream
    // branch already holds upstream/1.0 and more, so pushing the
    // branch up to the tag would be refused as a rewind.
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "upstream"]);
    git(p, &["commit", "-q", "--allow-empty", "-m", "upstream 2.0"]);
    git(p, &["push", "-q", "origin", "upstream"]);
    git(p, &["switch", "-q", "debian/unstable"]);
    let theirs = remote_ref(&dir, "refs/heads/upstream");
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert_eq!(remote_ref(&dir, "refs/heads/upstream"), theirs);
    assert!(remote_ref(&dir, "upstream/1.0").is_some());
}

#[test]
fn whether_it_is_an_nmu_is_read_from_the_branch_being_released() {
    // The checked-out branch is the maintainer's; the one named is an
    // NMU's.
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "nmu"]);
    std::fs::write(
        p.join("debian/control"),
        "Source: damo\nMaintainer: Someone Else <else@x>\n\nPackage: damo\nArchitecture: any\n",
    )
    .unwrap();
    git(p, &["commit", "-qam", "hand over"]);
    git(p, &["switch", "-q", "debian/unstable"]);
    let (ok, out, _) = update(&dir, &["--stage", "tag", "nmu"]);
    assert!(ok, "{out}");
    assert!(remote_tags(&dir).is_empty());
    assert!(out.contains("an NMU's release is not pushed"), "{out}");
}

#[test]
fn a_remote_ahead_stops_an_upload_before_anything_is_uploaded() {
    let dir = maintained();
    add_upstream(&dir);
    push_on_top(&dir);
    let (ok, out, calls) = update(
        &dir,
        // The branch is not caught up, --yes or not: the source package
        // was built from the commit it is on.
        &[
            "--stage",
            "upload,tag",
            "--yes",
            "--upload-target",
            "ftp-master",
        ],
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("origin/debian/unstable has commits debian/unstable lacks"),
        "{out}"
    );
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn a_release_the_import_makes_a_maintainers_is_checked_before_the_upload() {
    // Committed as an NMU, written as the maintainer's: the first guess
    // skips the check, which then runs once the entry is known.
    let dir = fixture("Someone Else <else@x>");
    add_upstream(&dir);
    push_on_top(&dir);
    std::fs::write(
        dir.path().join("pkg/debian/control"),
        "Source: damo\nMaintainer: T <t@x>\n\nPackage: damo\nArchitecture: any\n",
    )
    .unwrap();
    let (ok, out, calls) = update(
        &dir,
        &["--stage", "upload,tag", "--upload-target", "ftp-master"],
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("origin/debian/unstable has commits debian/unstable lacks"),
        "{out}"
    );
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn an_unreleased_entry_is_not_tagged() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    let changelog = p.join("debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace(") unstable;", ") UNRELEASED;")).unwrap();
    git(p, &["commit", "-qam", "unreleased"]);
    for dry_run in [false, true] {
        let mut args = vec!["--stage", "tag"];
        if dry_run {
            args.push("--dry-run");
        }
        let (ok, out, calls) = update(&dir, &args);
        assert!(!ok, "{out}");
        assert!(
            out.contains("the top changelog entry, damo 1.0-1, is UNRELEASED"),
            "{out}"
        );
        assert!(out.contains("dch -r ''"), "{out}");
        assert!(calls.is_empty(), "{calls}");
    }
    assert!(remote_tags(&dir).is_empty());
}

#[test]
fn a_dry_run_from_another_branch_judges_the_entry_to_be_tagged() {
    let dir = maintained();
    add_upstream(&dir);
    let p = &dir.path().join("pkg");
    git(p, &["switch", "-q", "-c", "work"]);
    let changelog = p.join("debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace(") unstable;", ") UNRELEASED;")).unwrap();
    git(p, &["commit", "-qam", "unreleased"]);
    let dry = |branch: &str| {
        let args = [branch, "--stage", "tag", "--dry-run"];
        update(&dir, &args)
    };
    let (ok, out, _) = dry("debian/unstable");
    assert!(ok, "{out}");
    git(p, &["switch", "-q", "debian/unstable"]);
    let (ok, out, _) = dry("work");
    assert!(!ok, "{out}");
    assert!(out.contains("is UNRELEASED"), "{out}");
}

#[test]
fn a_previous_releases_tag_does_not_let_a_remote_ahead_through_before_the_work() {
    // Before an upload (or an import), the tip still carries the last
    // release's tag: that is no rerun of the tag stage.
    let dir = maintained();
    add_upstream(&dir);
    git(&dir.path().join("pkg"), &["tag", "debian/1.0-1"]);
    push_on_top(&dir);
    let (ok, out, calls) = update(
        &dir,
        &["--stage", "upload,tag", "--upload-target", "ftp-master"],
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("origin/debian/unstable has commits debian/unstable lacks"),
        "{out}"
    );
    assert!(!calls.contains("dput"), "{calls}");
}

#[test]
fn packaged_from_upstreams_git_a_missing_upstream_branch_is_no_warning() {
    let dir = maintained();
    let p = &dir.path().join("pkg");
    std::fs::write(
        p.join("debian/gbp.conf"),
        "[DEFAULT]\ndebian-branch = debian/unstable\nupstream-tag = v%(version)s\n",
    )
    .unwrap();
    git(p, &["add", "-A"]);
    git(p, &["commit", "-qm", "gbp.conf"]);
    git(p, &["push", "-q"]);
    git(p, &["tag", "v1.0"]);
    git(
        p,
        &[
            "remote",
            "add",
            "upstream",
            dir.path().join("remote.git").to_str().unwrap(),
        ],
    );
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--remote", "origin"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert!(remote_ref(&dir, "v1.0").is_some());
}

#[test]
fn a_tag_gbp_names_otherwise_stops_the_stage_naming_both() {
    let dir = maintained();
    add_upstream(&dir);
    std::fs::write(dir.path().join("tag-name"), "ubuntu/1.0-1\n").unwrap();
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(!ok, "{out}");
    assert!(out.contains("gbp tag did not make debian/1.0-1"), "{out}");
    assert!(out.contains("gbp config tag.debian-tag"), "{out}");
    assert!(!out.contains("fatal"), "{out}");
    assert!(remote_tags(&dir).is_empty());
}

#[test]
fn the_tag_stage_says_why_it_fetches_the_remote_again() {
    let dir = maintained();
    add_upstream(&dir);
    // The tag stage alone: its own check, the only one.
    let (ok, out, _) = update(&dir, &["--stage", "tag", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "Fetch origin before tagging, to check nothing was pushed that debian/unstable \
             lacks"
        ),
        "{out}"
    );
    assert!(!out.contains("before work starts"), "{out}");
    // After an upload too: checked before the work, and again.
    let (_, out, _) = update(&dir, &["--stage", "upload,tag", "--dry-run"]);
    let before = out
        .find("Fetch origin, to check it has no commits debian/unstable lacks before work starts")
        .expect(&out);
    let again = out.find("Fetch origin before tagging").expect(&out);
    assert!(before < again, "{out}");
}

#[test]
fn tags_are_named_as_gbp_names_them_for_each_command() {
    // Upstream's tag from [push], the Debian tag from [tag], over the
    // [DEFAULT]s, and from .git/gbp.conf, which no commit carries.
    let dir = maintained();
    let p = &dir.path().join("pkg");
    git(p, &["branch", "upstream"]);
    git(p, &["tag", "v1.0"]);
    std::fs::write(
        p.join(".git/gbp.conf"),
        "[DEFAULT]\nupstream-tag = wrong/%(version)s\ndebian-tag = wrong/%(version)s\n\
         [push]\nupstream-tag = v%(version)s\ndebian-tag = wrong/%(version)s\n\
         [tag]\ndebian-tag = release/%(version)s\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("tag-name"), "release/1.0-1\n").unwrap();
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert_eq!(calls.trim(), "gbp tag", "{out}");
    assert!(remote_ref(&dir, "release/1.0-1").is_some(), "{out}");
    assert!(remote_ref(&dir, "v1.0").is_some(), "{out}");
    assert!(remote_ref(&dir, "refs/heads/upstream").is_some(), "{out}");
    // A rerun sees the tag on HEAD, and doesn't call gbp tag again.
    let (ok, out, calls) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert_eq!(calls.trim(), "gbp tag", "{out}");
}

#[test]
fn an_upstream_tag_and_branch_set_to_nothing_are_not_pushed() {
    let dir = maintained();
    add_upstream(&dir);
    std::fs::write(
        dir.path().join("pkg/.git/gbp.conf"),
        "[push]\nupstream-tag =\nupstream-branch =\n",
    )
    .unwrap();
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert_eq!(remote_tags(&dir).trim(), "debian/1.0-1", "{out}");
    assert!(remote_ref(&dir, "refs/heads/upstream").is_none(), "{out}");
}

#[test]
fn an_upstream_branch_with_no_tag_to_stop_at_is_pushed_whole() {
    let dir = maintained();
    git(&dir.path().join("pkg"), &["branch", "upstream"]);
    std::fs::write(
        dir.path().join("pkg/.git/gbp.conf"),
        "[push]\nupstream-tag =\n",
    )
    .unwrap();
    let (ok, out, _) = update(&dir, &["--stage", "tag"]);
    assert!(ok, "{out}");
    assert!(!out.contains("warning"), "{out}");
    assert_eq!(
        remote_ref(&dir, "refs/heads/upstream"),
        local_branch(&dir, "upstream")
    );
}

#[test]
fn pristine_tar_on_for_imports_alone_is_pushed_unless_push_turns_it_off() {
    for (push, pushed) in [("", true), ("[push]\npristine-tar = False\n", false)] {
        let dir = maintained();
        add_upstream(&dir);
        let p = &dir.path().join("pkg");
        git(p, &["branch", "pristine-tar"]);
        std::fs::write(
            p.join(".git/gbp.conf"),
            format!("[import-orig]\npristine-tar = True\n{push}"),
        )
        .unwrap();
        let (ok, out, _) = update(&dir, &["--stage", "tag"]);
        assert!(ok, "{out}");
        assert_eq!(
            remote_ref(&dir, "refs/heads/pristine-tar").is_some(),
            pushed,
            "{out}"
        );
    }
}
