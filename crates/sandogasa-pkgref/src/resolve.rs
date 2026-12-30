// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Finding the source package a name or a file belongs to, release by
//! release: the same name is built from different source packages in
//! different releases (`zlib-devel` from `zlib` in CentOS Stream 9 and
//! from `zlib-ng` in 10), so the answer is one per release.

use std::fmt;

use sandogasa_fedrq::{Fedrq, epel_branch_for_base};

pub use sandogasa_fedrq::Provider;

/// Which of a release's repositories to ask. Another set may be added,
/// so a `match` on it needs a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Repos {
    /// The release's own.
    Stock,
    /// EPEL's for the release, and nothing of the release beneath it:
    /// asked about `bash`, EPEL has nothing.
    Epel,
}

/// How [`across`] asks: made with [`Options::default`] and set field by
/// field, so that an option added later breaks no caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Options {
    /// Which of each release's repositories to ask: its own unless set.
    pub repos: Repos,
    /// How many releases to ask at a time: four unless set, and never
    /// fewer than one.
    pub jobs: usize,
}

/// What a release's repositories say about a name or a file's path:
/// the seam between this module's reading of the answer and `fedrq`,
/// which a test replaces.
pub trait Lookup: Send + Sync + fmt::Debug {
    /// The packages of `release` that answer to `what`: a source
    /// package of that name, and each binary package that is named so,
    /// provides it or ships it.
    fn providers(&self, release: &str, repos: Repos, what: &str) -> Result<Vec<Provider>, Error>;
}

/// [`Lookup`] through `fedrq`, with a release named as its branch
/// (`c10s`, `f43`). The caller checks that `fedrq` is installed. Made
/// with [`FedrqLookup::new`], so that an option added later breaks no
/// caller.
///
/// EPEL is asked as its own branch for the release (`epel10` for
/// `c10s`, `epel9` for `c9s`), which holds EPEL alone. The `@epel`
/// repositories of the release's branch are the release with EPEL over
/// it, so they answer for `bash` too, and for `c9s` they take in EPEL 9
/// Next. A release with no EPEL is an error.
///
/// A path nothing ships is asked for under every directory the merges of
/// `/usr` make one with its own, whichever it was typed with:
/// `/usr/bin/ip`, as a machine with `/usr/sbin` merged into `/usr/bin`
/// shows it, is `/usr/sbin/ip` in a release from before that merge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FedrqLookup {
    /// The architecture whose packages are asked about: this machine's
    /// unless set. A package built for another architecture alone
    /// (`grub2-efi-x64`, seen from aarch64) is in no repository this
    /// machine reads, so a lookup of it finds nothing without.
    pub arch: Option<String>,
}

impl FedrqLookup {
    /// A lookup of this machine's architecture.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same lookup, of the packages built for `arch` (`x86_64`,
    /// `aarch64`) instead of this machine's. It has to be an
    /// architecture the release has repositories of, not whatever a
    /// build's own name ends in: a `noarch` package is in every one's,
    /// and an `i686` library in x86_64's.
    pub fn with_arch(mut self, arch: impl Into<String>) -> Self {
        self.arch = Some(arch.into());
        self
    }
}

/// What a release's packages make of a name or a path.
///
/// The three are all there is: what answers to a name is a source
/// package of that name, or packages built from others, or nothing. So
/// it stays exhaustive, and a caller's `match` is checked against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// It is a source package there.
    Source(String),
    /// It is no source package there, and these are the source packages
    /// it is built from: the binary package named so, or, when none is,
    /// the packages providing it or shipping it, which are several for
    /// a Provide packages share (`webserver`).
    BuiltFrom(Vec<String>),
    /// Nothing there answers to it.
    Nothing,
}

impl Found {
    /// The source packages it comes to: one for a source package, none
    /// for nothing.
    pub fn sources(&self) -> Vec<String> {
        match self {
            Found::Source(name) => vec![name.clone()],
            Found::BuiltFrom(sources) => sources.clone(),
            Found::Nothing => Vec::new(),
        }
    }
}

