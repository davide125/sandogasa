// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Packages that keep their changes to upstream's files directly in git.
//!
//! With `single-debian-patch`, `dpkg-source` folds everything that
//! differs from the orig tarball into one patch it generates at each
//! build, `debian/patches/debian-changes`. The usual advice for a
//! `3.0 (quilt)` package, a patch per change, doesn't fit there.

use crate::check::{Finding, Severity};

/// The patch `dpkg-source` generates. One it made without
/// `single-debian-patch` has the package's version in its name too, and
/// is a patch like any other afterwards.
pub const GENERATED: &str = "debian-changes";

/// The options in a `debian/source/options` or `local-options` file: one
/// long option per line, its dashes optional.
fn options(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .map(|line| line.strip_prefix("--").unwrap_or(line))
}

/// Whether such a file sets the option `name`.
pub fn sets_option(text: &str, name: &str) -> bool {
    options(text).any(|option| option == name)
}

/// Where a tree says that its package's changes are kept in git.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptInGit {
    /// `single-debian-patch` is set, and no later
    /// `abort-on-upstream-changes`: a direct change builds.
    Option,
    /// Only the generated patch is there, as in the source package from
    /// the archive, which lacks `local-options`: a direct change stops
    /// the build.
    Patch,
}

/// Whether the package keeps its changes in git, from the text of its
/// `debian/source/options` and `local-options`, and its patch `series`.
///
/// `dpkg-source` reads `local-options` last, and the last option that
/// says whether to record a direct change counts. It ignores
/// `abort-on-upstream-changes` in `options`.
pub fn detect(shipped: &str, local: &str, series: &str) -> Option<KeptInGit> {
    const ABORT: &str = "abort-on-upstream-changes";
    const SINGLE: &str = "single-debian-patch";
    let last = options(shipped)
        .filter(|option| *option != ABORT)
        .chain(options(local))
        .rfind(|option| [ABORT, "auto-commit", SINGLE].contains(option));
    let single = sets_option(shipped, SINGLE) || sets_option(local, SINGLE);
    if single && last != Some(ABORT) {
        return Some(KeptInGit::Option);
    }
    series.lines().any(is_generated).then_some(KeptInGit::Patch)
}

/// Whether a line of `series` names a patch `dpkg-source` generated.
fn is_generated(line: &str) -> bool {
    line.split_whitespace().next() == Some(GENERATED)
}

/// `series` without the generated patch, which the next build writes
/// anew, so that it needn't apply to the tree as it is now.
pub fn without_generated(series: &str) -> String {
    series
        .lines()
        .filter(|line| !is_generated(line))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Whether `diff`, from `debdiff`, changes the generated patch: a diff
/// of a diff, which is hard to read and applies to no file in git.
pub fn changed_in(diff: &str) -> bool {
    let file = format!("/debian/patches/{GENERATED}");
    diff.lines()
        .any(|line| line.starts_with("diff ") && line.ends_with(&file))
}

/// `diff`, made without the generated patch, without a change to
/// `debian/patches/series` that only adds or removes that patch: applied
/// to the repository, it would name a file that isn't there. As bytes,
/// since a diff need not be UTF-8.
pub fn without_generated_entry(diff: &[u8]) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut file: Vec<&[u8]> = Vec::new();
    let mut finish = |file: &mut Vec<&[u8]>| {
        if !only_generated_entry(file) {
            kept.extend(file.concat());
        }
        file.clear();
    };
    for line in diff.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"diff ") {
            finish(&mut file);
        }
        file.push(line);
    }
    finish(&mut file);
    kept
}

/// Whether one file's part of a diff is of `debian/patches/series`, and
/// changes no other entry than the generated patch's.
fn only_generated_entry(file: &[&[u8]]) -> bool {
    let of_series = file.first().is_some_and(|line| {
        line.starts_with(b"diff ") && line.trim_ascii_end().ends_with(b"/debian/patches/series")
    });
    of_series
        && file
            .iter()
            .skip_while(|line| !line.starts_with(b"@@"))
            .filter_map(|line| line.strip_prefix(b"+").or(line.strip_prefix(b"-")))
            .all(|entry| is_generated(&String::from_utf8_lossy(entry)))
}

