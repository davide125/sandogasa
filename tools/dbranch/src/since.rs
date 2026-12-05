// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The version a backport's `.changes` should list changes since.
//!
//! The backports team recommends that a backport's `.changes` carry
//! every changelog entry "since the last version on debian-backports
//! or since stable if it's the first version", by passing
//! `-v<version>` to dpkg-buildpackage (backports-website,
//! `Contribute.mdwn`, at 295ad2f). It is no longer required (the jessie
//! release's news item, "We drop -v switch hard requirement"), but it
//! helps whoever reviews the upload, "especially for uploads that end in
//! the policy queue" such as backports-NEW.
//!
//! The version is the archive's: the source's version in
//! `<base>-backports` when there is one, as the previous backport, or
//! else its version in `<base>`, stable's, point updates included. It
//! needn't be in `debian/changelog`, which a backport branch merges from
//! unstable and so lacks stable's `+debNNuM` entries: given a version it
//! doesn't have, dpkg warns and uses the newest entry earlier than it
//! (`Dpkg::Changelog::_sanitize_range`, dpkg-dev 1.23.12), which does
//! the version comparison dbranch would otherwise need.
//!
//! dpkg-genchanges decides whether to include the orig from the
//! previous changelog entry whatever `-v` says (same version), so `-v`
//! changes only the `Changes` field.

/// `rmadison -u debian -s <base>,<base>-backports -a source <source>` —
/// the versions of `source` in a release and its backports.
pub fn rmadison_argv(base: &str, source: &str) -> Vec<String> {
    let suites = format!("{base},{base}-backports");
    [
        "rmadison", "-u", "debian", "-s", &suites, "-a", "source", source,
    ]
    .map(String::from)
    .to_vec()
}

/// The version to pass as `-v` for a backport of `source` at
/// `uploading`, from the output of [`rmadison_argv`] (`name | version |
/// suite | source`): its newest version in the backports suite, or else
/// in the release; never `uploading` itself. `None` when the archive
/// has neither, as for a package the release doesn't have.
///
/// The suite column holds the archive's alias (`stable`,
/// `stable-backports`), not the codename asked for, so rows are told
/// apart by a `-backports` suffix. A suite can list several versions
/// (backports keeps earlier ones), and rmadison sorts its rows by
/// version, oldest first, so the newest is the last.
pub fn since_version(rmadison: &str, source: &str, uploading: &str) -> Option<String> {
    let mut release = None;
    let mut backports = None;
    for line in rmadison.lines() {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, version, suite, _] = fields[..] else {
            continue;
        };
        if name != source || version == uploading {
            continue;
        }
        let suite = suite.split('/').next().unwrap_or(suite);
        match suite.ends_with("-backports") {
            true => backports = Some(version.to_string()),
            false => release = Some(version.to_string()),
        }
    }
    backports.or(release)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rmadison_asks_about_the_release_and_its_backports() {
        assert_eq!(
            rmadison_argv("trixie", "fnlfmt"),
            [
                "rmadison",
                "-u",
                "debian",
                "-s",
                "trixie,trixie-backports",
                "-a",
                "source",
                "fnlfmt"
            ]
        );
    }

    /// What `rmadison -u debian -s trixie,trixie-backports -a source
    /// linux` printed on 2026-12-05: the aliases, not the codenames,
    /// and several versions a suite, oldest first.
    const LINUX: &str = "\
linux      | 6.12.107-1       | stable           | source
linux      | 6.12.117-1       | stable           | source
linux      | 7.2.6-1~bpo13+1  | stable-backports | source
linux      | 7.2.9-1~bpo13+1  | stable-backports | source
linux      | 7.2.11-1~bpo13+1 | stable-backports | source
";

    #[test]
    fn the_newest_previous_backport_wins_over_stable() {
        assert_eq!(
            since_version(LINUX, "linux", "7.2.12-1~bpo13+1").as_deref(),
            Some("7.2.11-1~bpo13+1")
        );
    }

    #[test]
    fn a_first_backport_lists_changes_since_stable_point_update_included() {
        // A point update's version is not in unstable's changelog, and
        // need not be: dpkg uses the newest entry earlier than it.
        let out = "systemd    | 257.13-1~deb13u1 | stable     | source\n";
        assert_eq!(
            since_version(out, "systemd", "258.2-1~bpo13+1").as_deref(),
            Some("257.13-1~deb13u1")
        );
    }

    #[test]
    fn the_version_being_uploaded_and_other_packages_do_not_count() {
        // A rerun after the backport was accepted finds it listed; the
        // one before it is the version to list changes since.
        assert_eq!(
            since_version(LINUX, "linux", "7.2.11-1~bpo13+1").as_deref(),
            Some("7.2.9-1~bpo13+1")
        );
        let out = "other | 0.3.1-1 | stable | source\n";
        assert_eq!(since_version(out, "fnlfmt", "0.3.2-1~bpo13+1"), None);
        assert_eq!(since_version("", "fnlfmt", "0.3.2-1~bpo13+1"), None);
    }
}
