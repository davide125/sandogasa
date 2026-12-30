// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tell whether an upload to the Debian archive will go through NEW.
//!
//! The archive holds an upload for ftp-master review when it brings a
//! source package the archive has never had, or a binary package name
//! it doesn't know yet: a package's first upload, or a SONAME bump that
//! renames `libfoo1` to `libfoo2`. Such an upload can't be source-only
//! (Developer's Reference, "Source and binary uploads"; the wiki's
//! SourceOnlyUpload page), because ftp-master reviews the binaries too.
//!
//! The check asks `rmadison` about the source package and every binary
//! package `debian/control` declares, in one query, and calls new
//! whatever no row answers for. Which suites it looks in follows where
//! the upload goes: [`UNSTABLE_SUITES`], [`backports_suites`] or
//! [`proposed_suites`].
//!
//! The rule holds in every suite, as dak (ftp-team/dak at d46c9a48)
//! applies it: `ArchiveUpload::_final_suites` (`daklib/archive.py`)
//! calls an upload NEW when a name has no override in its target
//! suite's override suite, whichever suite that is, and
//! `NoSourceOnlyCheck` (`daklib/checks.py`) rejects a source-only upload
//! that is NEW, since Debian's `dak.conf` leaves
//! `Dinstall::AllowSourceOnlyNew` unset and only exempts `linux`. Only
//! for unstable does dak then throw the uploaded binaries away
//! (`Dinstall::ThrowAwayNewBinarySuites`).

/// How many binary packages are named within a line; more are listed.
const NAMED_IN_LINE: usize = 3;

/// What an upload brings that the archive doesn't have yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewNames {
    /// The source package itself is new (its first upload).
    pub source: Option<String>,
    /// Binary package names the archive doesn't have.
    pub binaries: Vec<String>,
}

impl NewNames {
    /// Whether anything is new, so the upload goes through NEW.
    pub fn any(&self) -> bool {
        self.source.is_some() || !self.binaries.is_empty()
    }

    /// One line saying what is new to `place` (`the archive`, or the
    /// suite a backport or stable update goes to), for the reason a
    /// binary-including upload was chosen. It counts more than
    /// [`NAMED_IN_LINE`] binary packages, which [`Self::listed`] names.
    pub fn describe(&self, place: &str) -> String {
        let mut parts = Vec::new();
        if let Some(src) = &self.source {
            parts.push(format!("source package {src}"));
        }
        match self.binaries.len() {
            0 => {}
            1 => parts.push(format!("binary package {}", self.binaries[0])),
            n if n > NAMED_IN_LINE => parts.push(format!("{n} binary packages")),
            _ => parts.push(format!("binary packages {}", self.binaries.join(", "))),
        }
        format!("new to {place}: {}", parts.join("; "))
    }

    /// The binary packages [`Self::describe`] only counts, sorted, one
    /// per line; empty when it names them.
    pub fn listed(&self) -> String {
        if self.binaries.len() <= NAMED_IN_LINE {
            return String::new();
        }
        let mut names = self.binaries.clone();
        names.sort_by_key(|n| n.to_lowercase());
        names.iter().map(|n| format!("  {n}\n")).collect()
    }
}

/// The binary package names `debian/control` declares, in file order.
/// A name built from a substitution variable is skipped, since what it
/// expands to isn't known before the build.
pub fn binary_packages(control: &str) -> Vec<String> {
    control
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(field, _)| field.eq_ignore_ascii_case("Package"))
        .map(|(_, value)| value.trim())
        .filter(|name| !name.is_empty() && !name.contains('$'))
        .map(str::to_string)
        .collect()
}

/// The suites `update`'s uploads are checked against: unstable and
/// experimental together, since dak checks an upload to experimental
/// against unstable's overrides, which a package accepted into
/// experimental also adds to.
pub const UNSTABLE_SUITES: &str = "unstable,experimental";

/// The suites a backport to `<base>-backports` is checked against:
/// that suite alone, which has no override suite of its own in dak
/// (`docs/release.txt`, `configure-backports-suite`), so a package new
/// to it goes through NEW even when the release itself has it.
pub fn backports_suites(base: &str) -> String {
    format!("{base}-backports")
}