/// Files outside `debian/` in `changed`, as `git status` lists them, for
/// a package whose build takes such changes along: unlike elsewhere, one
/// that was forgotten doesn't stop the build.
pub fn uncommitted_findings(changed: &[String]) -> Vec<Finding> {
    let outside: Vec<String> = changed
        .iter()
        .filter(|path| !path.starts_with("debian/") && !path.starts_with(".pc"))
        .cloned()
        .collect();
    if outside.is_empty() {
        return Vec::new();
    }
    vec![
        Finding::new(
            "uncommitted-change-would-ship",
            Severity::Warning,
            "these are not committed, but a build records them in the generated \
             patch, so the source package has them and git doesn't. Commit what \
             belongs there and remove the rest:"
                .into(),
        )
        .with_items(outside)
        .with_command("git status --short -- . ':!debian'".into()),
    ]
}

/// What to say about a package that keeps its changes in git: how to
/// make a fix, for an `nmu`, whose author may not know the package; and
/// that the generated patch is `left_over` from a build, in the tree but
/// not committed.
pub fn findings(kept: KeptInGit, nmu: bool, left_over: bool) -> Vec<Finding> {
    let mut found = Vec::new();
    if nmu {
        let (message, command) = match kept {
            KeptInGit::Option => (
                "this package keeps its changes to upstream's files in git, and each \
                 build records them all in one generated patch (single-debian-patch). \
                 For an NMU, change the file directly instead of adding a patch, in one \
                 commit per fix that names the bug: the generated patch has one header \
                 for all changes, so only the git history describes each. With a patch \
                 beside them, a build also takes the direct changes out of the work tree \
                 again. This lists the changes made so far, with upstream's where its history is in git:",
                "git log --oneline -- . ':!debian'",
            ),
            KeptInGit::Patch => (
                "this package keeps its changes to upstream's files in git: \
                 debian/patches/debian-changes is generated from them. This tree isn't \
                 set up for that with single-debian-patch, as a source package from the \
                 archive often isn't, so here a file changed directly stops the build. \
                 Prepare an NMU in the maintainer's repository if there is one; here, \
                 `dpkg-source --commit` records the fix as a patch of its own.",
                "grep ^Vcs- debian/control",
            ),
        };
        found.push(
            Finding::new("changes-kept-in-git", Severity::Note, message.into())
                .with_command(command.into()),
        );
    }
    if kept == KeptInGit::Option && left_over {
        found.push(
            Finding::new(
                "generated-patch-left-over",
                Severity::Warning,
                "debian/patches/debian-changes was generated by a build and isn't \
                 committed in this repository. Don't commit it: each build makes it \
                 anew from the changes in git. Remove it together with quilt's .pc \
                 directory, or the next build takes those changes out of the work tree:"
                    .into(),
            )
            .with_command(
                "rm -rf debian/patches/debian-changes .pc && \
                 sed -i '/^debian-changes$/d' debian/patches/series"
                    .into(),
            ),
        );
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_option_is_read_with_or_without_dashes() {
        assert!(sets_option(
            "# why\n single-debian-patch\n",
            "single-debian-patch"
        ));
        assert!(sets_option("--single-debian-patch", "single-debian-patch"));
        assert!(!sets_option(
            "# single-debian-patch\n",
            "single-debian-patch"
        ));
    }

    #[test]
    fn a_package_is_recognized_by_its_option_or_its_patch() {
        let option = "single-debian-patch\n";
        assert_eq!(detect("", option, ""), Some(KeptInGit::Option));
        assert_eq!(
            detect(option, "", "debian-changes\n"),
            Some(KeptInGit::Option)
        );
        let series = "fix.patch\ndebian-changes -p1\n";
        assert_eq!(detect("", "", series), Some(KeptInGit::Patch));
        // A direct change stops the build then.
        let stops = "abort-on-upstream-changes\n";
        assert_eq!(detect(option, stops, series), Some(KeptInGit::Patch));
        assert_eq!(detect(option, stops, ""), None);
        // Unless it comes first, or is in the file it is ignored in.
        let later = format!("{stops}{option}");
        assert_eq!(detect("", &later, ""), Some(KeptInGit::Option));
        assert_eq!(
            detect(&format!("{option}{stops}"), "", ""),
            Some(KeptInGit::Option)
        );
        // What dpkg-source makes without the option, with auto-commit.
        assert_eq!(detect("", "", "debian-changes-1.2-3\n"), None);
        assert_eq!(
            detect("compression = xz", "", "debian-changesets.patch\n"),
            None
        );
        assert_eq!(detect("", "", "# debian-changes\n"), None);
    }

    #[test]
    fn only_the_generated_patch_is_left_out() {
        assert_eq!(
            without_generated("a.patch\ndebian-changes-1.2-3\ndebian-changes\n"),
            "a.patch\ndebian-changes-1.2-3\n"
        );
    }

    #[test]
    fn a_debdiff_of_the_generated_patch_is_recognized() {
        let diff = |file: &str| format!("diff -Nru a-1/{file} a-1/{file}\n--- a-1/{file}\n+x\n");
        assert!(changed_in(&diff("debian/patches/debian-changes")));
        assert!(!changed_in(&diff("debian/patches/debian-changes-1-1")));
        // Named in another file's changes.
        let mention = diff("debian/copyright") + "+ see /debian/patches/debian-changes\n";
        assert!(!changed_in(&mention));
    }

    #[test]
    fn a_series_entry_for_the_generated_patch_is_left_out_of_a_diff() {
        let series = "diff -Nru a-1/debian/patches/series a-1/debian/patches/series\n\
                      --- a-1/debian/patches/series\n+++ a-1/debian/patches/series\n";
        let before = b"diff -Nru a-1/x a-1/x\n@@ -1 +1 @@\n-\xe9\n+debian-changes\n".to_vec();
        let after = b"diff -Nru a-1/y a-1/y\n@@ -1 +1 @@\n-1\n+2\n".to_vec();
        let around = |hunk: &str| {
            let part = format!("{series}{hunk}").into_bytes();
            [before.clone(), part, after.clone()].concat()
        };
        let clean = [before.clone(), after.clone()].concat();
        for hunk in [
            "@@ -0,0 +1 @@\n+debian-changes\n",
            "@@ -1 +0,0 @@\n-debian-changes\n",
            "@@ -1 +1,2 @@\n fix.patch\n+debian-changes\n",
        ] {
            assert_eq!(without_generated_entry(&around(hunk)), clean, "{hunk}");
        }
        // Another patch's entry is a change to keep.
        let other = around("@@ -0,0 +1,2 @@\n+fix.patch\n+debian-changes\n");
        assert_eq!(without_generated_entry(&other), other);
        assert_eq!(without_generated_entry(b""), b"");
    }

    #[test]
    fn an_nmu_is_told_how_to_make_its_fix() {
        let git = findings(KeptInGit::Option, true, false);
        assert_eq!(git.len(), 1);
        assert_eq!(git[0].severity, Severity::Note);
        assert!(git[0].message.contains("change the file directly"));
        let unpacked = findings(KeptInGit::Patch, true, true);
        assert_eq!(unpacked.len(), 1);
        assert!(unpacked[0].message.contains("dpkg-source --commit"));
        assert!(findings(KeptInGit::Option, false, false).is_empty());
    }

    #[test]
    fn uncommitted_files_that_would_ship_are_listed() {
        let paths = ["f.c", "debian/rules", ".pc/", "build.log"].map(String::from);
        let found = uncommitted_findings(&paths);
        assert_eq!(found[0].items, ["f.c", "build.log"]);
        assert!(uncommitted_findings(&paths[1..3]).is_empty());
    }

    #[test]
    fn a_generated_patch_a_build_left_is_a_warning() {
        let found = findings(KeptInGit::Option, false, true);
        assert_eq!(found[0].check, "generated-patch-left-over");
        assert_eq!(found[0].severity, Severity::Warning);
    }
}
