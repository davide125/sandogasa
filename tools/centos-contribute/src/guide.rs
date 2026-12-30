// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The steps from an issue to a merge request, as commands a person
//! types: what the tool prints last, for the part it leaves to them.
//!
//! Nothing here tells a contributor to upload sources: the lookaside
//! cache takes them from Red Hat's maintainers only, so a change that
//! needs a new tarball is said to be one for the issue, not for a
//! merge request.

use crate::kind::Kind;

/// What the fork and checkout left behind, for the steps to start from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Prepared {
    /// The checkout, as typed after `cd`.
    pub dir: String,
    /// The branch the work is on.
    pub work_branch: String,
    /// The fork's remote; `None` when the fork is still to be made.
    pub fork_remote: Option<String>,
}

/// One step: what to do, the commands that do it, and what to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub what: String,
    pub commands: Vec<String>,
    pub notes: Vec<String>,
}

/// The branch the work goes on: the Stream branch, then the issue, so
/// the target branch can be read off it (`c10s-RHEL-1234`).
pub fn work_branch(branch: &str, key: &str) -> String {
    format!("{branch}-{key}")
}

/// The line a commit message and the merge request's description carry
/// for the issue.
pub fn resolves(key: &str) -> String {
    format!("Resolves: {key}")
}

/// The lines for `keys`, as a sentence names them: the one line, or a
/// line for each issue, a fix for several CVEs having one for each.
fn resolves_all(keys: &[String]) -> String {
    let lines: Vec<String> = keys.iter().map(|k| format!("`{}`", resolves(k))).collect();
    match lines.as_slice() {
        [one] => one.clone(),
        _ => format!("a line for each issue ({})", lines.join(", ")),
    }
}

/// The steps left for a `kind` contribution to `package` on `branch`
/// under the issues `keys`: all of them, or those after the fork and
/// checkout when that was `prepared`. The work branch is named after
/// the first issue. `has_centpkg` is whether `centpkg` is installed,
/// to say how to get it first.
pub fn steps(
    kind: Kind,
    package: &str,
    branch: &str,
    keys: &[String],
    prepared: Option<&Prepared>,
    has_centpkg: bool,
) -> Vec<Step> {
    let first = keys.first().map(String::as_str).unwrap_or_default();
    let work = prepared.map_or_else(|| work_branch(branch, first), |p| p.work_branch.clone());
    let project = format!("redhat/centos-stream/rpms/{package}");
    let fork_step = Step {
        what: "Fork it into your GitLab namespace".to_string(),
        commands: vec!["centpkg fork".to_string()],
        notes: vec![
            "centpkg fork needs a GitLab API token in ~/.config/rpkg/centpkg.conf, as \
             `token = <token>` under `[centpkg.distgit]`; it names the fork's remote after \
             your GitLab user."
                .to_string(),
            format!(
                "Or fork https://gitlab.com/{project} in GitLab's web UI, and add it \
                 with `git remote add <you> <your fork's SSH URL>`."
            ),
        ],
    };
    let mut steps = Vec::new();
    match prepared {
        None => {
            let mut clone = Step {
                what: format!("Clone {package}'s CentOS Stream repository"),
                commands: vec![
                    format!("centpkg clone -a -b {branch} {package}"),
                    format!("cd {package}"),
                ],
                notes: vec![],
            };
            if !has_centpkg {
                clone.notes.push(
                    "centpkg is not installed: `sudo dnf install centpkg` (on CentOS \
                     Stream and RHEL it is in EPEL)."
                        .to_string(),
                );
            }
            steps.push(clone);
            steps.push(fork_step);
            steps.push(Step {
                what: "Start a branch for the work".to_string(),
                commands: vec![format!("git switch -c {work}")],
                notes: vec![],
            });
        }
        Some(p) => {
            steps.push(Step {
                what: format!("Work in the checkout, on the branch {work}"),
                commands: vec![format!("cd {}", p.dir)],
                notes: vec![],
            });
            if p.fork_remote.is_none() {
                steps.push(fork_step);
            }
        }
    }
    let changelog = format!(
        "bump `Release`, and add a `%changelog` entry that says what changed and \
         carries {}",
        resolves_all(keys)
    );
    steps.push(Step {
        what: match kind {
            Kind::Enhancement => format!("Make the change in {package}.spec: {changelog}"),
            _ => format!(
                "Add the fix as a patch: a `Patch:` line in {package}.spec (applied by \
                 `%autosetup`, or by a `%patch` line of its own), then {changelog}"
            ),
        },
        commands: vec![],
        notes: vec![
            "A change that needs a new source tarball cannot be sent this way: only Red \
             Hat's maintainers can upload sources. Say on the issue what version it \
             needs instead."
                .to_string(),
        ],
    });
    steps.push(Step {
        what: "Build it locally, and test what it builds".to_string(),
        commands: vec!["centpkg mockbuild".to_string()],
        notes: vec![],
    });
    let named: String = keys
        .iter()
        .map(|k| format!(" -m '{}'", resolves(k)))
        .collect();
    // `git commit -a` takes the changes to files git has already, and a
    // patch is a new file: left out, the merge request has the `Patch:`
    // line and no patch.
    let patch = kind != Kind::Enhancement;
    let mut commit = Step {
        what: match (patch, keys) {
            (true, [_]) => "Add the patch and commit, naming the issue in the message",
            (true, _) => "Add the patch and commit, naming each issue in the message",
            (false, [_]) => "Commit, naming the issue in the message",
            (false, _) => "Commit, naming each issue in the message",
        }
        .to_string(),
        commands: vec![format!("git commit -a -s -m '<what changed>'{named}")],
        notes: vec![],
    };
    if patch {
        commit
            .commands
            .insert(0, "git add <the patch file>".to_string());
        commit.notes.push(
            "`git commit -a` commits the changes to files git has already, so a new file \
             needs `git add` first."
                .to_string(),
        );
    } else {
        commit.notes.push(
            "If you added a file, such as a patch, `git add` it first: `git commit -a` \
             commits the changes to files git has already."
                .to_string(),
        );
    }
    steps.push(commit);
    let remote = prepared
        .and_then(|p| p.fork_remote.clone())
        .unwrap_or_else(|| "<your fork's remote>".to_string());
    steps.push(Step {
        what: "Push the branch to your fork".to_string(),
        commands: vec![format!("git push -u {remote} {work}")],
        notes: vec![],
    });
    steps.push(Step {
        what: format!(
            "Open the merge request into {branch} of {project} (the push prints the \
             link), with {} in its description",
            resolves_all(keys)
        ),
        commands: vec![],
        notes: vec![
            "A Red Hat maintainer reviews it, and the issue has to be approved for the \
             release before it merges, which can take a while: questions come on the \
             merge request or on the issue."
                .to_string(),
        ],
    });
    steps
}