/// The suites a stable update to `<codename>` (which goes to
/// proposed-updates) is checked against: the release, whose overrides
/// proposed-updates uses (`overridesuite = 'stable'` in dak's
/// `docs/release.txt`), and proposed-updates itself, which holds what
/// was accepted since the last point release.
pub fn proposed_suites(codename: &str) -> String {
    format!("{codename},{codename}-proposed-updates")
}

/// `rmadison -u debian -s <suites> <names…>` — list what the archive
/// has under each name, source and binary alike, in `suites`
/// ([`UNSTABLE_SUITES`], [`backports_suites`] or [`proposed_suites`]).
pub fn rmadison_argv(suites: &str, names: &[String]) -> Vec<String> {
    let mut v: Vec<String> = ["rmadison", "-u", "debian", "-s", suites]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.extend(names.iter().cloned());
    v
}

/// Compare what `rmadison` listed with the source and binary names an
/// upload brings. Each row reads `name | version | suite | archs`; a
/// name is known as a source when a row lists `source` among its
/// architectures, and as a binary when a row lists anything else.
///
/// No output at all is the answer for names the archive has never had.
/// Any other line that isn't a row (an error page from a proxy) makes
/// the answer unknown, `None`, rather than read as "everything is new".
pub fn new_names(source: &str, binaries: &[String], rmadison: &str) -> Option<NewNames> {
    let mut known_source = false;
    let mut known_binaries = std::collections::BTreeSet::new();
    for line in rmadison.lines().filter(|l| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, _version, _suite, archs] = fields[..] else {
            return None;
        };
        let mut archs = archs.split(',').map(str::trim);
        if name == source && archs.clone().any(|a| a == "source") {
            known_source = true;
        }
        if archs.any(|a| a != "source") {
            known_binaries.insert(name.to_string());
        }
    }
    Some(NewNames {
        source: (!known_source).then(|| source.to_string()),
        binaries: binaries
            .iter()
            .filter(|b| !known_binaries.contains(b.as_str()))
            .cloned()
            .collect(),
    })
}

/// The `default_host_main` a dput configuration (`~/.dput.cf`, read by
/// dput and dput-ng alike) sets, which is where a plain `dput <changes>`
/// goes; `None` when it sets none, leaving dput's own default,
/// ftp-master.
pub fn dput_default_host(config: &str) -> Option<String> {
    config
        .lines()
        .filter_map(|line| line.split_once(['=', ':']))
        .find(|(key, _)| key.trim() == "default_host_main")
        .map(|(_, value)| value.trim().to_string())
        .filter(|host| !host.is_empty())
}

/// The note suggesting experimental, when an upload to unstable brings
/// only new binary packages: the Developer's Reference prefers those
/// uploads to go through experimental. `None` otherwise.
pub fn experimental_note(new: &NewNames, distribution: &str) -> Option<String> {
    (new.source.is_none() && !new.binaries.is_empty() && distribution == "unstable").then(|| {
        "note: the Developer's Reference prefers the first upload of new \
         binary packages to go to experimental; set the changelog's \
         distribution to experimental to follow it"
            .to_string()
    })
}

/// The Debian architecture this binary was built for, which names the
/// `.changes` a native pbuilder build leaves, without running
/// `dpkg --print-architecture`; `<arch>` for one the table doesn't know.
pub fn host_deb_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "i386",
        "powerpc64" => "ppc64el",
        "riscv64" => "riscv64",
        "s390x" => "s390x",
        "loongarch64" => "loong64",
        _ => "<arch>",
    }
}

/// The binary-including `.changes` pbuilder leaves for a build: the
/// file named `<package>_<version>_<arch>.changes` in `dir`, but not
/// `_source.changes`. The host's architecture comes first, as a result
/// directory shared between machines holds the others' builds too;
/// without a build for it, the first by name.
pub fn binary_changes(
    dir: &std::path::Path,
    package: &str,
    version_no_epoch: &str,
) -> Option<std::path::PathBuf> {
    let prefix = format!("{package}_{version_no_epoch}_");
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let arch = name.strip_prefix(&prefix)?.strip_suffix(".changes")?;
            (arch != "source" && !arch.contains('_')).then(|| (arch != host_deb_arch(), e.path()))
        })
        .min()
        .map(|(_, path)| path)
}

