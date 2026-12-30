// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Small git query helpers (read-only, not narrated — they gather
//! state, they don't perform the workflow) plus external-tool
//! availability checks.

use std::path::Path;
use std::process::Command;

/// List local branch names in `repo`.
pub fn local_branches(repo: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let out = Command::new("git")
        // `%(refname)` and strip, rather than `%(refname:short)`:
        // `:short` gives the shortest *unambiguous* name, so in a
        // repository cloned from upstream's git -- remote `upstream`
        // by convention -- a local branch called `upstream` comes back
        // as `heads/upstream` and matches nothing it is compared with.
        .args(["for-each-ref", "--format=%(refname)", "refs/heads/"])
        .current_dir(repo)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git for-each-ref failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            let l = l.trim();
            l.strip_prefix("refs/heads/").unwrap_or(l).to_string()
        })
        .filter(|l| !l.is_empty())
        .collect())
}

/// The branch a remote's HEAD points at — upstream's mainline, which
/// `debian/gbp.conf` must name as `upstream-branch` because gbp's
/// default is a branch called `upstream` that this layout has no
/// reason to create. `None` when the remote has no HEAD recorded
/// (a clone made with `--no-tags`, or a remote added by hand).
pub fn remote_head(repo: &Path, remote: &str) -> Option<String> {
    let out = Command::new("git")
        .args([
            "symbolic-ref",
            "--quiet",
            "--short",
            &format!("refs/remotes/{remote}/HEAD"),
        ])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let full = String::from_utf8_lossy(&out.stdout).trim().to_string();
    full.strip_prefix(&format!("{remote}/")).map(str::to_string)
}

/// The currently checked-out branch in `repo` — the Debian branch
/// dbranch merges from. Errors on a detached HEAD.
pub fn current_branch(repo: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let out = Command::new("git")
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .current_dir(repo)
        .output()?;
    if !out.status.success() {
        return Err("not on a branch (detached HEAD?); check out the Debian branch first".into());
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        return Err("could not determine the current branch".into());
    }
    Ok(name)
}