/// `steps` as printed: numbered, each wrapped to 78 columns, its
/// commands indented under it.
pub fn render(steps: &[Step]) -> String {
    let mut out = String::new();
    for (i, step) in steps.iter().enumerate() {
        let text = sandogasa_cli::wrap_prefixed(&step.what, "     ", 78);
        out.push_str(&format!("{:>3}. {}\n", i + 1, text.trim_start()));
        for command in &step.commands {
            out.push_str(&format!("       {command}\n"));
        }
        for note in &step.notes {
            out.push_str(&sandogasa_cli::wrap_prefixed(note, "     ", 78));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    fn commands(steps: &[Step]) -> Vec<&str> {
        steps
            .iter()
            .flat_map(|s| s.commands.iter().map(String::as_str))
            .collect()
    }

    #[test]
    fn every_step_is_printed_when_nothing_was_prepared() {
        let steps = steps(
            Kind::Bugfix,
            "zlib",
            "c10s",
            &keys(&["RHEL-1234"]),
            None,
            true,
        );
        assert_eq!(steps.len(), 8);
        assert_eq!(
            commands(&steps),
            [
                "centpkg clone -a -b c10s zlib",
                "cd zlib",
                "centpkg fork",
                "git switch -c c10s-RHEL-1234",
                "centpkg mockbuild",
                "git add <the patch file>",
                "git commit -a -s -m '<what changed>' -m 'Resolves: RHEL-1234'",
                "git push -u <your fork's remote> c10s-RHEL-1234",
            ]
        );
        assert!(steps[0].notes.is_empty());
        assert!(steps[3].what.starts_with("Add the fix as a patch"));
        // The patch is a new file, which `git commit -a` leaves out.
        assert_eq!(
            steps[5].what,
            "Add the patch and commit, naming the issue in the message"
        );
        assert!(steps[5].notes[0].contains("a new file needs `git add` first"));
        assert!(
            steps[7]
                .what
                .contains("into c10s of redhat/centos-stream/rpms/zlib")
        );
        // Without centpkg, the first step says how to get it.
        let steps = super::steps(
            Kind::Security,
            "zlib",
            "c9s",
            &keys(&["RHEL-1"]),
            None,
            false,
        );
        assert!(steps[0].notes[0].starts_with("centpkg is not installed"));
    }

    #[test]
    fn a_prepared_checkout_starts_at_the_change_and_names_the_fork() {
        let prepared = Prepared {
            dir: "zlib".to_string(),
            work_branch: "c10s-RHEL-1234".to_string(),
            fork_remote: Some("me".to_string()),
        };
        let steps = steps(
            Kind::Enhancement,
            "zlib",
            "c10s",
            &keys(&["RHEL-1234"]),
            Some(&prepared),
            true,
        );
        assert_eq!(
            commands(&steps),
            [
                "cd zlib",
                "centpkg mockbuild",
                "git commit -a -s -m '<what changed>' -m 'Resolves: RHEL-1234'",
                "git push -u me c10s-RHEL-1234",
            ]
        );
        assert!(steps[1].what.starts_with("Make the change in zlib.spec"));
        // An enhancement may be the spec file alone, or have a patch too.
        assert_eq!(steps[3].what, "Commit, naming the issue in the message");
        assert!(steps[3].notes[0].starts_with("If you added a file, such as a patch"));
        // A fork that could not be made is still a step.
        let unforked = Prepared {
            fork_remote: None,
            ..prepared
        };
        let steps = super::steps(
            Kind::Bugfix,
            "zlib",
            "c10s",
            &keys(&["RHEL-1234"]),
            Some(&unforked),
            true,
        );
        assert_eq!(commands(&steps)[..2], ["cd zlib", "centpkg fork"]);
    }

    /// A fix for several CVEs goes under an issue for each: every one
    /// is named where the one would be, and the branch after the first.
    #[test]
    fn several_issues_are_each_named_in_the_commit_and_the_merge_request() {
        let both = keys(&["RHEL-7", "RHEL-9"]);
        let steps = steps(Kind::Security, "zlib", "c10s", &both, None, true);
        assert_eq!(
            commands(&steps)[3..],
            [
                "git switch -c c10s-RHEL-7",
                "centpkg mockbuild",
                "git add <the patch file>",
                "git commit -a -s -m '<what changed>' -m 'Resolves: RHEL-7' -m 'Resolves: RHEL-9'",
                "git push -u <your fork's remote> c10s-RHEL-7",
            ]
        );
        let each = "a line for each issue (`Resolves: RHEL-7`, `Resolves: RHEL-9`)";
        assert!(steps[3].what.ends_with(&format!("carries {each}")));
        assert_eq!(
            steps[5].what,
            "Add the patch and commit, naming each issue in the message"
        );
        assert!(
            steps[7]
                .what
                .ends_with(&format!("with {each} in its description"))
        );
        // One issue is named as it is.
        let one = super::steps(Kind::Security, "zlib", "c10s", &both[..1], None, true);
        assert!(one[3].what.ends_with("carries `Resolves: RHEL-7`"));
        assert_eq!(
            one[5].what,
            "Add the patch and commit, naming the issue in the message"
        );
    }

    /// Uploading sources is for Red Hat's maintainers: no step says to.
    #[test]
    fn no_step_uploads_sources() {
        for kind in Kind::ALL {
            let steps = steps(kind, "zlib", "c10s", &keys(&["RHEL-1"]), None, true);
            assert!(commands(&steps).iter().all(|c| !c.contains("new-sources")));
            let text = render(&steps);
            let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                words.contains("only Red Hat's maintainers can upload sources"),
                "{text}"
            );
        }
    }

    #[test]
    fn steps_are_numbered_and_wrapped() {
        let text = render(&steps(
            Kind::Bugfix,
            "zlib",
            "c10s",
            &keys(&["RHEL-1234"]),
            None,
            true,
        ));
        assert!(
            text.starts_with("  1. Clone zlib's CentOS Stream repository\n"),
            "{text}"
        );
        assert!(
            text.contains("\n       centpkg clone -a -b c10s zlib\n"),
            "{text}"
        );
        assert!(
            text.contains("\n  8. Open the merge request into c10s"),
            "{text}"
        );
        assert!(text.lines().all(|l| l.chars().count() <= 78), "{text}");
    }
}