/// What several releases make of the same name or path, taken together.
///
/// The three are all there is: no release has it, those that do agree
/// on one source package, or they do not. So it stays exhaustive, and a
/// caller's `match` is checked against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// No release has it.
    Nowhere,
    /// One source package, in each of `releases`: the ones that have
    /// it, in the order given.
    Same {
        source: String,
        releases: Vec<String>,
    },
    /// More than one answer: each release that has it, with its source
    /// packages. One release alone is here when it has several.
    Differ(Vec<(String, Vec<String>)>),
}

/// Why a release gave no answer.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// `fedrq` failed, asked about `what` in `release`.
    Fedrq {
        release: String,
        what: String,
        source: sandogasa_fedrq::Error,
    },
    /// A [`Lookup`] that is not `fedrq`'s failed, asked about `what` in
    /// `release`, with its own error.
    Other {
        release: String,
        what: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The release, which has no EPEL to ask.
    NoEpel(String),
    /// The lookup of `what` in `release` panicked.
    Panicked { release: String, what: String },
}

/// What `providers`, a release's answer for `what`, comes to. A source
/// package named `what` settles it: the name is tried as a source
/// package's before it is tried as anything else. A binary package
/// named `what` comes next, and is the one meant whatever else provides
/// the name: `php-cli` is built from `php`, though `php8.4-cli`, built
/// from `php8.4`, provides `php-cli` too. Only a name no package has is
/// read as what packages provide or ship.
pub fn found(providers: &[Provider], what: &str) -> Found {
    if providers.iter().any(|p| p.is_source() && p.name == what) {
        return Found::Source(what.to_string());
    }
    let binaries = || providers.iter().filter(|p| !p.is_source());
    let named = binaries().any(|p| p.name == what);
    let mut sources: Vec<String> = Vec::new();
    for source in binaries()
        .filter(|p| !named || p.name == what)
        .filter_map(|p| p.source.as_ref())
    {
        if !sources.contains(source) {
            sources.push(source.clone());
        }
    }
    match sources.is_empty() {
        true => Found::Nothing,
        false => Found::BuiltFrom(sources),
    }
}

/// What the releases' answers come to together.
pub fn verdict(per_release: &[(String, Found)]) -> Verdict {
    let have: Vec<(String, Vec<String>)> = per_release
        .iter()
        .map(|(release, found)| (release.clone(), found.sources()))
        .filter(|(_, sources)| !sources.is_empty())
        .collect();
    let Some((_, first)) = have.first() else {
        return Verdict::Nowhere;
    };
    match first.len() == 1 && have.iter().all(|(_, sources)| sources == first) {
        true => Verdict::Same {
            source: first[0].clone(),
            releases: have.into_iter().map(|(release, _)| release).collect(),
        },
        false => Verdict::Differ(have),
    }
}

/// Ask each of `releases` about `what`, as `how` says, and give the
/// answers in the order of `releases`. A lookup starts a process and
/// may download a release's package lists, so several run side by
/// side.
pub fn across(
    lookup: &dyn Lookup,
    releases: &[String],
    what: &str,
    how: &Options,
) -> Vec<(String, Result<Vec<Provider>, Error>)> {
    let repos = how.repos;
    let mut answers = Vec::with_capacity(releases.len());
    for batch in releases.chunks(how.jobs.max(1)) {
        std::thread::scope(|scope| {
            let running: Vec<_> = batch
                .iter()
                .map(|release| scope.spawn(move || lookup.providers(release, repos, what)))
                .collect();
            for (release, handle) in batch.iter().zip(running) {
                let answer = handle.join().unwrap_or_else(|_| {
                    Err(Error::Panicked {
                        release: release.clone(),
                        what: what.to_string(),
                    })
                });
                answers.push((release.clone(), answer));
            }
        });
    }
    answers
}