/// The `.deb` files a `.changes` lists, by name, without the `-dbgsym`
/// packages, which hold only debug symbols.
pub fn debs_in_changes(changes: &str) -> Vec<String> {
    changes
        .lines()
        .skip_while(|l| !l.to_ascii_lowercase().starts_with("files:"))
        .skip(1)
        .take_while(|l| l.starts_with([' ', '\t']))
        .filter_map(|l| l.split_whitespace().last())
        .filter(|name| name.ends_with(".deb") && !name.contains("-dbgsym_"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROL: &str = "\
Source: foofmt
Section: devel
Build-Depends: debhelper-compat (= 13)

Package: foofmt
Architecture: all
Description: an example formatter

Package: libfoo2
Architecture: any
Description: library

Package: ${foo:Name}
Architecture: any
";

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn binary_packages_skips_substitutions() {
        assert_eq!(binary_packages(CONTROL), names(&["foofmt", "libfoo2"]));
        // Field names are case-insensitive in deb822.
        assert_eq!(binary_packages("package: libfoo2\n"), names(&["libfoo2"]));
    }

    #[test]
    fn rmadison_queries_both_suites_in_one_call() {
        assert_eq!(
            rmadison_argv(UNSTABLE_SUITES, &names(&["foofmt", "libfoo2"])),
            names(&[
                "rmadison",
                "-u",
                "debian",
                "-s",
                "unstable,experimental",
                "foofmt",
                "libfoo2"
            ])
        );
    }

    #[test]
    fn each_kind_of_upload_is_checked_against_its_own_suites() {
        assert_eq!(UNSTABLE_SUITES, "unstable,experimental");
        assert_eq!(backports_suites("trixie"), "trixie-backports");
        assert_eq!(proposed_suites("trixie"), "trixie,trixie-proposed-updates");
    }

    #[test]
    fn nothing_listed_means_a_new_source_and_binaries() {
        let new = new_names("foofmt", &names(&["foofmt"]), "\n").unwrap();
        assert_eq!(new.source.as_deref(), Some("foofmt"));
        assert_eq!(new.binaries, names(&["foofmt"]));
        assert!(new.any());
        assert_eq!(
            new.describe("the archive"),
            "new to the archive: source package foofmt; binary package foofmt"
        );
    }

    #[test]
    fn a_renamed_library_package_is_new_on_its_own() {
        let out = "\
foo        | 1.0-1  | unstable   | source
libfoo1    | 1.0-1  | unstable   | amd64, arm64
foo-tools  | 1.0-1  | experimental | amd64
";
        let new = new_names("foo", &names(&["libfoo2", "foo-tools"]), out).unwrap();
        assert_eq!(new.source, None);
        assert_eq!(new.binaries, names(&["libfoo2"]));
        assert_eq!(
            new.describe("the archive"),
            "new to the archive: binary package libfoo2"
        );
    }

    #[test]
    fn a_source_row_does_not_make_a_same_named_binary_known() {
        // The source is in the archive, but no binary of that name is
        // (the package used to build only differently named binaries).
        let out = "foo | 1.0-1 | unstable | source\n";
        let new = new_names("foo", &names(&["foo", "bar"]), out).unwrap();
        assert_eq!(new.source, None);
        assert_eq!(new.binaries, names(&["foo", "bar"]));
        assert_eq!(
            new.describe("the archive"),
            "new to the archive: binary packages foo, bar"
        );
    }

    #[test]
    fn many_new_binaries_are_counted_and_listed_one_per_line() {
        let mut new = NewNames {
            source: None,
            binaries: names(&["libz", "Liba", "libm"]),
        };
        assert_eq!(
            new.describe("the archive"),
            "new to the archive: binary packages libz, Liba, libm"
        );
        assert_eq!(new.listed(), "");
        new.binaries.push("libb".to_string());
        assert_eq!(
            new.describe("the archive"),
            "new to the archive: 4 binary packages"
        );
        assert_eq!(new.listed(), "  Liba\n  libb\n  libm\n  libz\n");
    }

    #[test]
    fn known_everything_is_not_new() {
        let out = "\
lua5.4      | 5.4.9-2  | unstable | source, amd64, arm64
liblua5.4-0 | 5.4.9-2  | unstable | amd64, arm64
";
        let new = new_names("lua5.4", &names(&["lua5.4", "liblua5.4-0"]), out).unwrap();
        assert!(!new.any());
    }

    #[test]
    fn output_that_is_not_rows_is_unknown_not_new() {
        let out = "<html><body>502 Bad Gateway</body></html>\n";
        assert_eq!(new_names("lua5.4", &names(&["lua5.4"]), out), None);
    }

    #[test]
    fn dput_default_host_reads_default_host_main() {
        let cf = "[DEFAULT]\ndefault_host_main = mentors\n\n[mentors]\nfqdn = mentors.debian.net\n";
        assert_eq!(dput_default_host(cf).as_deref(), Some("mentors"));
        assert_eq!(
            dput_default_host("default_host_main: ftp-master\n").as_deref(),
            Some("ftp-master")
        );
        assert_eq!(dput_default_host("[DEFAULT]\ndefault_host_main =\n"), None);
        assert_eq!(dput_default_host(""), None);
    }

    #[test]
    fn experimental_suggested_only_for_new_binaries_to_unstable() {
        let bins = NewNames {
            source: None,
            binaries: names(&["libfoo2"]),
        };
        assert!(experimental_note(&bins, "unstable").is_some());
        assert!(experimental_note(&bins, "experimental").is_none());
        let src = NewNames {
            source: Some("foo".into()),
            binaries: names(&["foo"]),
        };
        assert!(experimental_note(&src, "unstable").is_none());
        assert!(experimental_note(&NewNames::default(), "unstable").is_none());
    }

    #[test]
    fn binary_changes_finds_the_build_of_the_package_and_version() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "foo_1.0-1_source.changes",
            "foo_1.0-1_amd64.changes",
            "foo_1.0-1_amd64.buildinfo",
            "foo_1.0-2_amd64.changes",
            "foo-bar_1.0-1_amd64.changes",
        ] {
            std::fs::write(dir.path().join(f), "").unwrap();
        }
        assert_eq!(
            binary_changes(dir.path(), "foo", "1.0-1"),
            Some(dir.path().join("foo_1.0-1_amd64.changes"))
        );
        assert_eq!(binary_changes(dir.path(), "foo", "9-1"), None);
        assert_eq!(
            binary_changes(&dir.path().join("missing"), "foo", "1.0-1"),
            None
        );
    }

    #[test]
    fn binary_changes_prefers_the_host_architecture() {
        let dir = tempfile::tempdir().unwrap();
        let add = |arch: &str| {
            let path = dir.path().join(format!("foo_1.0-1_{arch}.changes"));
            std::fs::write(&path, "").unwrap();
            path
        };
        // `0arch` sorts before any real architecture.
        add("1arch");
        let first = add("0arch");
        assert_eq!(binary_changes(dir.path(), "foo", "1.0-1"), Some(first));
        let host = add(host_deb_arch());
        assert_eq!(binary_changes(dir.path(), "foo", "1.0-1"), Some(host));
    }

    #[test]
    fn debs_in_changes_lists_each_package_once_without_debug_symbols() {
        let changes = "\
Checksums-Sha256:
 abc 100 foo_1.0-1_amd64.deb
Files:
 abc 10 devel optional foo_1.0-1.dsc
 abc 100 devel optional foo_1.0-1_amd64.deb
 abc 100 debug optional foo-dbgsym_1.0-1_amd64.deb
 abc 100 doc optional foo-doc_1.0-1_all.deb
 abc 100 debian-installer optional foo-udeb_1.0-1_amd64.udeb
Description: not_a_1_file.deb
";
        assert_eq!(
            debs_in_changes(changes),
            names(&["foo_1.0-1_amd64.deb", "foo-doc_1.0-1_all.deb"])
        );
        assert!(debs_in_changes("Source: foo\n").is_empty());
    }
}