/// Paths left unmerged after a merge (conflict-filter `U`).
pub fn unmerged_paths(repo: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let out = Command::new("git")
        .args(["diff", "--name-only", "--diff-filter=U"])
        .current_dir(repo)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// Read a file's contents from a branch without checking it out
/// (`git show <branch>:<path>`). `None` if the path doesn't exist
/// there.
pub fn show_file(repo: &Path, branch: &str, path: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("show")
        .arg(format!("{branch}:{path}"))
        .current_dir(repo)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

/// Whether `branch` has an upstream configured (`<branch>@{upstream}`
/// resolves). Lets the push stage drop the `-u origin <branch>` once
/// tracking is set and just run `git push`.
pub fn has_upstream(repo: &Path, branch: &str) -> bool {
    Command::new("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            &format!("{branch}@{{upstream}}"),
        ])
        .current_dir(repo)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Whether `<remote>/<branch>` exists as a remote-tracking ref
/// (`refs/remotes/<remote>/<branch>`) — i.e. the branch is on the
/// remote and has been fetched, even if it was never checked out
/// locally. Lets dbranch distinguish "branch I haven't created locally
/// yet" from "brand-new branch", so it tracks the existing remote one
/// instead of recreating it from the Debian branch.
pub fn remote_branch_exists(repo: &Path, remote: &str, branch: &str) -> bool {
    Command::new("git")
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{remote}/{branch}"),
        ])
        .current_dir(repo)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Resolve a revision to its full commit SHA (`git rev-parse <rev>`).
/// `None` if it can't be resolved (unknown ref, etc.).
pub fn rev_parse(repo: &Path, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", rev])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// The repository's git directory (`git rev-parse --absolute-git-dir`),
/// a linked worktree's own when `repo` is one.
pub fn git_dir(repo: &Path) -> Option<std::path::PathBuf> {
    rev_parse(repo, "--absolute-git-dir").map(Into::into)
}

/// The committer date of `rev` as seconds since the epoch
/// (`git log -1 --format=%ct <rev>`) — when that tree state came into
/// being, which is what a build artifact's mtime is compared against.
/// `None` if the revision can't be resolved (an empty repository, etc.).
pub fn commit_time(repo: &Path, rev: &str) -> Option<u64> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%ct", rev])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// The host of a remote's URL (e.g. `origin` →
/// `git@salsa.debian.org:…` → `salsa.debian.org`). `None` if the
/// remote is unset or the URL can't be parsed.
pub fn remote_host(repo: &Path, remote: &str) -> Option<String> {
    crate::plan::host_from_remote_url(&remote_url(repo, remote)?)
}

/// A remote's URL (`git remote get-url <remote>`).
pub fn remote_url(repo: &Path, remote: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["remote", "get-url", remote])
        .current_dir(repo)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Tags matching `glob` (all tags when `None`), newest first by
/// version order (`git tag --list --sort=-version:refname`, so `v0.10`
/// sorts above `v0.9`).
pub fn tags_by_version(repo: &Path, glob: Option<&str>) -> Vec<String> {
    let mut cmd = Command::new("git");
    cmd.args(["tag", "--list", "--sort=-version:refname"]);
    if let Some(g) = glob {
        cmd.arg(g);
    }
    cmd.current_dir(repo)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `rev` is an ancestor of (or equal to) `of`
/// (`git merge-base --is-ancestor`).
pub fn is_ancestor(repo: &Path, rev: &str, of: &str) -> bool {
    Command::new("git")
        .args(["merge-base", "--is-ancestor", rev, of])
        .current_dir(repo)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// How many commits `head` has that `base` has not
/// (`git rev-list --count base..head -- <path>`). `None` when either
/// is unknown to this repository.
///
/// `path` is what makes the number mean anything when the branches
/// share an upstream: merging a release tag brings all of upstream's
/// code commits into the range, so comparing two packaging branches
/// without limiting to `debian` counts their work as our divergence.
/// On fnlfmt that was 19 commits against the 1 that was ours.
pub fn commits_ahead(repo: &Path, base: &str, head: &str, path: Option<&str>) -> Option<usize> {
    let range = format!("{base}..{head}");
    let mut args = vec!["rev-list", "--count", &range];
    if let Some(path) = path {
        args.push("--");
        args.push(path);
    }
    let out = Command::new("git")
        .args(&args)
        .current_dir(repo)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().parse().ok())
        .flatten()
}

/// Whether the working tree differs from `HEAD`
/// (`git diff --quiet`, inverted).
///
/// How a reformatting run is told from a no-op: `wrap-and-sort`
/// rewrites in place and says nothing about whether it changed
/// anything, so the tree is what answers.
pub fn is_dirty(repo: &Path) -> bool {
    Command::new("git")
        .args(["diff", "--quiet"])
        .current_dir(repo)
        .status()
        .map(|s| !s.success())
        .unwrap_or(false)
}

/// What `debuild -S` leaves in the tree. It is ignored when deciding
/// whether a tree is [`pristine`], so a second source build of the
/// same tree still counts as clean.
pub const SOURCE_BUILD_LEFTOVER: &str = "debian/files";

/// Whether `git status --porcelain --ignored --untracked-files=all`
/// output describes a tree that holds exactly what `HEAD` does, apart
/// from [`SOURCE_BUILD_LEFTOVER`].
pub fn pristine_status(porcelain: &str) -> bool {
    porcelain
        .lines()
        .filter(|l| !l.is_empty())
        // Untracked or ignored only: a tracked debian/files that was
        // changed or deleted is a real change, and removing it would
        // dirty the tree.
        .all(|l| {
            (l.starts_with("?? ") || l.starts_with("!! "))
                && l.get(3..) == Some(SOURCE_BUILD_LEFTOVER)
        })
}

/// Whether the work tree holds exactly what `HEAD` does: nothing
/// modified, staged, untracked or ignored, apart from
/// [`SOURCE_BUILD_LEFTOVER`].
///
/// Such a tree has nothing for `debian/rules clean` to remove, so a
/// source build can skip it (`-nc`). The clean target loads
/// `debian/rules`, which can need build-deps the host does not have.
/// Ignored files count, since a clean would remove build products
/// that `.gitignore` hides. When git cannot answer, the tree is taken
/// as not pristine, which keeps the clean.
pub fn pristine(repo: &Path) -> bool {
    Command::new("git")
        .args([
            "status",
            "--porcelain",
            "--ignored",
            "--untracked-files=all",
        ])
        .current_dir(repo)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| pristine_status(&String::from_utf8_lossy(&o.stdout)))
}

/// The paths that differ from `HEAD`, untracked ones included but not
/// ignored ones, [`SOURCE_BUILD_LEFTOVER`] or quilt's `.pc`.
pub fn changed_paths(repo: &Path) -> Vec<String> {
    Command::new("git")
        .args([
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain",
            "--no-renames",
            "--untracked-files=normal",
        ])
        .current_dir(repo)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.get(3..))
        .filter(|path| ![SOURCE_BUILD_LEFTOVER, ".pc/"].contains(path))
        .map(str::to_string)
        .collect()
}

/// A remote's branches, as plain names (`debian/latest`), sorted.
pub fn remote_branches(repo: &Path, remote: &str) -> Vec<String> {
    Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(refname:strip=3)",
            &format!("refs/remotes/{remote}/"),
        ])
        .current_dir(repo)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| *l != "HEAD")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `rev`'s tree has `path` (`git ls-tree <rev> -- <path>`).
