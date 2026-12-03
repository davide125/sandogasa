// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The fork and checkout the tool offers once there is an issue: clone
//! the package's CentOS Stream repository, fork it into the person's
//! GitLab namespace, and start the branch the work goes on.
//!
//! Each step is a command a person could type (`centpkg`, `git`), run
//! through [`sandogasa_cli::explain::Ui`], so `--explain` narrates it
//! and `--dry-run` shows it without running anything. Nothing is
//! pushed and no merge request is opened: those stay with the person.

use std::path::Path;

use sandogasa_cbs::remotes::{Remotes, Role};
use sandogasa_cli::explain::Ui;

use crate::guide::{Prepared, work_branch};

/// The commands the steps run, as the words each starts with: `centpkg`
/// and `git`, which a test replaces with scripts.
#[derive(Debug, Clone)]
pub struct Tools {
    pub centpkg: Vec<String>,
    pub git: Vec<String>,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            centpkg: vec!["centpkg".to_string()],
            git: vec!["git".to_string()],
        }
    }
}

/// How to get the tools the steps run, for
/// [`sandogasa_cli::require_tools`].
pub const REQUIRED: &[(&str, &str, Option<&str>)] = &[
    ("centpkg", "sudo dnf install centpkg", Some("--version")),
    ("git", "sudo dnf install git-core", Some("--version")),
];

/// Whether to fork and check out: `--no-fork` says no and `--fork`
/// yes; otherwise it is asked at a terminal through `ask` (unless
/// `--yes`, which answers nothing that writes), and not done where
/// nobody can be asked.
pub fn wanted(
    fork: bool,
    no_fork: bool,
    yes: bool,
    interactive: bool,
    ask: impl FnOnce() -> std::io::Result<bool>,
) -> Result<bool, String> {
    match (no_fork, fork) {
        (true, _) => Ok(false),
        (false, true) => Ok(true),
        (false, false) if interactive && !yes => ask().map_err(|e| e.to_string()),
        (false, false) => Ok(false),
    }
}

/// `centpkg clone -a -b <branch> <package>`: anonymously, since a
/// contributor cannot push to Stream's repository anyway.
pub fn clone_argv(tools: &Tools, branch: &str, package: &str) -> Vec<String> {
    with(&tools.centpkg, &["clone", "-a", "-b", branch, package])
}

/// `centpkg fork`, run in the checkout.
pub fn fork_argv(tools: &Tools) -> Vec<String> {
    with(&tools.centpkg, &["fork"])
}

/// `git fetch <remote> <branch>`, to bring a reused checkout up to
/// date.
pub fn fetch_argv(tools: &Tools, remote: &str, branch: &str) -> Vec<String> {
    with(&tools.git, &["fetch", remote, branch])
}

/// `git switch -c <work> <remote>/<branch>`: the work branch, from
/// where Stream's is.
pub fn switch_argv(tools: &Tools, work: &str, remote: &str, branch: &str) -> Vec<String> {
    with(
        &tools.git,
        &["switch", "-c", work, &format!("{remote}/{branch}")],
    )
}

/// Clone (or reuse) `package`'s checkout under `cwd`, fork it, and
/// start the work branch for `key` from `branch`. `None` under
/// `--dry-run`, where the commands were only shown.
///
/// A fork `centpkg` could not make (no API token is the usual reason)
/// is not an error: how to set it up is said, and the checkout is
/// returned without a fork remote, for the steps to say it is still to
/// do.
pub fn run(
    ui: &Ui,
    tools: &Tools,
    cwd: &Path,
    package: &str,
    branch: &str,
    key: &str,
) -> Result<Option<Prepared>, String> {
    let dir = cwd.join(package);
    let work = work_branch(branch, key);
    let failed = |e: Box<dyn std::error::Error>| e.to_string();

    let stream = if dir.exists() {
        let remotes = remotes(tools, &dir)?;
        let Some(stream) = remotes
            .find(Role::Stream)
            .filter(|r| r.package == package)
            .map(|r| r.name.clone())
        else {
            return Err(format!(
                "{} is there already and is not a checkout of CentOS Stream's {package}: \
                 move it away, or run this from another directory",
                dir.display()
            ));
        };
        ui.step(&format!(
            "Reuse the checkout in {}, fetching {branch} from CentOS Stream",
            dir.display()
        ));
        ui.run_required(&fetch_argv(tools, &stream, branch), &dir)
            .map_err(failed)?;
        stream
    } else {
        ui.step(&format!(
            "Clone {package}'s CentOS Stream repository, anonymously (it is read-only \
             to a contributor)"
        ));
        ui.run_required(&clone_argv(tools, branch, package), cwd)
            .map_err(failed)?;
        "origin".to_string()
    };

    ui.step("Fork it into your GitLab namespace, adding the fork as a remote");
    let forked = ui
        .run_status(&fork_argv(tools), &dir)
        .map_err(|e| format!("cannot run centpkg: {e}"))?
        == 0;
    if !forked {
        eprintln!(
            "warning: centpkg could not make the fork. It needs a GitLab API token in \
             ~/.config/rpkg/centpkg.conf, as `token = <token>` under `[centpkg.distgit]` \
             (create one with the `api` scope at \
             https://gitlab.com/-/user_settings/personal_access_tokens), then \
             `centpkg fork` in {}.",
            dir.display()
        );
    }

    ui.step(&format!(
        "Start the branch for the work, named for the Stream branch and the issue: {work}"
    ));
    if !ui.dry_run && has_branch(tools, &dir, &work) {
        ui.run_required(&with(&tools.git, &["switch", &work]), &dir)
            .map_err(failed)?;
    } else {
        ui.run_required(&switch_argv(tools, &work, &stream, branch), &dir)
            .map_err(failed)?;
    }
    if ui.dry_run {
        return Ok(None);
    }
    let fork_remote = forked
        .then(|| remotes(tools, &dir).ok())
        .flatten()
        .and_then(|r| r.find(Role::Fork).map(|f| f.name.clone()));
    Ok(Some(Prepared {
        dir: package.to_string(),
        work_branch: work,
        fork_remote,
    }))
}

