// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The commits that changed upstream's files since an earlier version.
//!
//! A change made directly in git is described only there: the source
//! package has one patch for all of them, or a new orig. Before an NMU or
//! a sponsored upload, someone should read them, so `dbranch check` says
//! which there are, who made them and how large they are. It gives no
//! verdict: a first commit is no sign of anything by itself.

use std::path::Path;

use crate::changelog::Header;
use crate::check::{Finding, Severity, upstream_version};
use crate::gbpconf::{GbpConfig, version_to_tag};
use crate::git;

/// Everything outside `debian/`, as arguments that end a `git` command.
const OUTSIDE: [&str; 3] = ["--", ".", ":!debian"];

/// The commits to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    /// The tag of the earlier version.
    pub since: String,
    /// Upstream's tag for the version packaged now, whose history isn't
    /// the packagers' work. `None` when `HEAD`'s history doesn't have it.
    pub upstream: Option<String>,
    /// Whether the two versions are of different upstream releases.
    pub new_upstream: bool,
}

/// A commit that changed files outside `debian/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub name: String,
    pub email: String,
    pub subject: String,
    /// Whether it merges more than two commits. git doesn't show what
    /// such a merge changed itself, so its size is unknown.
    pub octopus: bool,
    pub files: usize,
    pub added: u64,
    pub removed: u64,
    /// How many of the files are binary, with no lines to count.
    pub binary: usize,
}

/// The commits since the newest version in `headers` that has a tag in
/// `HEAD`'s history, other than on `HEAD` itself. `None` when there is
/// no such tag, or for a native package, which has no upstream files.
pub fn range(repo: &Path, headers: &[Header], cfg: &GbpConfig) -> Option<Range> {
    let now = &headers.first()?.version;
    if !now.contains('-') {
        return None;
    }
    let commit = |rev: &str| git::rev_parse(repo, &format!("{rev}^{{commit}}"));
    let head = commit("HEAD")?;
    let (version, since) = headers.iter().find_map(|header| {
        let tag = version_to_tag(cfg.debian_tag_format(), &header.version);
        let tagged = commit(&format!("refs/tags/{tag}"))?;
        (tagged != head && git::is_ancestor(repo, &tagged, &head)).then_some((&header.version, tag))
    })?;
    let upstream = version_to_tag(cfg.upstream_tag_format(), upstream_version(now));
    Some(Range {
        since,
        upstream: commit(&format!("refs/tags/{upstream}"))
            .filter(|tagged| git::is_ancestor(repo, tagged, &head))
            .map(|_| upstream),
        new_upstream: upstream_version(version) != upstream_version(now),
    })
}

/// `git log` over `range`, with `options`, for changes outside `debian/`.
/// A merge counts for what it changed beyond merging, which
/// `--remerge-diff` shows.
fn log_argv(range: &Range, options: &[&str]) -> Vec<String> {
    let mut argv = vec!["git".to_string(), "log".to_string()];
    argv.extend(options.iter().map(|option| option.to_string()));
    argv.push("--remerge-diff".into());
    argv.push(format!("refs/tags/{}..HEAD", range.since));
    if let Some(upstream) = &range.upstream {
        argv.push("--not".into());
        argv.push(format!("refs/tags/{upstream}"));
    }
    argv.extend(OUTSIDE.map(String::from));
    argv
}

/// The command [`commits`] reads. `log.showSignature` would put gpg's
/// output between the lines.
pub fn commits_argv(range: &Range) -> Vec<String> {
    log_argv(
        range,
        &[
            "--no-show-signature",
            "--numstat",
            "--format=commit%x09%p%x09%h%x09%aN%x09%aE%x09%s",
        ],
    )
}

/// `git log` of the authors up to the tag `since`, for [`earlier`].
pub fn authors_argv(since: &str) -> Vec<String> {
    let since = format!("refs/tags/{since}");
    ["git", "log", "--no-show-signature", "--format=%aN%x09%aE"]
        .into_iter()
        .chain([since.as_str()])
        .map(String::from)
        .collect()
}

/// The commits in [`commits_argv`]'s output. A merge that changed nothing
/// itself is left out.
pub fn commits(log: &str) -> Vec<Commit> {
    let mut found: Vec<Commit> = Vec::new();
    for line in log.lines() {
        let fields: Vec<&str> = line.splitn(6, '\t').collect();
        match fields[..] {
            ["commit", parents, hash, name, email, subject] => found.push(Commit {
                hash: hash.into(),
                name: name.into(),
                email: email.into(),
                subject: subject.into(),
                octopus: parents.split(' ').count() > 2,
                files: 0,
                added: 0,
                removed: 0,
                binary: 0,
            }),
            [added, removed, _] => {
                let Some(commit) = found.last_mut() else {
                    continue;
                };
                commit.files += 1;
                match (added.parse::<u64>(), removed.parse::<u64>()) {
                    (Ok(added), Ok(removed)) => {
                        commit.added += added;
                        commit.removed += removed;
                    }
                    _ => commit.binary += 1,
                }
            }
            _ => {}
        }
    }
    found.retain(|commit| commit.files > 0 || commit.octopus);
    found
}

/// How many of `authors`, [`authors_argv`]'s output, are `commit`'s
/// author, by name or by address: either may have changed.
pub fn earlier(authors: &str, commit: &Commit) -> usize {
    authors
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(name, email)| *name == commit.name || *email == commit.email)
        .count()
}