pub fn tree_has_path(repo: &Path, rev: &str, path: &str) -> bool {
    Command::new("git")
        .args(["ls-tree", rev, "--", path])
        .current_dir(repo)
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

/// `<author> (<date>)` of a revision's commit, for describing it.
pub fn commit_author_date(repo: &Path, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%an (%as)", rev])
        .current_dir(repo)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A commit's committer date in git's internal format
/// (`<unix-time> <offset>`, `git log --date=raw`), which
/// `GIT_COMMITTER_DATE` accepts back.
pub fn commit_date_raw(repo: &Path, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%cd", "--date=raw", rev])
        .current_dir(repo)
        .output()
        .ok()?;
    let date = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !date.is_empty()).then_some(date)
}

/// The upstream commit gbp merged `tag` from into `branch`: the second
/// parent of the merge whose subject names the tag, as `gbp
/// import-orig` writes it (`Update upstream source from tag '<tag>'`),
/// or as git does for a tag merged by hand or by gbp's `merge-mode =
/// merge` (`Merge tag '<tag>' into <branch>`, or `Merge tag '<tag>'`
/// alone into a branch `merge.suppressDest` names, by default
/// `master`).
pub fn merged_upstream_commit(repo: &Path, branch: &str, tag: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "--merges", "--format=%P%x09%s", branch, "--"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let gbp = format!("Update upstream source from tag '{tag}'");
    let by_git = format!("Merge tag '{tag}'");
    let named = |subject: &str| {
        subject.starts_with(&gbp)
            || subject == by_git
            || subject.starts_with(&format!("{by_git} into "))
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| {
            let (parents, subject) = line.split_once('\t')?;
            if !named(subject) {
                return None;
            }
            parents.split_whitespace().nth(1).map(str::to_string)
        })
}

/// The file names in `rev`'s top tree (`git ls-tree --name-only`),
/// empty when there is no such revision.
pub fn top_level_names(repo: &Path, rev: &str) -> Vec<String> {
    let out = Command::new("git")
        .args(["ls-tree", "--name-only", rev])
        .current_dir(repo)
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The last commit in `rev`'s history that changed one of `paths`.
pub fn last_commit_on(repo: &Path, rev: &str, paths: &[String]) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "-1", "--no-show-signature", "--format=%H", rev, "--"])
        .args(paths)
        .current_dir(repo)
        .output()
        .ok()?;
    let commit = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !commit.is_empty()).then_some(commit)
}