/// `words` after the command `prefix` starts with.
fn with(prefix: &[String], words: &[&str]) -> Vec<String> {
    prefix
        .iter()
        .cloned()
        .chain(words.iter().map(|w| w.to_string()))
        .collect()
}

/// The remotes of the checkout in `dir` that play a part.
fn remotes(tools: &Tools, dir: &Path) -> Result<Remotes, String> {
    let argv = with(&tools.git, &["remote", "-v"]);
    let out = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("cannot run git in {}: {e}", dir.display()))?;
    Ok(Remotes::parse(&String::from_utf8_lossy(&out.stdout)))
}

/// Whether the checkout in `dir` has a local branch `name`.
fn has_branch(tools: &Tools, dir: &Path, name: &str) -> bool {
    let argv = with(
        &tools.git,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    );
    std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What keeps the `git` a stand-in runs from reading the config of
    /// whoever runs the tests: with `commit.gpgsign` set there, the
    /// stand-in's commit would ask for their key, and fail without it.
    const OWN_GIT_CONFIG: &str = "export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1";

    /// A `centpkg` that clones by making a repository whose `origin`
    /// is Stream's, and forks by adding the remote `me`, or fails when
    /// `fork_fails`; and a `git` that fetches nothing. Each logs its
    /// arguments to `log` in `root`.
    pub fn fake_tools(root: &Path, fork_fails: bool) -> Tools {
        let log = root.join("log");
        let centpkg = root.join("centpkg.sh");
        let fork = match fork_fails {
            true => "echo 'no token' >&2; exit 1".to_string(),
            // As centpkg's: a fork that is there already is left alone.
            false => "git remote get-url me >/dev/null 2>&1 || \
                      git remote add me git@gitlab.com:me/centos_rpms_$(basename \"$PWD\").git"
                .to_string(),
        };
        std::fs::write(
            &centpkg,
            format!(
                "{OWN_GIT_CONFIG}\n\
                 echo \"centpkg $*\" >> '{log}'\n\
                 case \"$1\" in\n\
                 clone)\n\
                 git init -q -b \"$4\" \"$5\" && cd \"$5\" || exit 1\n\
                 git -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m init\n\
                 git remote add origin https://gitlab.com/redhat/centos-stream/rpms/$5.git\n\
                 git update-ref \"refs/remotes/origin/$4\" HEAD ;;\n\
                 fork) {fork} ;;\n\
                 esac\n",
                log = log.display()
            ),
        )
        .unwrap();
        let git = root.join("git.sh");
        std::fs::write(
            &git,
            format!(
                "{OWN_GIT_CONFIG}\n\
                 echo \"git $*\" >> '{log}'\n\
                 [ \"$1\" = fetch ] && exit 0\n\
                 exec git \"$@\"\n",
                log = log.display()
            ),
        )
        .unwrap();
        let sh = |script: &Path| vec!["sh".to_string(), script.display().to_string()];
        Tools {
            centpkg: sh(&centpkg),
            git: sh(&git),
        }
    }

    /// What the fake tools were run with, the queries left out.
    pub fn logged(root: &Path) -> Vec<String> {
        std::fs::read_to_string(root.join("log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.starts_with("git remote -v") && !l.starts_with("git rev-parse"))
            .map(str::to_string)
            .collect()
    }

    fn branch_of(dir: &Path) -> String {
        let out = std::process::Command::new("git")
            .args(["branch", "--show-current"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    const QUIET: Ui = Ui {
        explain: false,
        dry_run: false,
        quiet: true,
    };

    #[test]
    fn the_commands_are_centpkgs_and_gits_own() {
        let tools = Tools::default();
        assert_eq!(
            clone_argv(&tools, "c10s", "zlib"),
            ["centpkg", "clone", "-a", "-b", "c10s", "zlib"]
        );
        assert_eq!(fork_argv(&tools), ["centpkg", "fork"]);
        assert_eq!(
            fetch_argv(&tools, "origin", "c10s"),
            ["git", "fetch", "origin", "c10s"]
        );
        assert_eq!(
            switch_argv(&tools, "c10s-RHEL-1", "origin", "c10s"),
            ["git", "switch", "-c", "c10s-RHEL-1", "origin/c10s"]
        );
        assert!(REQUIRED.iter().any(|(exe, _, _)| *exe == "centpkg"));
    }

    #[test]
    fn it_is_asked_only_where_somebody_can_answer() {
        let never = || -> std::io::Result<bool> { panic!("asked") };
        assert_eq!(wanted(false, true, false, true, never), Ok(false));
        assert_eq!(wanted(true, false, true, false, never), Ok(true));
        // --yes alone does not fork, and neither does a run nobody watches.
        assert_eq!(wanted(false, false, true, true, never), Ok(false));
        assert_eq!(wanted(false, false, false, false, never), Ok(false));
        assert_eq!(wanted(false, false, false, true, || Ok(true)), Ok(true));
        assert_eq!(wanted(false, false, false, true, || Ok(false)), Ok(false));
        let broken = || Err(std::io::Error::other("input ended"));
        assert_eq!(
            wanted(false, false, false, true, broken).unwrap_err(),
            "input ended"
        );
    }

    #[test]
    fn a_fresh_run_clones_forks_and_starts_the_work_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = fake_tools(tmp.path(), false);
        let prepared = run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-1234")
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared,
            Prepared {
                dir: "zlib".to_string(),
                work_branch: "c10s-RHEL-1234".to_string(),
                fork_remote: Some("me".to_string()),
            }
        );
        assert_eq!(
            logged(tmp.path()),
            [
                "centpkg clone -a -b c10s zlib",
                "centpkg fork",
                "git switch -c c10s-RHEL-1234 origin/c10s",
            ]
        );
        assert_eq!(branch_of(&tmp.path().join("zlib")), "c10s-RHEL-1234");
    }

    #[test]
    fn a_checkout_of_the_package_is_reused_and_its_branch_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = fake_tools(tmp.path(), false);
        run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-1234").unwrap();
        std::fs::remove_file(tmp.path().join("log")).unwrap();
        // Again: fetched, not cloned, and the branch that is there is
        // switched to rather than made.
        let prepared = run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-1234")
            .unwrap()
            .unwrap();
        assert_eq!(prepared.fork_remote.as_deref(), Some("me"));
        assert_eq!(
            logged(tmp.path()),
            [
                "git fetch origin c10s",
                "centpkg fork",
                "git switch c10s-RHEL-1234",
            ]
        );
        // Another issue on the same checkout gets its own branch.
        run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-99").unwrap();
        assert_eq!(branch_of(&tmp.path().join("zlib")), "c10s-RHEL-99");
    }

    #[test]
    fn a_directory_that_is_not_the_packages_checkout_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = fake_tools(tmp.path(), false);
        std::fs::create_dir(tmp.path().join("zlib")).unwrap();
        let err = run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-1").unwrap_err();
        assert!(
            err.contains("is there already and is not a checkout of CentOS Stream's zlib"),
            "{err}"
        );
        assert!(logged(tmp.path()).is_empty());
    }

    #[test]
    fn a_fork_centpkg_cannot_make_leaves_the_checkout_without_a_fork_remote() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = fake_tools(tmp.path(), true);
        let prepared = run(&QUIET, &tools, tmp.path(), "zlib", "c9s", "RHEL-7")
            .unwrap()
            .unwrap();
        assert_eq!(prepared.fork_remote, None);
        assert_eq!(prepared.work_branch, "c9s-RHEL-7");
        assert_eq!(branch_of(&tmp.path().join("zlib")), "c9s-RHEL-7");
    }

    #[test]
    fn a_dry_run_shows_the_commands_and_runs_none() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = fake_tools(tmp.path(), false);
        let ui = Ui {
            explain: false,
            dry_run: true,
            quiet: true,
        };
        assert_eq!(
            run(&ui, &tools, tmp.path(), "zlib", "c10s", "RHEL-1234"),
            Ok(None)
        );
        assert!(logged(tmp.path()).is_empty());
        assert!(!tmp.path().join("zlib").exists());
    }

    #[test]
    fn a_clone_that_fails_is_an_error_naming_the_command() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = Tools {
            centpkg: vec!["false".to_string()],
            git: vec!["git".to_string()],
        };
        let err = run(&QUIET, &tools, tmp.path(), "zlib", "c10s", "RHEL-1").unwrap_err();
        assert!(
            err.starts_with("false clone -a -b c10s zlib exited with status 1"),
            "{err}"
        );
    }
}