impl Default for Options {
    /// Each release's own repositories, four releases at a time.
    fn default() -> Self {
        Self {
            repos: Repos::Stock,
            jobs: 4,
        }
    }
}

impl Lookup for FedrqLookup {
    fn providers(&self, release: &str, repos: Repos, what: &str) -> Result<Vec<Provider>, Error> {
        providers_of(&self.query(release, repos)?, what).map_err(|source| Error::Fedrq {
            release: release.to_string(),
            what: what.to_string(),
            source,
        })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Fedrq {
                release,
                what,
                source,
            } => write!(
                f,
                "could not look {what} up in {release}: {}",
                brief(source)
            ),
            Error::Other {
                release,
                what,
                source,
            } => write!(f, "could not look {what} up in {release}: {source}"),
            Error::NoEpel(release) => write!(f, "{release} has no EPEL to look in"),
            Error::Panicked { release, what } => {
                write!(f, "the lookup of {what} in {release} panicked")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Fedrq { source, .. } => Some(source),
            Error::Other { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl FedrqLookup {
    /// The query of `release` in `repos`, of the packages built for
    /// this lookup's architecture.
    fn query(&self, release: &str, repos: Repos) -> Result<Fedrq, Error> {
        let branch = match repos {
            Repos::Stock => release.to_string(),
            Repos::Epel => {
                epel_branch(release).ok_or_else(|| Error::NoEpel(release.to_string()))?
            }
        };
        Ok(Fedrq::for_branch(branch).with_forcearch(self.arch.clone()))
    }
}

/// How `fedrq` names the branch of an EL release, as what comes before
/// and after its version: CentOS Stream (`c10s`), AlmaLinux (`al10`,
/// `al10.1`), Rocky Linux (`rl9`), Oracle Linux (`ol9`) and UBI
/// (`ubi9`, `ubi9.6`).
const EL_BRANCHES: &[(&str, &str)] = &[("c", "s"), ("al", ""), ("rl", ""), ("ol", ""), ("ubi", "")];

/// EPEL's own branch for `release`: `epel10` for `c10s` and for
/// `al10`, and an EPEL branch for itself. `None` for a release EPEL is
/// not built for. A minor release has an EPEL branch of its own from
/// EPEL 10 on (`epel10.1` for `al10.1`); before that, EPEL has one
/// branch for the major version (`epel9` for `ubi9.6`).
fn epel_branch(release: &str) -> Option<String> {
    if release.starts_with("epel") {
        return Some(release.to_string());
    }
    if let Some(branch) = epel_branch_for_base(release) {
        return Some(branch.to_string());
    }
    // A release that table does not have: EPEL names its branch after
    // the version of the EL release it is built for, whoever built
    // that one.
    let version = EL_BRANCHES
        .iter()
        .find_map(|(before, after)| release.strip_prefix(before)?.strip_suffix(after))?;
    let numbered = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (major, minor) = match version.split_once('.') {
        Some((major, minor)) => (major, Some(minor)),
        None => (version, None),
    };
    if !numbered(major) || !minor.is_none_or(numbered) {
        return None;
    }
    match minor {
        Some(minor) if major.parse::<u32>().is_ok_and(|major| major >= 10) => {
            Some(format!("epel{major}.{minor}"))
        }
        _ => Some(format!("epel{major}")),
    }
}

/// The directories a file may be shipped under for one path. `/bin`
/// and `/sbin` are symlinks into `/usr`, and from Fedora 42 on
/// `/usr/sbin` is one to `/usr/bin`, so on a machine with every merge
/// the four are one directory. A release from before a merge, and a
/// package that still lists a file under the old name, have the file
/// under another of them: CentOS Stream 10 ships `/usr/sbin/ip`, and
/// CentOS Stream 9's `nfs-utils` lists `/sbin/mount.nfs`. `/lib` and
/// `/lib64` are symlinks into `/usr` the same way.
const MERGED: &[&[&str]] = &[
    &["/usr/bin/", "/usr/sbin/", "/bin/", "/sbin/"],
    &["/usr/lib/", "/lib/"],
    &["/usr/lib64/", "/lib64/"],
];

/// What answers to `what`: a name, or a path as it was given. Only a path
/// nothing ships is asked about under the directories merged with its
/// own, in a second query: a release from before a merge can have
/// another file of the same name there. In CentOS Stream 10,
/// `/usr/bin/sievec` is Dovecot's and `/usr/sbin/sievec` Cyrus's.
fn providers_of(fedrq: &Fedrq, what: &str) -> Result<Vec<Provider>, sandogasa_fedrq::Error> {
    let given = fedrq.providers(&[what])?;
    if !given.is_empty() {
        return Ok(given);
    }
    fedrq.providers(&merged_with(what))
}

/// The other paths of the file at `what`: under every directory the
/// merges of `/usr` make one with its own ([`MERGED`]), whichever of
/// them it was typed with. None for a name.
fn merged_with(what: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let merged = MERGED.iter().find_map(|dirs| {
        let rest = dirs.iter().find_map(|dir| what.strip_prefix(dir))?;
        Some((dirs, rest))
    });
    if let Some((dirs, rest)) = merged
        && !rest.is_empty()
    {
        for dir in dirs.iter() {
            let path = format!("{dir}{rest}");
            if path != what {
                paths.push(path);
            }
        }
    }
    paths
}

/// A `fedrq` failure in a line: the last thing it printed, which is
/// its error, after any warnings about the repositories it read.
fn brief(error: &sandogasa_fedrq::Error) -> String {
    match error {
        sandogasa_fedrq::Error::Exit { stderr, .. } => stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string()),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A binary package, of an architecture no host has: nothing here
    /// depends on which one it is.
    fn binary(name: &str, source: &str, release: &str, vendor: &str) -> Provider {
        Provider::new(name, "testarch", Some(source), release, Some(vendor))
    }

    fn source(name: &str, release: &str) -> Provider {
        Provider::new(name, "src", None, release, Some("CentOS"))
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_source_package_of_that_name_settles_it() {
        // c9s: `zlib` is a source package, and a binary one built from
        // it.
        let c9s = [
            source("zlib", "40.el9"),
            binary("zlib", "zlib", "40.el9", "CentOS"),
        ];
        assert_eq!(found(&c9s, "zlib"), Found::Source("zlib".to_string()));
        // A source package with no binary package of its name.
        let requests = [
            binary("python3-requests", "python-requests", "1.el10", "CentOS"),
            source("python-requests", "1.el10"),
        ];
        assert_eq!(
            found(&requests, "python-requests"),
            Found::Source("python-requests".to_string())
        );
    }

    #[test]
    fn a_name_that_is_no_source_package_comes_to_what_builds_it() {
        // c10s: nothing is called `zlib`, and `zlib-ng-compat` provides
        // it.
        let c10s = [
            binary("zlib-ng-compat", "zlib-ng", "3.el10", "CentOS"),
            Provider::new(
                "zlib-ng-compat",
                "otherarch",
                Some("zlib-ng"),
                "3.el10",
                Some("CentOS"),
            ),
        ];
        assert_eq!(
            found(&c10s, "zlib"),
            Found::BuiltFrom(strings(&["zlib-ng"]))
        );
        // A file's path is no package's name: a source package is not
        // looked for among its providers.
        let python = [binary("python3", "python3.12", "2.el10", "CentOS")];
        assert_eq!(
            found(&python, "/usr/bin/python3"),
            Found::BuiltFrom(strings(&["python3.12"]))
        );
        // A Provide two packages share.
        let webserver = [
            binary("httpd", "httpd", "1.el10", "CentOS"),
            binary("nginx", "nginx", "1.el10", "CentOS"),
        ];
        assert_eq!(
            found(&webserver, "webserver"),
            Found::BuiltFrom(strings(&["httpd", "nginx"]))
        );
    }

    #[test]
    fn a_binary_package_of_that_name_is_the_one_meant() {
        // c10s: `php8.4-cli` provides `php-cli` beside the package of
        // that name, and is built from another source package.
        let c10s = [
            binary("php8.4-cli", "php8.4", "1.el10", "CentOS"),
            binary("php-cli", "php", "1.el10", "CentOS"),
        ];
        assert_eq!(found(&c10s, "php-cli"), Found::BuiltFrom(strings(&["php"])));
        // Where no package has the name, it is the one providing it.
        let compat = [binary("php8.4-cli", "php8.4", "1.el10", "CentOS")];
        assert_eq!(
            found(&compat, "php-cli"),
            Found::BuiltFrom(strings(&["php8.4"]))
        );
        // A source package of the name still comes first.
        let both = [
            binary("php8.4", "php8.4", "1.el10", "CentOS"),
            binary("php", "php", "1.el10", "CentOS"),
            source("php", "1.el10"),
        ];
        assert_eq!(found(&both, "php"), Found::Source("php".to_string()));
        // A package of the name that names no source says nothing, and
        // the others providing it are not taken for it.
        let odd = [
            Provider::new("php-cli", "testarch", None, "1.el10", None),
            binary("php8.4-cli", "php8.4", "1.el10", "CentOS"),
        ];
        assert_eq!(found(&odd, "php-cli"), Found::Nothing);
    }

    #[test]
    fn nothing_answering_is_nothing() {
        assert_eq!(found(&[], "htop"), Found::Nothing);
        // A source package of another name is not an answer, and a
        // binary package that names no source cannot give one.
        let odd = [
            source("other", "1.el10"),
            Provider::new("htop", "testarch", None, "1.el10", None),
        ];
        assert_eq!(found(&odd, "htop"), Found::Nothing);
        assert!(Found::Nothing.sources().is_empty());
    }

    #[test]
    fn releases_that_agree_are_one_answer() {
        let per_release = [
            ("c10s".to_string(), Found::Source("bash".to_string())),
            ("c9s".to_string(), Found::BuiltFrom(strings(&["bash"]))),
        ];
        assert_eq!(
            verdict(&per_release),
            Verdict::Same {
                source: "bash".to_string(),
                releases: strings(&["c10s", "c9s"]),
            }
        );
        // A release without it is left out, not a disagreement.
        let only_ten = [
            ("c10s".to_string(), Found::Source("zlib-ng".to_string())),
            ("c9s".to_string(), Found::Nothing),
        ];
        assert_eq!(
            verdict(&only_ten),
            Verdict::Same {
                source: "zlib-ng".to_string(),
                releases: strings(&["c10s"]),
            }
        );
    }

    #[test]
    fn releases_that_disagree_are_each_given() {
        let zlib_devel = [
            ("c10s".to_string(), Found::BuiltFrom(strings(&["zlib-ng"]))),
            ("c9s".to_string(), Found::BuiltFrom(strings(&["zlib"]))),
        ];
        assert_eq!(
            verdict(&zlib_devel),
            Verdict::Differ(vec![
                ("c10s".to_string(), strings(&["zlib-ng"])),
                ("c9s".to_string(), strings(&["zlib"])),
            ])
        );
        // One release with two answers is not one answer.
        let webserver = [(
            "c10s".to_string(),
            Found::BuiltFrom(strings(&["httpd", "nginx"])),
        )];
        assert_eq!(
            verdict(&webserver),
            Verdict::Differ(vec![("c10s".to_string(), strings(&["httpd", "nginx"]))])
        );
    }

    #[test]
    fn no_release_having_it_is_nowhere() {
        assert_eq!(verdict(&[]), Verdict::Nowhere);
        let none = [
            ("c10s".to_string(), Found::Nothing),
            ("c9s".to_string(), Found::Nothing),
        ];
        assert_eq!(verdict(&none), Verdict::Nowhere);
    }

    /// A lookup that answers from a table and notes what it was asked.
    #[derive(Debug, Default)]
    struct Table {
        asked: Mutex<Vec<(String, Repos, String)>>,
    }

    impl Lookup for Table {
        fn providers(
            &self,
            release: &str,
            repos: Repos,
            what: &str,
        ) -> Result<Vec<Provider>, Error> {
            self.asked
                .lock()
                .unwrap()
                .push((release.to_string(), repos, what.to_string()));
            match release {
                "c9s" => Ok(vec![binary("zlib-devel", "zlib", "40.el9", "CentOS")]),
                "c10s" => Ok(vec![binary(
                    "zlib-ng-compat-devel",
                    "zlib-ng",
                    "3.el10",
                    "CentOS",
                )]),
                "boom" => panic!("as a lookup must not"),
                other => Err(Error::Other {
                    release: other.to_string(),
                    what: what.to_string(),
                    source: format!("no release {other}").into(),
                }),
            }
        }
    }

    #[test]
    fn every_release_is_asked_and_answers_in_the_order_given() {
        let table = Table::default();
        let releases = strings(&["c10s", "c9s", "c11s"]);
        // Each release's own repositories, four at a time, unless set.
        let mut how = Options::default();
        assert_eq!((how.repos, how.jobs), (Repos::Stock, 4));
        for jobs in [0, 1, 2, 8] {
            how.jobs = jobs;
            let answers = across(&table, &releases, "zlib-devel", &how);
            let names: Vec<&str> = answers.iter().map(|(r, _)| r.as_str()).collect();
            assert_eq!(names, ["c10s", "c9s", "c11s"], "jobs {jobs}");
            assert_eq!(
                found(answers[0].1.as_ref().unwrap(), "zlib-devel"),
                Found::BuiltFrom(strings(&["zlib-ng"]))
            );
            assert_eq!(
                found(answers[1].1.as_ref().unwrap(), "zlib-devel"),
                Found::BuiltFrom(strings(&["zlib"]))
            );
            let failed = answers[2].1.as_ref().unwrap_err();
            assert!(
                matches!(failed, Error::Other { release, what, .. }
                    if release == "c11s" && what == "zlib-devel"),
                "{failed:?}"
            );
        }
        let asked = table.asked.lock().unwrap();
        assert_eq!(asked.len(), 12);
        assert!(
            asked
                .iter()
                .all(|(_, repos, what)| *repos == Repos::Stock && what == "zlib-devel")
        );
    }

    #[test]
    fn a_lookup_that_panics_fails_its_release_alone() {
        let table = Table::default();
        let how = Options {
            repos: Repos::Epel,
            jobs: 2,
        };
        let answers = across(&table, &strings(&["boom", "c9s"]), "x", &how);
        let panicked = answers[0].1.as_ref().unwrap_err();
        assert!(
            matches!(panicked, Error::Panicked { release, what } if release == "boom" && what == "x"),
            "{panicked:?}"
        );
        assert_eq!(panicked.to_string(), "the lookup of x in boom panicked");
        assert!(answers[1].1.is_ok());
        // Every release was asked in the repositories the options name.
        let asked = table.asked.lock().unwrap();
        assert!(asked.iter().all(|(_, repos, _)| *repos == Repos::Epel));
    }

    /// The `@epel` repositories of a release's branch are the release
    /// with EPEL over it, and for c9s EPEL 9 Next as well. EPEL's own
    /// branch is EPEL alone.
    #[test]
    fn epel_is_asked_as_its_own_branch_for_the_release() {
        let here = FedrqLookup::new();
        let stock = here.query("c10s", Repos::Stock).unwrap();
        assert_eq!(stock.branch.as_deref(), Some("c10s"));
        assert_eq!(stock.repo, None);
        assert_eq!(stock.forcearch, None);
        for (release, branch) in [
            ("c10s", "epel10"),
            ("c9s", "epel9"),
            ("al9", "epel9"),
            ("al8", "epel8"),
            ("epel10", "epel10"),
            ("epel9-next", "epel9-next"),
            // A CentOS Stream release newer than sandogasa-fedrq's
            // table of them, and the rebuilds it does not have.
            ("c11s", "epel11"),
            ("al10", "epel10"),
            ("rl9", "epel9"),
            ("rl10", "epel10"),
            ("ol9", "epel9"),
            ("ubi9", "epel9"),
            // A minor release: EPEL has a branch for each from 10 on.
            ("al10.1", "epel10.1"),
            ("rl10.0", "epel10.0"),
            ("ubi9.6", "epel9"),
            ("al8.10", "epel8"),
        ] {
            let epel = here.query(release, Repos::Epel).unwrap();
            assert_eq!(epel.branch.as_deref(), Some(branch), "{release}");
            assert_eq!(epel.repo, None, "{release}");
        }
        // What only looks like one has no EPEL.
        for release in [
            "cs", "c10", "cXs", "f43", "al", "rlX", "ubi", "al10.", "al.1", "al10.x", "al10.1.2",
        ] {
            assert_eq!(epel_branch(release), None, "{release}");
        }
    }

    #[test]
    fn another_architecture_is_asked_of_fedrq_in_either_repositories() {
        // An architecture no host has, so the test reads the same on
        // every one.
        let other = FedrqLookup::new().with_arch("testarch");
        for (repos, branch) in [(Repos::Stock, "c10s"), (Repos::Epel, "epel10")] {
            let asked = other.query("c10s", repos).unwrap();
            assert_eq!(asked.branch.as_deref(), Some(branch));
            assert_eq!(asked.forcearch.as_deref(), Some("testarch"));
        }
    }

    #[test]
    fn a_release_with_no_epel_is_an_error_and_fedrq_is_not_asked() {
        use std::error::Error as _;
        for release in ["f43", "rawhide", "eln"] {
            let e = FedrqLookup::new()
                .providers(release, Repos::Epel, "htop")
                .unwrap_err();
            assert!(matches!(&e, Error::NoEpel(r) if r == release), "{e:?}");
            assert_eq!(e.to_string(), format!("{release} has no EPEL to look in"));
            assert!(e.source().is_none());
        }
    }

    #[test]
    fn a_failed_lookup_says_what_was_asked_where_and_why() {
        use std::error::Error as _;
        let e = Error::Fedrq {
            release: "c10s".to_string(),
            what: "zlib".to_string(),
            source: sandogasa_fedrq::Error::Parse("not what was asked".to_string()),
        };
        assert_eq!(
            e.to_string(),
            "could not look zlib up in c10s: unexpected fedrq output: not what was asked"
        );
        assert!(e.source().is_some());
        // A lookup of the caller's own tells its failure as it likes.
        let e = Error::Other {
            release: "c9s".to_string(),
            what: "zlib".to_string(),
            source: "no network".into(),
        };
        assert_eq!(e.to_string(), "could not look zlib up in c9s: no network");
        assert_eq!(e.source().unwrap().to_string(), "no network");
    }

    #[test]
    fn a_path_has_others_under_every_directory_merged_with_its_own() {
        // c10s ships `/usr/sbin/ip`, and c9s lists `/sbin/mount.nfs`.
        for (what, others) in [
            ("/usr/bin/ip", &["/usr/sbin/ip", "/bin/ip", "/sbin/ip"][..]),
            (
                "/usr/sbin/mount.nfs",
                &["/usr/bin/mount.nfs", "/bin/mount.nfs", "/sbin/mount.nfs"],
            ),
            ("/sbin/ip", &["/usr/bin/ip", "/usr/sbin/ip", "/bin/ip"]),
            ("/bin/sh", &["/usr/bin/sh", "/usr/sbin/sh", "/sbin/sh"]),
            // A library's directory is one with its own under `/usr` only.
            ("/usr/lib64/libz.so.1", &["/lib64/libz.so.1"]),
            (
                "/lib/modules/6.12/vmlinuz",
                &["/usr/lib/modules/6.12/vmlinuz"],
            ),
            // What is under no merged directory has none, and nor has a
            // merged directory itself, or a name.
            ("/etc/passwd", &[]),
            ("/usr/bin/", &[]),
            ("/usr/libexec/x", &[]),
            ("zlib-devel", &[]),
        ] {
            assert_eq!(merged_with(what), others, "{what}");
        }
    }

    /// The other directories are asked only about a path nothing ships:
    /// a file of the same name there is another package's.
    #[test]
    fn a_path_as_given_is_asked_about_before_the_merged_ones() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fedrq");
        let seen = dir.path().join("seen");
        std::fs::write(
            &script,
            format!(
                "echo \"$*\" >> '{}'\n\
                 for a; do case $a in\n\
                 /usr/bin/sievec) echo 'pigeonhole : testarch : dovecot : 1.el10 : CentOS';;\n\
                 /usr/sbin/sievec) echo 'cyrus : testarch : cyrus-imapd : 1.el10 : CentOS';;\n\
                 /usr/sbin/ip) echo 'iproute : testarch : iproute : 1.el10 : CentOS';;\n\
                 esac; done\n",
                seen.display()
            ),
        )
        .unwrap();
        let fedrq = Fedrq::for_branch("c10s").with_stand_in(&script);
        let asked = |what: &str| {
            std::fs::write(&seen, "").unwrap();
            let sources = found(&providers_of(&fedrq, what).unwrap(), what);
            let queries = std::fs::read_to_string(&seen).unwrap().lines().count();
            (sources, queries)
        };
        let from = |source: &str| Found::BuiltFrom(strings(&[source]));
        assert_eq!(asked("/usr/bin/sievec"), (from("dovecot"), 1));
        assert_eq!(asked("/usr/sbin/sievec"), (from("cyrus-imapd"), 1));
        assert_eq!(asked("/usr/bin/ip"), (from("iproute"), 2));
        // A name, or a path with no other, is asked about once.
        assert_eq!(asked("no-such-package"), (Found::Nothing, 1));
        assert_eq!(asked("/etc/none"), (Found::Nothing, 1));
    }

    #[test]
    fn the_lookup_is_of_this_machines_architecture_unless_told() {
        assert_eq!(FedrqLookup::new(), FedrqLookup::default());
        assert_eq!(FedrqLookup::new().arch, None);
        // An architecture no host has, so the test reads the same on
        // every one.
        let other = FedrqLookup::new().with_arch("testarch");
        assert_eq!(other.arch.as_deref(), Some("testarch"));
    }

    #[test]
    fn a_fedrq_failure_is_told_by_its_last_line() {
        use std::os::unix::process::ExitStatusExt;
        let failed = sandogasa_fedrq::Error::Exit {
            status: std::process::ExitStatus::from_raw(256),
            stderr: "WARNING: a repository is listed twice\n\
                     FATAL ERROR: Failed to download metadata for repo 'x'\n\n"
                .to_string(),
        };
        assert_eq!(
            brief(&failed),
            "FATAL ERROR: Failed to download metadata for repo 'x'"
        );
        let silent = sandogasa_fedrq::Error::Exit {
            status: std::process::ExitStatus::from_raw(256),
            stderr: String::new(),
        };
        assert!(brief(&silent).starts_with("fedrq exited with"));
        let parse = sandogasa_fedrq::Error::Parse("not what was asked".to_string());
        assert_eq!(brief(&parse), "unexpected fedrq output: not what was asked");
    }
}