/// Write the tree of `rev` without its top-level directories `names`
/// to `repo`'s objects, and return its id.
pub fn write_tree_without(repo: &Path, rev: &str, names: &[&str]) -> Option<String> {
    let listed = Command::new("git")
        .args(["ls-tree", "-z", rev])
        .current_dir(repo)
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    // `<mode> <type> <id>\t<name>`, as mktree reads it.
    let kept: Vec<u8> = listed
        .stdout
        .split_inclusive(|b| *b == 0)
        .filter(|entry| {
            !names.iter().any(|name| {
                entry
                    .strip_suffix(b"\0")
                    .unwrap_or(entry)
                    .ends_with(format!("\t{name}").as_bytes())
            })
        })
        .flatten()
        .copied()
        .collect();
    let mut mktree = Command::new("git")
        .args(["mktree", "-z"])
        .current_dir(repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    std::io::Write::write_all(&mut mktree.stdin.take()?, &kept).ok()?;
    let out = mktree.wait_with_output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !id.is_empty()).then_some(id)
}

/// The configured remotes (`git remote`), in git's (sorted) order.
pub fn remotes(repo: &Path) -> Vec<String> {
    Command::new("git")
        .arg("remote")
        .current_dir(repo)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The remote a branch is configured to push to: `branch.<b>.pushRemote`
/// if set, else `branch.<b>.remote` (its upstream). `None` when neither
/// is set or the branch tracks a local one (`.`).
pub fn branch_remote(repo: &Path, branch: &str) -> Option<String> {
    ["pushRemote", "remote"]
        .iter()
        .find_map(|key| branch_config_remote(repo, branch, key))
}

/// The remote a branch tracks (`branch.<b>.remote`), leaving out a
/// `pushRemote` such as a fork. `None` when unset or local (`.`).
pub fn branch_tracked_remote(repo: &Path, branch: &str) -> Option<String> {
    branch_config_remote(repo, branch, "remote")
}

/// `branch.<b>.<key>`, when set to a remote (not `.`).
fn branch_config_remote(repo: &Path, branch: &str, key: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["config", "--get", &format!("branch.{branch}.{key}")])
        .current_dir(repo)
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty() && v != ".").then_some(v)
}

/// Verify glab has a token for `host` (glab stores one per host), with
/// the exact `glab auth login` command to run if not. Checked before
/// the push stage's CI watch / `watch-ci` so an unauthenticated glab
/// fails up front with a clear remedy instead of a downstream API
/// error. glab's own output is captured and only surfaced on failure —
/// older glab (e.g. 1.53) prints a spurious "Invalid token" warning on
/// a working token, which we'd otherwise dump on every run.
pub fn ensure_glab_auth(repo: &Path, host: &str) -> Result<(), Box<dyn std::error::Error>> {
    let out = Command::new("glab")
        .args(["auth", "status", "--hostname", host])
        .current_dir(repo)
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&out.stderr);
    let detail = detail.trim();
    let remedy = format!("run: glab auth login --hostname {host}");
    if detail.is_empty() {
        Err(format!("glab is not authenticated to {host}; {remedy}").into())
    } else {
        Err(format!("glab is not authenticated to {host}: {detail}\n{remedy}").into())
    }
}