/// One line on a commit. Its author chose the name and subject, so what
/// would drive a terminal is left out.
fn item(commit: &Commit, earlier: Option<usize>) -> String {
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let binary = match commit.binary {
        0 => String::new(),
        n => format!(" ({n} binary)"),
    };
    let size = match commit.octopus {
        true => "merge of several branches, its own changes unknown".to_string(),
        false => format!(
            "{}{binary}, +{} -{}",
            plural(commit.files, "file"),
            commit.added,
            commit.removed
        ),
    };
    let earlier = match earlier {
        Some(n) => plural(n, "earlier commit"),
        None => "earlier commits unknown".into(),
    };
    crate::bts::printable(&format!(
        "{} {}: {} [{size}; {earlier}]",
        commit.hash, commit.name, commit.subject,
    ))
}

/// What to say of `commits`, with `authors` from [`authors_argv`], or
/// `None` when git could not tell.
pub fn findings(range: &Range, commits: &[Commit], authors: Option<&str>) -> Vec<Finding> {
    let since = &range.since;
    let command: Vec<String> = log_argv(range, &["--patch"])
        .iter()
        .map(|arg| sandogasa_cli::explain::shell_quote(arg))
        .collect();
    let command = command.join(" ");
    let finding = |message: String| {
        Finding::new("upstream-files-changed-in-git", Severity::Note, message)
            .with_command(command.clone())
    };
    if commits.is_empty() {
        return Vec::new();
    }
    // Upstream's own commits would be among them.
    if range.new_upstream && range.upstream.is_none() {
        return vec![finding(format!(
            "files outside debian/ changed since {since}, but the tag of the new \
             upstream version isn't in this branch's history, so which changes are upstream's can't be \
             told. This shows them all:"
        ))];
    }
    let items = commits
        .iter()
        .map(|c| item(c, authors.map(|authors| earlier(authors, c))));
    vec![
        finding(format!(
            "these commits changed files outside debian/ since {since}. Read them before \
             uploading, as a source package doesn't describe them one by one. Each has \
             its size, and how many commits up to {since} are by the same author:"
        ))
        .with_items(items.collect()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(upstream: Option<&str>, new_upstream: bool) -> Range {
        Range {
            since: "debian/1.0-1".into(),
            upstream: upstream.map(String::from),
            new_upstream,
        }
    }

    const LOG: &str = "commit\tp1\taaa\tJane Example\tjane@example.org\tFix\tthe parser\n\n\
                       10\t2\tsrc/a.c\n-\t-\tlogo.png\n\
                       commit\tp1 p2\tbbb\tJohn Sample\tjohn@example.org\tMerge branch 'x'\n\
                       commit\tp1\tccc\tJohn Sample\tjohn@example.org\tAdd \x1b[31mred\n\n\
                       1\t0\tb.c\n";

    #[test]
    fn commits_are_read_with_their_size_and_empty_merges_left_out() {
        let found = commits(LOG);
        let hashes: Vec<&str> = found.iter().map(|c| c.hash.as_str()).collect();
        assert_eq!(hashes, ["aaa", "ccc"]);
        assert_eq!(found[0].subject, "Fix\tthe parser");
        let first = &found[0];
        assert_eq!(
            (first.files, first.added, first.removed, first.binary),
            (2, 10, 2, 1)
        );
        // Nothing to add a stray line to.
        assert_eq!(commits("1\t0\tb.c\n"), []);
    }

    #[test]
    fn an_author_is_known_by_name_or_address() {
        let authors = "Jane Example\told@example.org\nJ. E.\tjane@example.org\nX\tx@x\n";
        let found = commits(LOG);
        assert_eq!(earlier(authors, &found[0]), 2);
        assert_eq!(earlier(authors, &found[1]), 0);
    }

    #[test]
    fn each_commit_is_an_item_a_terminal_can_show() {
        let found = commits(LOG);
        let range = range(Some("upstream/1.0"), false);
        let findings = findings(&range, &found, Some("Jane Example\tjane@example.org\n"));
        assert_eq!(
            findings[0].items,
            [
                "aaa Jane Example: Fixthe parser [2 files (1 binary), +10 -2; 1 earlier commit]",
                "ccc John Sample: Add red [1 file, +1 -0; 0 earlier commits]",
            ]
        );
        assert_eq!(
            findings[0].command.as_deref(),
            Some(
                "git log --patch --remerge-diff refs/tags/debian/1.0-1..HEAD \
                 --not refs/tags/upstream/1.0 -- . ':!debian'"
            )
        );
        assert!(super::findings(&range, &[], None).is_empty());
    }

    #[test]
    fn upstreams_commits_are_not_passed_off_as_the_packagers() {
        let found = commits(LOG);
        let unknown = findings(&range(None, true), &found, None);
        assert!(unknown[0].message.contains("can't be told"));
        assert!(unknown[0].items.is_empty());
        // The same upstream version as before needs no tag.
        let same = findings(&range(None, false), &found, None);
        assert_eq!(same[0].items.len(), 2);
        // Without the authors, nobody is made out to be new.
        assert!(same[0].items[1].ends_with("; earlier commits unknown]"));
    }
}