/// Verify the external tools the selected stages need are installed,
/// with an actionable message naming the providing package when one
/// is missing. `git` is always required; the rest are per-stage.
#[allow(clippy::too_many_arguments)]
pub fn ensure_tools(
    need_gbp: bool,
    need_build: bool,
    need_lint: bool,
    need_glab: bool,
    need_upload: bool,
    need_tag: bool,
    need_import: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // (executable, providing package, version/help probe). Most tools
    // answer `--version`; pbuilder-dist doesn't, but `--help` exits 0.
    let mut required: Vec<(&str, &str, Option<&str>)> = vec![("git", "git", Some("--version"))];
    if need_gbp {
        required.push(("gbp", "git-buildpackage", Some("--version")));
    }
    if need_build {
        required.push(("debuild", "devscripts", Some("--version")));
        required.push(("pbuilder-dist", "ubuntu-dev-tools", Some("--help")));
    }
    if need_lint {
        required.push(("lintian", "lintian", Some("--version")));
    }
    if need_glab {
        required.push(("glab", "apt install glab (GitLab CLI)", Some("--version")));
    }
    if need_upload {
        // Probe by $PATH only — dput's `--version` support varies
        // between dput and dput-ng.
        required.push(("dput", "dput", None));
    }
    if need_tag {
        // Probe by $PATH only — `dh` has no reliable side-effect-free
        // version flag (neither `--version` nor `--help` exits 0).
        required.push(("dh", "debhelper", None));
    }
    if need_import {
        // `gbp import-orig --uscan --pristine-tar` needs both.
        required.push(("uscan", "devscripts", Some("--version")));
        required.push(("pristine-tar", "pristine-tar", None));
    }
    sandogasa_cli::require_tools(&required).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_tools_ok_for_present_basics() {
        // git is present in dev/CI; with no extra stages this passes.
        assert!(ensure_tools(false, false, false, false, false, false, false).is_ok());
    }

    #[test]
    fn remote_host_reads_origin_url() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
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
        git(&["init", "-q"]);
        git(&[
            "remote",
            "add",
            "origin",
            "git@salsa.debian.org:python-team/packages/damo.git",
        ]);
        assert_eq!(
            remote_host(p, "origin").as_deref(),
            Some("salsa.debian.org")
        );
        // An unknown remote yields None rather than erroring.
        assert_eq!(remote_host(p, "nope"), None);
    }

    #[test]
    fn only_the_source_builds_leftover_keeps_a_tree_pristine() {
        assert!(pristine_status(""));
        assert!(pristine_status("!! debian/files\n"));
        assert!(pristine_status("?? debian/files\n"));
        assert!(!pristine_status(" M debian/control\n"));
        assert!(!pristine_status(" M debian/files\n"));
        assert!(!pristine_status("D  debian/files\n"));
        assert!(!pristine_status("?? debian/files\n?? notes.txt\n"));
        // A build product .gitignore hides is still something a clean
        // would remove.
        assert!(!pristine_status("!! debian/.debhelper/x\n"));
        assert!(!pristine_status("!! debian/files.new\n"));
    }

    #[test]
    fn pristine_reads_the_real_tree() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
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
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@example.org"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::create_dir(p.join("debian")).unwrap();
        std::fs::write(p.join("debian/control"), "Source: x\n").unwrap();
        std::fs::write(p.join(".gitignore"), "*.o\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        assert!(pristine(p));
        std::fs::write(p.join("debian/files"), "x_1.dsc devel optional\n").unwrap();
        assert!(pristine(p));
        std::fs::write(p.join("a.o"), "").unwrap();
        assert!(!pristine(p), "an ignored build product is not pristine");
        std::fs::remove_file(p.join("a.o")).unwrap();
        std::fs::write(p.join("debian/control"), "Source: y\n").unwrap();
        assert!(!pristine(p));
        // Not a repository: keep the clean.
        let empty = tempfile::tempdir().unwrap();
        assert!(!pristine(empty.path()));
    }

    #[test]
    fn has_upstream_reflects_tracking() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(p)
                    .env("GIT_AUTHOR_NAME", "T")
                    .env("GIT_AUTHOR_EMAIL", "t@x")
                    .env("GIT_COMMITTER_NAME", "T")
                    .env("GIT_COMMITTER_EMAIL", "t@x")
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(p.join("f"), "x").unwrap();
        git(&["add", "-A"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-qm", "init"]);
        assert!(!has_upstream(p, "main"));
        // Fake a fetched remote branch and set main to track it. The
        // remote (with its fetch refspec) is needed for @{upstream} to
        // recognize the ref as a remote-tracking branch.
        git(&["remote", "add", "origin", "/tmp/dbranch-test.git"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&["config", "branch.main.remote", "origin"]);
        git(&["config", "branch.main.merge", "refs/heads/main"]);
        assert!(has_upstream(p, "main"));

        // Remote helpers on the same fixture.
        assert_eq!(
            remote_url(p, "origin").as_deref(),
            Some("/tmp/dbranch-test.git")
        );
        assert_eq!(remote_url(p, "nope"), None);
        assert_eq!(branch_remote(p, "main").as_deref(), Some("origin"));
        assert_eq!(branch_remote(p, "other"), None);
        git(&["remote", "add", "fork", "/tmp/dbranch-fork.git"]);
        assert_eq!(remotes(p), ["fork", "origin"]);
        // pushRemote wins over the upstream's remote.
        git(&["config", "branch.main.pushRemote", "fork"]);
        assert_eq!(branch_remote(p, "main").as_deref(), Some("fork"));
    }

    /// A repository in a temporary directory with one commit of
    /// `file`, and a `git` that runs in it and checks it succeeded.
    fn repo_with(file: &str) -> (tempfile::TempDir, impl Fn(&[&str])) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().to_path_buf();
        let git = move |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&p)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "git {args:?}"
            );
        };
        git(&["init", "-q", "-b", "debian/latest"]);
        git(&["config", "user.email", "t@example.org"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.path().join(file), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        (dir, git)
    }

    #[test]
    fn a_conflicted_merge_leaves_its_paths_unmerged() {
        let (dir, git) = repo_with("changelog");
        let p = dir.path();
        assert!(unmerged_paths(p).unwrap().is_empty());
        git(&["checkout", "-q", "-b", "ubuntu/noble"]);
        std::fs::write(p.join("changelog"), "noble\n").unwrap();
        git(&["commit", "-qam", "noble"]);
        git(&["checkout", "-q", "debian/latest"]);
        std::fs::write(p.join("changelog"), "sid\n").unwrap();
        git(&["commit", "-qam", "sid"]);
        let merged = Command::new("git")
            .args(["merge", "-q", "ubuntu/noble"])
            .current_dir(p)
            .output()
            .unwrap();
        assert!(!merged.status.success(), "the merge conflicts");
        assert_eq!(unmerged_paths(p).unwrap(), ["changelog"]);
        // Not a repository: git's error, not an empty list.
        let empty = tempfile::tempdir().unwrap();
        let err = unmerged_paths(empty.path()).unwrap_err().to_string();
        assert!(err.starts_with("git diff failed"), "{err}");
    }

    #[test]
    fn a_tree_with_a_changed_file_is_dirty() {
        let (dir, _git) = repo_with("control");
        assert!(!is_dirty(dir.path()));
        std::fs::write(dir.path().join("control"), "two\n").unwrap();
        assert!(is_dirty(dir.path()));
    }

    #[test]
    fn a_detached_head_is_not_a_branch_to_merge_from() {
        let (dir, git) = repo_with("control");
        assert_eq!(current_branch(dir.path()).unwrap(), "debian/latest");
        git(&["checkout", "-q", "--detach"]);
        let err = current_branch(dir.path()).unwrap_err().to_string();
        assert!(err.contains("detached HEAD"), "{err}");
    }

    #[test]
    fn ensure_tools_names_the_package_of_a_missing_tool() {
        // Whichever stage tools this host lacks, the error says which
        // package provides the first one missing.
        if let Err(e) = ensure_tools(true, true, true, true, true, true, true) {
            let e = e.to_string();
            let packages = [
                "git-buildpackage",
                "devscripts",
                "ubuntu-dev-tools",
                "lintian",
                "glab",
                "dput",
                "debhelper",
                "pristine-tar",
            ];
            assert!(packages.iter().any(|p| e.contains(p)), "{e}");
        }
    }
}
