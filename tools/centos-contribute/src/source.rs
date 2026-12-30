// SPDX-License-Identifier: Apache-2.0 OR MIT

//! From what was typed for the package to the source package a change
//! goes to, and whether it is CentOS Stream's at all.
//!
//! A person names the package by what they have: a source or binary
//! package's name, a build as `rpm -q` prints it, an RPM file, or a
//! file on disk. Two things are settled, in this order:
//!
//! 1. **Whose build it is** ([`place`]), from the package's own header
//!    when `rpm` can read one, and from its release otherwise. A CentOS
//!    SIG's build, EPEL's or Fedora's is not a CentOS Stream
//!    contribution: the run stops there, pointing to that project's
//!    documentation.
//! 2. **Which source package** ([`settle`]), from the header, or by
//!    asking each release's repositories through `fedrq`: the name as
//!    a source package first, then as a binary package, a Provide or a
//!    file. Releases build the same name from different source
//!    packages, so the answer can also settle the branch.
//!
//! A bare name never consults the local system: it names a package,
//! not this machine's copy of it.

use std::sync::Arc;

use sandogasa_cbs::origin::{EPEL_DOCS, Origin, SIGS_DOCS, origin};
use sandogasa_cbs::stream_major;
use sandogasa_pkgref::resolve::{self, Found, Lookup, Repos, Verdict};
use sandogasa_pkgref::{Header, Nevra, Reference, Rpm};

use crate::ask;
use crate::stream::{self, OLDEST_MAJOR};

/// How many releases are asked at once.
const JOBS: usize = 4;

/// What was typed, read, with what its own header says when there is
/// one: enough to tell whose build it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The text as typed.
    pub typed: String,
    pub reference: Reference,
    /// The header of the RPM file, of the installed build, or of the
    /// installed package that owns the file.
    pub header: Option<Header>,
}

/// The source package settled, and what was learned on the way.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settled {
    /// The source package.
    pub package: String,
    /// The branch the evidence names: the build's release, the one
    /// release that builds the package, or the one picked.
    pub branch: Option<String>,
    /// The released branches whose release builds the package; `None`
    /// when no release was asked.
    pub built_in: Option<Vec<String>>,
    /// What to tell the person: where the name led, what was assumed.
    pub said: Vec<String>,
    /// Whether the name was taken as the source package's with nothing
    /// to say that it is one: no release could be asked.
    pub assumed: bool,
}

/// What [`settle`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Settled(Settled),
    /// Nothing answers to what was typed, with the sentence saying so:
    /// the one answer worth asking the package again for.
    Missing(String),
}

/// How a run asks and reports.
#[derive(Debug, Clone, Copy, Default)]
pub struct How {
    /// Whether somebody can be asked.
    pub interactive: bool,
    /// `--yes`: an explicit flag is kept without asking.
    pub yes: bool,
    pub verbose: bool,
    /// `--json`: nothing but the result is printed.
    pub quiet: bool,
}

/// Read `typed` and what its header says, and stop when it is not
/// CentOS Stream's or RHEL's build. Without `rpm` only the release is
/// read, which looks nothing up: what an embargoed report is held to.
pub fn place(typed: &str, rpm: Option<&Rpm>, verbose: bool) -> Result<Placed, String> {
    let reference = Reference::parse(typed).map_err(|e| e.to_string())?;
    let typed = typed.trim().to_string();
    let header = rpm.and_then(|rpm| header_of(&reference, rpm, verbose));
    let whose = match (&header, reference.build()) {
        (Some(header), _) => origin(&header.build.release, header.vendor.as_deref()),
        (None, Some(build)) => origin(&build.release, None),
        (None, None) => Origin::Unknown,
    };
    let placed = Placed {
        typed,
        reference,
        header,
    };
    match elsewhere(&placed.subject(), &whose) {
        Some(why) => Err(why),
        None => Ok(placed),
    }
}

impl Placed {
    /// How to name it in a sentence that goes on "is …": the text as
    /// typed, or for a file, the package it belongs to.
    fn subject(&self) -> String {
        match (&self.reference, &self.header) {
            (Reference::File(path), Some(header)) => {
                format!("{path} belongs to {}, which", header.build)
            }
            _ => self.typed.clone(),
        }
    }

    /// What a report that looks nothing up names it by: the text as
    /// typed, and for an RPM file the build its name spells, as its
    /// path is one on the person's own disk.
    pub fn reported(&self) -> String {
        match &self.reference {
            Reference::Rpm { build, .. } => build.to_string(),
            _ => self.typed.clone(),
        }
    }

    /// The build the evidence names: the header's, or the one typed.
    fn build(&self) -> Option<&Nevra> {
        match &self.header {
            Some(header) => Some(&header.build),
            None => self.reference.build(),
        }
    }
}

/// The source package `placed` comes to.
///
/// `flag` is `--branch`, `released` the branches of the releases whose
/// repositories can be asked, newest first, and `lookup` what asks
/// them: `None` without `fedrq`, when a name is taken as the source
/// package's.
pub fn settle(
    placed: &Placed,
    flag: Option<&str>,
    released: &[String],
    lookup: Option<&Arc<dyn Lookup>>,
    how: &How,
) -> Result<Answer, String> {
    let typed = &placed.typed;
    let hinted = hinted_branch(placed)?;
    let wanted = wanted_branch(typed, flag, hinted.clone(), how)?;
    let mut said = Vec::new();

    // A header speaks for the release its build was made for, and for
    // no other: releases build the same package from different source
    // packages (`zlib-devel` from `zlib` in c9s, from `zlib-ng` in
    // c10s). With another branch wanted, the package is looked up in
    // that release, like a name.
    let own_release = wanted == hinted;
    let header = placed.header.as_ref().filter(|_| own_release);

    // A header whose Vendor is CentOS Stream's or RHEL's settles it:
    // it names the source RPM, and nothing has to be asked.
    if let Some(header) = header
        && origin(&header.build.release, header.vendor.as_deref()) == Origin::Stream
    {
        let package = header.source_name().to_string();
        if package != *typed {
            said.push(format!(
                "{} is built from the source package {package}.",
                placed.subject()
            ));
        }
        return Ok(Answer::Settled(Settled {
            package,
            branch: wanted,
            built_in: None,
            said,
            assumed: false,
        }));
    }

    // What to ask about, and whether it is known to be a source
    // package's name: a header names the source RPM, and so does a
    // source RPM's own name, each for its own release. A file is asked
    // about by its path, and a build by the name of its package, the
    // header's where there is one.
    let (sought, is_source) = match (header, &placed.reference, placed.build()) {
        (Some(header), _, _) => (header.source_name().to_string(), true),
        (None, Reference::File(path), _) => (path.clone(), false),
        (None, _, Some(build)) => (build.name.clone(), build.is_source() && own_release),
        (None, reference, None) => (reference.sought().to_string(), false),
    };

    // The releases to ask: the one wanted, or all of them. One that
    // cannot be asked, and no way to ask any, leave the name as typed.
    let named = "name the source package";
    // Nothing answers for the other release then, and the source package
    // a header names for its own is nearer than the binary package.
    let named_there = placed.header.as_ref().map(|h| h.source_name().to_string());
    let leave = |why: String, needs: &str, said: Vec<String>| {
        let name = named_there.as_ref().unwrap_or(&sought);
        unasked(typed, name, wanted.clone(), (why, needs), said)
    };
    let Some(lookup) = lookup else {
        let install =
            format!("install fedrq (sudo dnf install fedrq) to have it found, or {named}");
        return leave("fedrq is not installed".to_string(), &install, said);
    };
    let ask_in: Vec<String> = match &wanted {
        Some(branch) if released.contains(branch) => vec![branch.clone()],
        Some(branch) if stream_major(branch).is_some_and(|m| m < OLDEST_MAJOR) => {
            // Refused where the branch is checked, with the reason.
            return leave(String::new(), named, said);
        }
        Some(branch) => {
            return leave(format!("{branch} is not a release yet"), named, said);
        }
        None => released.to_vec(),
    };
    if !how.quiet && !how.verbose {
        eprintln!("Looking {sought} up in {}...", and(&ask_in));
    }
    let found = match asked(lookup.as_ref(), &ask_in, Repos::Stock, &sought, how) {
        Ok(found) => found,
        // With the branch known the run goes on as it does without
        // `fedrq`, saying so: the package's repository is still
        // checked.
        Err(e) if wanted.is_some() => {
            return leave(format!("the lookup failed ({e})"), named, said);
        }
        Err(e) => {
            return Err(format!(
                "{e}. Name the source package and its branch (--package, --branch) to go on \
                 without the lookup"
            ));
        }
    };
    let found = found
        .into_iter()
        .map(|(release, providers)| {
            let found = resolve::found(&providers, &sought);
            let found = match is_source && !found.sources().contains(&sought) {
                true => Found::Nothing,
                false => found,
            };
            (release, found)
        })
        .collect::<Vec<_>>();

    let (package, branch, built_in) = match resolve::verdict(&found) {
        Verdict::Nowhere => {
            // Not CentOS Stream's anywhere: EPEL's, or nobody's. EPEL
            // that could not be asked is said to be that, and not taken
            // for EPEL without the package.
            let probe = asked(lookup.as_ref(), &ask_in, Repos::Epel, &sought, how);
            let epel: Vec<String> = probe
                .iter()
                .flatten()
                .filter(|(_, providers)| !providers.is_empty())
                .map(|(release, _)| epel_name(release))
                .collect();
            if !epel.is_empty() {
                return Err(format!(
                    "{typed} is an EPEL package, not CentOS Stream's: it is in {}, and in no \
                     CentOS Stream release asked ({}). A change to it goes to EPEL. See \
                     {EPEL_DOCS}",
                    and(&epel),
                    and(&ask_in)
                ));
            }
            let of_epel = match &probe {
                Ok(_) => ", and neither does EPEL",
                Err(e) => {
                    eprintln!("warning: EPEL could not be asked about {sought}: {e}");
                    "; EPEL could not be asked"
                }
            };
            return Ok(Answer::Missing(format!(
                "CentOS Stream has no package {typed}: nothing in {} is named so, provides \
                 it or ships it{of_epel}. A CentOS SIG's package is documented at {SIGS_DOCS}",
                or(&ask_in)
            )));
        }
        Verdict::Same { source, releases } => {
            // The only release that builds it is the branch, when
            // there were others to ask.
            let only = (releases.len() == 1 && ask_in.len() > 1).then(|| releases[0].clone());
            if source != *typed || only.is_some() {
                said.push(match &only {
                    Some(release) => format!(
                        "{typed} comes from the source package {source}, which only {release} \
                         builds."
                    ),
                    None => format!(
                        "{typed} comes from the source package {source} in {}.",
                        and(&releases)
                    ),
                });
            }
            (source, wanted.or(only), releases)
        }
        Verdict::Differ(per_release) => {
            let (release, sources) = which_release(typed, &per_release, how)?;
            let source = which_source(typed, &release, &sources, how)?;
            (source, Some(release.clone()), vec![release])
        }
    };
    Ok(Answer::Settled(Settled {
        package,
        branch,
        built_in: Some(built_in),
        said,
        assumed: false,
    }))
}

/// Why `subject` is not a contribution to CentOS Stream, when `whose`
/// build it is says so: a SIG's, EPEL's or Fedora's.
fn elsewhere(subject: &str, whose: &Origin) -> Option<String> {
    match whose {
        Origin::Stream | Origin::Unknown => None,
        Origin::Fedora => Some(format!(
            "{subject} is a Fedora build, and this tool guides a contribution to CentOS Stream"
        )),
        // EPEL's, a SIG's, and any other project's `sandogasa-cbs`
        // comes to tell apart: one with no name leaves nothing to say.
        other => {
            let builder = other.whose()?;
            let see = other
                .docs()
                .map(|docs| format!(" See {docs}"))
                .unwrap_or_default();
            Some(format!(
                "{subject} is a build of {builder}, not of CentOS Stream: a change to it goes \
                 there.{see}"
            ))
        }
    }
}

/// The header of what `reference` names, when `rpm` has one. An RPM
/// file's is its own. An installed package's counts only when it is an
/// EL build: on a Fedora workstation `/usr/bin/python3` is Fedora's,
/// and says nothing about the CentOS Stream package the person means.
fn header_of(reference: &Reference, rpm: &Rpm, verbose: bool) -> Option<Header> {
    let el_build = |header: Option<Header>| header.filter(|h| h.build.dist_major().is_some());
    let (mode, what, read) = match reference {
        Reference::Name(_) => return None,
        Reference::Rpm { path, .. } => ("-qp --nomanifest", path.clone(), rpm.of_file(path)),
        // A source package is never installed, so there is nothing to ask.
        Reference::Build(build) if build.is_source() => return None,
        Reference::Build(build) => (
            "-q",
            build.to_string(),
            rpm.of_installed(build).map(el_build),
        ),
        Reference::File(path) => ("-qf", path.clone(), rpm.of_owner(path).map(el_build)),
        // A way to name a package that this tool does not read yet.
        _ => return None,
    };
    if verbose {
        eprintln!("[centos-contribute] rpm {mode} {what}");
    }
    match read {
        Ok(header) => header,
        Err(e) => {
            if verbose {
                eprintln!("[centos-contribute] {e}: reading no header");
            }
            None
        }
    }
}

/// The branch of the release the build was made for: `c9s` for
/// `40.el9`. An error for a release that takes no contributions.
fn hinted_branch(placed: &Placed) -> Result<Option<String>, String> {
    let Some(major) = placed.build().and_then(Nevra::dist_major) else {
        return Ok(None);
    };
    if major < OLDEST_MAJOR {
        return Err(format!(
            "{} is built for EL {major}, and c{major}s has reached its end of life and \
             takes no contributions",
            placed.subject(),
        ));
    }
    Ok(Some(format!("c{major}s")))
}

/// The branch to work on, between `--branch` and the one the build's
/// release names. When they disagree the release is the evidence: at a
/// terminal it is offered, and under `--yes` or with nobody to ask the
/// flag is kept and the disagreement reported.
fn wanted_branch(
    typed: &str,
    flag: Option<&str>,
    hinted: Option<String>,
    how: &How,
) -> Result<Option<String>, String> {
    let (Some(flag), Some(hinted)) = (flag, &hinted) else {
        return Ok(flag.map(str::to_string).or(hinted));
    };
    if flag == hinted {
        return Ok(Some(hinted.clone()));
    }
    let differ = format!(
        "{typed} is built for EL {} ({hinted}), and --branch says {flag}",
        stream_major(hinted).unwrap_or_default()
    );
    if how.interactive && !how.yes {
        println!("{differ}.");
        let switch =
            ask::yes_no(&format!("Use {hinted} instead?"), true).map_err(|e| e.to_string())?;
        return Ok(Some(match switch {
            true => hinted.clone(),
            false => flag.to_string(),
        }));
    }
    eprintln!("warning: {differ}: keeping {flag}");
    Ok(Some(flag.to_string()))
}

/// The answer when no release answers, for the reason `why`: the name
/// is taken as the source package's. A file's path names no package,
/// and something only a lookup could resolve is not one either: the
/// error then says what the run `needs` instead.
fn unasked(
    typed: &str,
    sought: &str,
    branch: Option<String>,
    (why, needs): (String, &str),
    mut said: Vec<String>,
) -> Result<Answer, String> {
    let because = match why.is_empty() {
        true => String::new(),
        false => format!(": {why}"),
    };
    if sought.starts_with('/') {
        return Err(format!(
            "cannot tell which package ships {sought}{because}; {needs}"
        ));
    }
    if stream::package_name(sought).is_err() {
        return Err(format!(
            "cannot tell which package {typed} comes from{because}; {needs}"
        ));
    }
    if !why.is_empty() {
        said.push(format!(
            "Taking {sought} as a source package's name{because}."
        ));
    }
    Ok(Answer::Settled(Settled {
        package: sought.to_string(),
        branch,
        built_in: None,
        said,
        assumed: true,
    }))
}

/// Ask `releases` about `sought`, and give each one's answer; the
/// first failure otherwise.
fn asked(
    lookup: &dyn Lookup,
    releases: &[String],
    repos: Repos,
    sought: &str,
    how: &How,
) -> Result<Vec<(String, Vec<resolve::Provider>)>, String> {
    if how.verbose {
        let whose = match repos {
            Repos::Epel => " (EPEL)",
            _ => "",
        };
        for release in releases {
            eprintln!("[centos-contribute] fedrq: {sought} in {release}{whose}");
        }
    }
    let mut options = resolve::Options::default();
    options.repos = repos;
    options.jobs = JOBS;
    resolve::across(lookup, releases, sought, &options)
        .into_iter()
        .map(|(release, answer)| match answer {
            Ok(providers) => Ok((release, providers)),
            Err(e) => Err(e.to_string()),
        })
        .collect()
}

/// The release to work on when they build `typed` from different
/// source packages, with that release's: asked at a terminal, an error
/// naming `--branch` otherwise. One release alone is itself.
fn which_release(
    typed: &str,
    per_release: &[(String, Vec<String>)],
    how: &How,
) -> Result<(String, Vec<String>), String> {
    if let [only] = per_release {
        return Ok(only.clone());
    }
    let each: Vec<(String, String)> = per_release
        .iter()
        .map(|(release, sources)| (release.clone(), sources.join(", ")))
        .collect();
    if !how.interactive {
        let listed: Vec<String> = each
            .iter()
            .map(|(release, sources)| format!("{sources} in {release}"))
            .collect();
        return Err(format!(
            "{typed} comes from different source packages, {}: say which release the change \
             is for with --branch",
            and(&listed)
        ));
    }
    let options: Vec<(&str, &str)> = each.iter().map(|(r, s)| (r.as_str(), s.as_str())).collect();
    let at = ask::pick(
        &format!(
            "{typed} comes from a different source package in each release. Which release is \
             the change for?"
        ),
        &options,
    )
    .map_err(|e| e.to_string())?;
    Ok(per_release[at].clone())
}

/// The source package to work on when several of `release` answer to
/// `typed`, as for a Provide packages share: asked at a terminal, an
/// error listing them otherwise.
fn which_source(
    typed: &str,
    release: &str,
    sources: &[String],
    how: &How,
) -> Result<String, String> {
    if let [only] = sources {
        return Ok(only.clone());
    }
    if !how.interactive {
        return Err(format!(
            "{typed} comes from several source packages in {release} ({}): name the one the \
             change is for with --package",
            sources.join(", ")
        ));
    }
    let options: Vec<(&str, &str)> = sources.iter().map(|s| (s.as_str(), "")).collect();
    let at = ask::pick(
        &format!(
            "{typed} comes from several source packages in {release}. Which one is the change \
             for?"
        ),
        &options,
    )
    .map_err(|e| e.to_string())?;
    Ok(sources[at].clone())
}

/// EPEL's name for a release's branch: `EPEL 10` for `c10s`.
fn epel_name(release: &str) -> String {
    match stream_major(release) {
        Some(major) => format!("EPEL {major}"),
        None => format!("EPEL for {release}"),
    }
}

/// `items` as a sentence lists them: `c10s and c9s`.
fn and(items: &[String]) -> String {
    joined(items, "and")
}

/// `items` as alternatives: `c10s or c9s`.
fn or(items: &[String]) -> String {
    joined(items, "or")
}

fn joined(items: &[String], word: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} {word} {last}", most.join(", ")),
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Mutex;

    use sandogasa_config::test_support::Answers;
    use sandogasa_pkgref::resolve::Provider;

    use super::*;

    /// A lookup that answers from a table of `(release, name or path)`
    /// and notes what it was asked; anything not in the table has no
    /// provider. EPEL's are the entries whose release ends `+epel`.
    #[derive(Debug, Default)]
    pub struct Repositories {
        table: HashMap<(String, String), Vec<Provider>>,
        failing: Vec<String>,
        asked: Mutex<Vec<String>>,
    }

    impl Repositories {
        /// CentOS Stream 9 and 10 as they were on 2026-12-03, as far
        /// as the tests go, with `htop` in EPEL.
        pub fn stream() -> Self {
            let mut repositories = Self::default();
            let binary = |name: &str, source: &str, release: &str| {
                Provider::new(name, "x86_64", Some(source), release, Some("CentOS"))
            };
            let source = |name: &str, release: &str| {
                Provider::new(name, "src", None, release, Some("CentOS"))
            };
            for (release, what, providers) in [
                (
                    "c9s",
                    "zlib",
                    vec![source("zlib", "40.el9"), binary("zlib", "zlib", "40.el9")],
                ),
                (
                    "c10s",
                    "zlib",
                    vec![binary("zlib-ng-compat", "zlib-ng", "3.el10")],
                ),
                (
                    "c9s",
                    "zlib-devel",
                    vec![binary("zlib-devel", "zlib", "40.el9")],
                ),
                (
                    "c10s",
                    "zlib-devel",
                    vec![binary("zlib-ng-compat-devel", "zlib-ng", "3.el10")],
                ),
                (
                    "c10s",
                    "zlib-ng",
                    vec![
                        source("zlib-ng", "3.el10"),
                        binary("zlib-ng", "zlib-ng", "3.el10"),
                    ],
                ),
                (
                    "c9s",
                    "python3",
                    vec![binary("python3", "python3.9", "1.el9")],
                ),
                (
                    "c10s",
                    "python3",
                    vec![binary("python3", "python3.12", "2.el10")],
                ),
                (
                    "c10s",
                    "/usr/bin/python3",
                    vec![binary("python3", "python3.12", "2.el10")],
                ),
                (
                    "c10s",
                    "webserver",
                    vec![
                        binary("httpd", "httpd", "1.el10"),
                        binary("nginx", "nginx", "1.el10"),
                    ],
                ),
                (
                    "c10s+epel",
                    "htop",
                    vec![Provider::new(
                        "htop",
                        "x86_64",
                        Some("htop"),
                        "5.el10_0",
                        Some("Fedora Project"),
                    )],
                ),
            ] {
                repositories
                    .table
                    .insert((release.to_string(), what.to_string()), providers);
            }
            repositories
        }

        /// The same, with `release` answering `providers` for `what`.
        pub fn with(mut self, release: &str, what: &str, providers: Vec<Provider>) -> Self {
            self.table
                .insert((release.to_string(), what.to_string()), providers);
            self
        }

        /// The same, with `release` failing to answer.
        pub fn failing(mut self, release: &str) -> Self {
            self.failing.push(release.to_string());
            self
        }

        /// As the [`Lookup`] a run is given.
        pub fn shared(self) -> Arc<dyn Lookup> {
            Arc::new(self)
        }

        /// What was asked, as `release: what`, sorted.
        pub fn asked(&self) -> Vec<String> {
            let mut asked = self.asked.lock().unwrap().clone();
            asked.sort();
            asked
        }
    }

    impl Lookup for Repositories {
        fn providers(
            &self,
            release: &str,
            repos: Repos,
            what: &str,
        ) -> Result<Vec<Provider>, resolve::Error> {
            let release = match repos {
                Repos::Epel => format!("{release}+epel"),
                _ => release.to_string(),
            };
            self.asked
                .lock()
                .unwrap()
                .push(format!("{release}: {what}"));
            if self.failing.contains(&release) {
                return Err(resolve::Error::Other {
                    release,
                    what: what.to_string(),
                    source: "no network".into(),
                });
            }
            Ok(self
                .table
                .get(&(release, what.to_string()))
                .cloned()
                .unwrap_or_default())
        }
    }

    /// An `rpm` that answers every query with `line`, or with nothing
    /// and a failure when `line` is empty.
    pub fn fake_rpm(dir: &Path, line: &str) -> Rpm {
        let script = dir.join("rpm.sh");
        // With no package to answer with, what `rpm` says of one it
        // does not have.
        let (line, code) = match line.is_empty() {
            true => ("package zlib is not installed", 1),
            false => (line, 0),
        };
        std::fs::write(&script, format!("printf '%s\\n' '{line}'\nexit {code}\n")).unwrap();
        Rpm::new(vec!["sh".to_string(), script.display().to_string()])
    }

    fn released() -> Vec<String> {
        vec!["c10s".to_string(), "c9s".to_string()]
    }

    const QUIET: How = How {
        interactive: false,
        yes: false,
        verbose: false,
        quiet: true,
    };

    const ASKING: How = How {
        interactive: true,
        ..QUIET
    };

    /// `typed` placed with no `rpm`, and settled against the stream.
    fn resolved(typed: &str, flag: Option<&str>, how: &How) -> Result<Answer, String> {
        let placed = place(typed, None, false)?;
        let lookup = Repositories::stream().shared();
        settle(&placed, flag, &released(), Some(&lookup), how)
    }

    fn ok(answer: Result<Answer, String>) -> Settled {
        match answer.unwrap() {
            Answer::Settled(settled) => settled,
            Answer::Missing(why) => panic!("missing: {why}"),
        }
    }

    #[test]
    fn a_sig_s_build_is_sent_to_the_sig_by_its_release() {
        let e = place("systemd-258-1.hs.el10.x86_64", None, false).unwrap_err();
        assert_eq!(
            e,
            "systemd-258-1.hs.el10.x86_64 is a build of the CentOS Hyperscale SIG, not of \
             CentOS Stream: a change to it goes there. See https://sigs.centos.org/hyperscale/"
        );
        let e = place("rsync-3.4.1-2~proposed.el10.x86_64.rpm", None, false).unwrap_err();
        assert!(e.contains("the CentOS Proposed Updates SIG"), "{e}");
        assert!(
            e.ends_with("https://sigs.centos.org/proposed_updates/"),
            "{e}"
        );
        // A SIG's, and the release does not say which.
        let e = place("ceph-19.2.1-1.el10s.x86_64", None, false).unwrap_err();
        assert!(e.contains("is a build of a CentOS SIG"), "{e}");
        assert!(e.ends_with("See https://sigs.centos.org/"), "{e}");
    }

    #[test]
    fn a_fedora_build_is_not_a_contribution_to_centos_stream() {
        let e = place("bash-5.3.0-2.fc45.x86_64", None, false).unwrap_err();
        assert!(
            e.starts_with("bash-5.3.0-2.fc45.x86_64 is a Fedora build"),
            "{e}"
        );
    }

    #[test]
    fn what_cannot_be_read_is_refused_before_anything_else() {
        let e = place("usr/bin/python3", None, false).unwrap_err();
        assert!(e.contains("is not an absolute path"), "{e}");
    }

    #[test]
    fn a_name_and_a_plain_el_build_are_placed_without_a_header() {
        for typed in [
            "zlib",
            "zlib-devel-1.2.11-40.el9.x86_64",
            " /usr/bin/python3 ",
        ] {
            let placed = place(typed, None, false).unwrap();
            assert_eq!(placed.typed, typed.trim());
            assert_eq!(placed.header, None);
        }
    }

    #[test]
    fn an_rpm_file_s_vendor_names_the_sig_its_release_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ceph-19.2.1-1.el10s.x86_64.rpm");
        std::fs::write(&file, "").unwrap();
        let rpm = fake_rpm(
            dir.path(),
            "ceph\t2\t19.2.1\t1.el10s\tx86_64\tCentOS Storage SIG\tceph-19.2.1-1.el10s.src.rpm\t(none)\t(none)",
        );
        let e = place(&file.display().to_string(), Some(&rpm), false).unwrap_err();
        assert!(e.contains("is a build of the CentOS Storage SIG"), "{e}");
        assert!(e.ends_with("See https://sigs.centos.org/storage/"), "{e}");
    }

    #[test]
    fn an_epel_build_is_told_by_its_vendor() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("htop-3.3.0-5.el10_0.x86_64.rpm");
        std::fs::write(&file, "").unwrap();
        let rpm = fake_rpm(
            dir.path(),
            "htop\t(none)\t3.3.0\t5.el10_0\tx86_64\tFedora Project\thtop-3.3.0-5.el10_0.src.rpm\t(none)\t(none)",
        );
        let e = place(&file.display().to_string(), Some(&rpm), true).unwrap_err();
        assert!(
            e.contains("is a build of EPEL, not of CentOS Stream"),
            "{e}"
        );
        assert!(e.ends_with(EPEL_DOCS), "{e}");
    }

    #[test]
    fn a_file_s_owner_says_whose_it_is_and_what_it_was_built_from() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("systemd");
        std::fs::write(&file, "").unwrap();
        let path = file.display().to_string();
        // A SIG's package installed here.
        let hyperscale = fake_rpm(
            dir.path(),
            "systemd\t(none)\t258\t1.hs.el10\tx86_64\tCentOS Hyperscale SIG\t\
             systemd-258-1.hs.el10.src.rpm\t(none)\t(none)",
        );
        let e = place(&path, Some(&hyperscale), false).unwrap_err();
        assert!(
            e.starts_with(&format!(
                "{path} belongs to systemd-258-1.hs.el10.x86_64, which is a build of the \
                 CentOS Hyperscale SIG"
            )),
            "{e}"
        );
        // CentOS Stream's own: the header settles the source package
        // and the release, and nothing is asked.
        let stream = fake_rpm(
            dir.path(),
            "python3\t(none)\t3.12.9\t2.el10\tx86_64\tCentOS\tpython3.12-3.12.9-2.el10.src.rpm\t(none)\t(none)",
        );
        let placed = place(&path, Some(&stream), false).unwrap();
        let lookup = Repositories::stream();
        let shared: Arc<dyn Lookup> = Arc::new(lookup);
        let settled = ok(settle(&placed, None, &released(), Some(&shared), &QUIET));
        assert_eq!(settled.package, "python3.12");
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        assert_eq!(settled.built_in, None);
        assert_eq!(
            settled.said,
            [format!(
                "{path} belongs to python3-3.12.9-2.el10.x86_64, which is built from the \
                 source package python3.12."
            )]
        );
    }

    /// Releases build the same package from different source packages:
    /// what an RPM says of itself holds for the release it was built
    /// for, and another branch is asked what builds it there.
    #[test]
    fn an_rpm_of_another_release_is_looked_up_in_the_branch_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("zlib-devel-1.2.11-40.el9.x86_64.rpm");
        std::fs::write(&file, "").unwrap();
        let rpm = fake_rpm(
            dir.path(),
            "zlib-devel\t(none)\t1.2.11\t40.el9\tx86_64\tCentOS\tzlib-1.2.11-40.el9.src.rpm\t(none)\t(none)",
        );
        let placed = place(&file.display().to_string(), Some(&rpm), false).unwrap();
        let repositories = Arc::new(Repositories::stream());
        let lookup: Arc<dyn Lookup> = repositories.clone();
        // Its own release: the header settles it, and nothing is asked.
        for flag in [None, Some("c9s")] {
            let settled = ok(settle(&placed, flag, &released(), Some(&lookup), &QUIET));
            assert_eq!(
                (settled.package.as_str(), settled.branch.as_deref()),
                ("zlib", Some("c9s"))
            );
        }
        assert!(repositories.asked().is_empty());
        // Another release: CentOS Stream 10 builds zlib-devel from
        // zlib-ng, and that is where the change goes.
        let settled = ok(settle(
            &placed,
            Some("c10s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert_eq!(repositories.asked(), ["c10s: zlib-devel"]);
        assert_eq!(
            (settled.package.as_str(), settled.branch.as_deref()),
            ("zlib-ng", Some("c10s"))
        );
        assert_eq!(settled.built_in, Some(vec!["c10s".to_string()]));
        assert!(!settled.assumed);
        // A file an installed package owns, likewise, by its path.
        let owned = dir.path().join("python3");
        std::fs::write(&owned, "").unwrap();
        let rpm = fake_rpm(
            dir.path(),
            "python3\t(none)\t3.9.21\t1.el9\tx86_64\tCentOS\tpython3.9-3.9.21-1.el9.src.rpm\t(none)\t(none)",
        );
        let path = owned.display().to_string();
        let placed = place(&path, Some(&rpm), false).unwrap();
        let lookup = Repositories::stream()
            .with(
                "c10s",
                &path,
                vec![Provider::new(
                    "python3",
                    "x86_64",
                    Some("python3.12"),
                    "2.el10",
                    Some("CentOS"),
                )],
            )
            .shared();
        let settled = ok(settle(
            &placed,
            Some("c10s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert_eq!(settled.package, "python3.12");
        // A source RPM names its source package for its own release:
        // in another, the name is one to look up like any other.
        let source = place("zlib-1.2.11-40.el9.src", None, false).unwrap();
        let lookup = Repositories::stream().shared();
        let settled = ok(settle(
            &source,
            Some("c10s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert_eq!(settled.package, "zlib-ng");
    }

    #[test]
    fn an_installed_package_that_is_no_el_build_is_not_evidence() {
        // A Fedora workstation's own /usr/bin/python3.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("python3");
        std::fs::write(&file, "").unwrap();
        let fedora = fake_rpm(
            dir.path(),
            "python3\t(none)\t3.15.2\t1.fc45\tx86_64\tFedora Project\t\
             python3.15-3.15.2-1.fc45.src.rpm\t(none)\t(none)",
        );
        let placed = place(&file.display().to_string(), Some(&fedora), true).unwrap();
        assert_eq!(placed.header, None);
        // A build typed that is not installed, and an rpm that cannot
        // be run, leave no header either.
        let none = fake_rpm(dir.path(), "");
        let placed = place("zlib-1.2.11-40.el9.x86_64", Some(&none), false).unwrap();
        assert_eq!(placed.header, None);
        let missing = Rpm::new(vec!["nonexistent-rpm-xyz-123".to_string()]);
        let placed = place("zlib-1.2.11-40.el9.x86_64", Some(&missing), true).unwrap();
        assert_eq!(placed.header, None);
        // A source build is never installed, so rpm is not asked about
        // one: this rpm would answer.
        let el = fake_rpm(
            dir.path(),
            "zlib\t(none)\t1.2.11\t40.el9\tx86_64\tCentOS\t\
             zlib-1.2.11-40.el9.src.rpm\t(none)\t(none)",
        );
        let placed = place("zlib-1.2.11-40.el9.x86_64", Some(&el), true).unwrap();
        assert!(placed.header.is_some());
        let placed = place("zlib-1.2.11-40.el9.src", Some(&el), true).unwrap();
        assert_eq!(placed.header, None);
        // A bare name never asks.
        let placed = place("python3", Some(&fedora), false).unwrap();
        assert_eq!(placed.header, None);
    }

    #[test]
    fn a_header_that_does_not_say_whose_it_is_leaves_it_to_the_lookup() {
        // Some of CentOS Stream's own builds carry Vendor `Koji`.
        let dir = tempfile::tempdir().unwrap();
        let rpm = fake_rpm(
            dir.path(),
            "zlib-ng-compat\t(none)\t2.2.3\t3.el10\tx86_64\tKoji\tzlib-ng-2.2.3-3.el10.src.rpm\t(none)\t(none)",
        );
        let placed = place("zlib-ng-compat-2.2.3-3.el10.x86_64", Some(&rpm), false).unwrap();
        assert!(placed.header.is_some());
        let repositories = Arc::new(Repositories::stream());
        let lookup: Arc<dyn Lookup> = repositories.clone();
        let settled = ok(settle(&placed, None, &released(), Some(&lookup), &QUIET));
        // The source RPM's name is what is asked about, as a source
        // package, in the build's own release.
        assert_eq!(repositories.asked(), ["c10s: zlib-ng"]);
        assert_eq!(settled.package, "zlib-ng");
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
    }

    #[test]
    fn a_source_package_s_name_is_itself_where_a_release_builds_it() {
        // c9s builds `zlib`; c10s has no such source package, and
        // builds what provides it from `zlib-ng`.
        let nine = ok(resolved("zlib", Some("c9s"), &QUIET));
        assert_eq!(nine.package, "zlib");
        assert_eq!(nine.built_in, Some(vec!["c9s".to_string()]));
        assert!(nine.said.is_empty(), "{:?}", nine.said);
        let ten = ok(resolved("zlib", Some("c10s"), &QUIET));
        assert_eq!(ten.package, "zlib-ng");
        assert_eq!(
            ten.said,
            ["zlib comes from the source package zlib-ng in c10s."]
        );
    }

    #[test]
    fn a_binary_package_comes_to_its_source_package() {
        let settled = ok(resolved("python3", Some("c10s"), &QUIET));
        assert_eq!(settled.package, "python3.12");
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
    }

    #[test]
    fn a_build_is_looked_up_by_its_name_in_its_own_release() {
        let repositories = Arc::new(Repositories::stream());
        let lookup: Arc<dyn Lookup> = repositories.clone();
        let placed = place("zlib-devel-1.2.11-40.el9.x86_64", None, false).unwrap();
        let settled = ok(settle(&placed, None, &released(), Some(&lookup), &QUIET));
        assert_eq!(repositories.asked(), ["c9s: zlib-devel"]);
        assert_eq!(settled.package, "zlib");
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
        assert_eq!(
            settled.said,
            ["zlib-devel-1.2.11-40.el9.x86_64 comes from the source package zlib in c9s."]
        );
    }

    #[test]
    fn a_source_rpm_names_its_source_package_and_is_still_checked() {
        let settled = ok(resolved("zlib-1.2.11-40.el9.src.rpm", None, &QUIET));
        assert_eq!(settled.package, "zlib");
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
        // A source RPM of a package the release only provides is not
        // that release's source package.
        let answer = settled_missing("zlib-2.0-1.el10.src.rpm");
        assert!(answer.starts_with("CentOS Stream has no package zlib-2.0-1.el10.src.rpm"));
    }

    fn settled_missing(typed: &str) -> String {
        match resolved(typed, None, &QUIET).unwrap() {
            Answer::Missing(why) => why,
            Answer::Settled(settled) => panic!("settled: {settled:?}"),
        }
    }

    #[test]
    fn a_file_comes_to_the_source_of_the_package_that_ships_it() {
        // Only c10s ships it at this path in the table: that is the
        // branch.
        let settled = ok(resolved("/usr/bin/python3", None, &QUIET));
        assert_eq!(settled.package, "python3.12");
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        assert_eq!(settled.built_in, Some(vec!["c10s".to_string()]));
        assert_eq!(
            settled.said,
            [
                "/usr/bin/python3 comes from the source package python3.12, which only c10s \
              builds."
            ]
        );
    }

    #[test]
    #[serial_test::serial]
    fn releases_that_differ_are_asked_about_at_a_terminal() {
        let answers = Answers::new(&["2"]);
        let settled = ok(resolved("zlib-devel", None, &ASKING));
        assert_eq!(answers.left(), 0);
        assert_eq!(settled.package, "zlib");
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
        assert_eq!(settled.built_in, Some(vec!["c9s".to_string()]));
        drop(answers);
        // With nobody to ask, the flag that answers it is named.
        let e = resolved("zlib-devel", None, &QUIET).unwrap_err();
        assert_eq!(
            e,
            "zlib-devel comes from different source packages, zlib-ng in c10s and zlib in \
             c9s: say which release the change is for with --branch"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_provide_several_packages_share_is_asked_about() {
        let answers = Answers::new(&["nginx"]);
        let settled = ok(resolved("webserver", Some("c10s"), &ASKING));
        assert_eq!(answers.left(), 0);
        assert_eq!(settled.package, "nginx");
        drop(answers);
        let e = resolved("webserver", Some("c10s"), &QUIET).unwrap_err();
        assert_eq!(
            e,
            "webserver comes from several source packages in c10s (httpd, nginx): name the \
             one the change is for with --package"
        );
    }

    #[test]
    fn a_package_only_epel_has_is_sent_to_epel() {
        let repositories = Arc::new(Repositories::stream());
        let lookup: Arc<dyn Lookup> = repositories.clone();
        let placed = place("htop", None, false).unwrap();
        let e = settle(&placed, None, &released(), Some(&lookup), &QUIET).unwrap_err();
        assert_eq!(
            e,
            format!(
                "htop is an EPEL package, not CentOS Stream's: it is in EPEL 10, and in no \
                 CentOS Stream release asked (c10s and c9s). A change to it goes to EPEL. See \
                 {EPEL_DOCS}"
            )
        );
        // EPEL is asked only once CentOS Stream had nothing.
        assert_eq!(
            repositories.asked(),
            [
                "c10s+epel: htop",
                "c10s: htop",
                "c9s+epel: htop",
                "c9s: htop"
            ]
        );
    }

    #[test]
    fn what_nothing_answers_to_is_missing_with_where_else_to_look() {
        let why = settled_missing("nosuchpkg");
        assert_eq!(
            why,
            "CentOS Stream has no package nosuchpkg: nothing in c10s or c9s is named so, \
             provides it or ships it, and neither does EPEL. A CentOS SIG's package is \
             documented at https://sigs.centos.org/"
        );
    }

    #[test]
    fn a_release_that_cannot_be_asked_fails_the_run_with_a_way_on() {
        let lookup = Repositories::stream().failing("c9s").shared();
        let placed = place("zlib", None, false).unwrap();
        let verbose = How {
            verbose: true,
            ..QUIET
        };
        let e = settle(&placed, None, &released(), Some(&lookup), &verbose).unwrap_err();
        assert!(
            e.starts_with("could not look zlib up in c9s: no network."),
            "{e}"
        );
        assert!(e.contains("--package, --branch"), "{e}");
        // The way on is one: with the branch named, the lookup that
        // fails is passed over, and the name is taken as it is without
        // `fedrq`.
        let settled = ok(settle(
            &placed,
            Some("c9s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert_eq!(
            (settled.package.as_str(), settled.branch.as_deref()),
            ("zlib", Some("c9s"))
        );
        assert!(settled.assumed);
        assert_eq!(settled.built_in, None);
        assert_eq!(
            settled.said,
            [
                "Taking zlib as a source package's name: the lookup failed (could not look \
              zlib up in c9s: no network)."
            ]
        );
        // A build's release names the branch as the flag would.
        let build = place("zlib-devel-1.2.11-40.el9.x86_64", None, false).unwrap();
        let settled = ok(settle(&build, None, &released(), Some(&lookup), &QUIET));
        assert_eq!(settled.package, "zlib-devel");
        assert!(settled.assumed);
        // A file's path is no package's name: the run says what it
        // needs, which is not `fedrq`, as that is installed.
        let file = place("/usr/bin/python3", None, false).unwrap();
        let e = settle(&file, Some("c9s"), &released(), Some(&lookup), &QUIET).unwrap_err();
        assert_eq!(
            e,
            "cannot tell which package ships /usr/bin/python3: the lookup failed (could not \
             look /usr/bin/python3 up in c9s: no network); name the source package"
        );
        // EPEL failing to answer is not a failure: it is asked only to
        // say where else a package is. It is said not to have been
        // asked, and not to be without the package.
        let lookup = Repositories::stream().failing("c10s+epel").shared();
        let placed = place("htop", None, false).unwrap();
        let answer = settle(&placed, Some("c10s"), &released(), Some(&lookup), &verbose);
        let Ok(Answer::Missing(missing)) = answer else {
            panic!("{answer:?}");
        };
        assert!(
            missing.contains("provides it or ships it; EPEL could not be asked. A CentOS SIG"),
            "{missing}"
        );
        // Asked, and without it.
        let lookup = Repositories::stream().shared();
        let placed = place("nosuchpkg", None, false).unwrap();
        let answer = settle(&placed, Some("c10s"), &released(), Some(&lookup), &QUIET);
        let Ok(Answer::Missing(missing)) = answer else {
            panic!("{answer:?}");
        };
        assert!(
            missing.contains("provides it or ships it, and neither does EPEL. A CentOS SIG"),
            "{missing}"
        );
    }

    #[test]
    fn without_fedrq_a_name_is_taken_as_the_source_package_s() {
        let placed = place("zlib", None, false).unwrap();
        let settled = ok(settle(&placed, Some("c10s"), &released(), None, &QUIET));
        assert_eq!(settled.package, "zlib");
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        assert_eq!(settled.built_in, None);
        assert_eq!(
            settled.said,
            ["Taking zlib as a source package's name: fedrq is not installed."]
        );
        assert!(settled.assumed);
        // A build's name likewise, with its release for the branch.
        let placed = place("zlib-devel-1.2.11-40.el9.x86_64", None, false).unwrap();
        let settled = ok(settle(&placed, None, &released(), None, &QUIET));
        assert_eq!(settled.package, "zlib-devel");
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
        // A file's header names the source package for its own release:
        // nearer than the binary package's name when another is wanted.
        let source = place("zlib-1.2.11-40.el9.src", None, false).unwrap();
        let mut header = Header::new(placed.reference.build().unwrap().clone());
        header.source = source.reference.build().cloned();
        header.vendor = Some("CentOS".to_string());
        let placed = Placed {
            header: Some(header),
            ..placed
        };
        let settled = ok(settle(&placed, Some("c10s"), &released(), None, &QUIET));
        assert_eq!(settled.package, "zlib");
        assert!(settled.assumed);
        // A file names no package, and neither does a Provide.
        let placed = place("/usr/bin/python3", None, false).unwrap();
        let e = settle(&placed, None, &released(), None, &QUIET).unwrap_err();
        assert!(
            e.starts_with(
                "cannot tell which package ships /usr/bin/python3: fedrq is not installed; \
                 install fedrq"
            ),
            "{e}"
        );
        let placed = place("pkgconfig(zlib)", None, false).unwrap();
        let e = settle(&placed, None, &released(), None, &QUIET).unwrap_err();
        assert!(
            e.starts_with("cannot tell which package pkgconfig(zlib) comes from"),
            "{e}"
        );
    }

    #[test]
    fn a_branch_that_is_no_release_yet_is_not_asked() {
        let repositories = Arc::new(Repositories::stream());
        let lookup: Arc<dyn Lookup> = repositories.clone();
        let placed = place("zlib-ng", None, false).unwrap();
        let settled = ok(settle(
            &placed,
            Some("c11s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert!(repositories.asked().is_empty());
        assert_eq!(settled.package, "zlib-ng");
        assert_eq!(settled.branch.as_deref(), Some("c11s"));
        assert_eq!(
            settled.said,
            ["Taking zlib-ng as a source package's name: c11s is not a release yet."]
        );
        let placed = place("/usr/bin/python3", None, false).unwrap();
        let e = settle(&placed, Some("c11s"), &released(), Some(&lookup), &QUIET).unwrap_err();
        assert!(e.contains("c11s is not a release yet"), "{e}");
        // One past its end of life is left to the branch check, which
        // says so.
        let placed = place("zlib", None, false).unwrap();
        let settled = ok(settle(
            &placed,
            Some("c8s"),
            &released(),
            Some(&lookup),
            &QUIET,
        ));
        assert_eq!(settled.branch.as_deref(), Some("c8s"));
        assert!(settled.said.is_empty());
        assert!(repositories.asked().is_empty());
    }

    #[test]
    fn a_build_for_a_release_past_its_end_of_life_is_refused() {
        let placed = place("zlib-1.2.11-25.el8.x86_64", None, false).unwrap();
        let e = settle(&placed, None, &released(), None, &QUIET).unwrap_err();
        assert_eq!(
            e,
            "zlib-1.2.11-25.el8.x86_64 is built for EL 8, and c8s has reached its end of \
             life and takes no contributions"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_branch_flag_against_the_build_s_release_is_confirmed() {
        let typed = "zlib-devel-1.2.11-40.el9.x86_64";
        // At a terminal the release is offered, and Enter takes it.
        let answers = Answers::new(&[""]);
        let settled = ok(resolved(typed, Some("c10s"), &ASKING));
        assert_eq!(answers.asked(), ["Use c9s instead? [Y/n]: "]);
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
        assert_eq!(settled.package, "zlib");
        drop(answers);
        // Declined, the flag stands.
        let answers = Answers::new(&["n"]);
        let settled = ok(resolved(typed, Some("c10s"), &ASKING));
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        assert_eq!(settled.package, "zlib-ng");
        drop(answers);
        // With nobody to ask, and under --yes, the flag is kept.
        let settled = ok(resolved(typed, Some("c10s"), &QUIET));
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        let yes = How {
            yes: true,
            ..ASKING
        };
        let answers = Answers::new(&[]);
        let settled = ok(resolved(typed, Some("c10s"), &yes));
        assert_eq!(settled.branch.as_deref(), Some("c10s"));
        assert!(answers.asked().is_empty());
        // A flag that agrees is nothing to confirm.
        let settled = ok(resolved(typed, Some("c9s"), &ASKING));
        assert_eq!(settled.branch.as_deref(), Some("c9s"));
    }

    #[test]
    fn lists_read_as_a_sentence_writes_them() {
        let items: Vec<String> = ["c10s", "c9s", "c8s"].map(str::to_string).to_vec();
        assert_eq!(and(&items[..0]), "");
        assert_eq!(and(&items[..1]), "c10s");
        assert_eq!(and(&items[..2]), "c10s and c9s");
        assert_eq!(and(&items), "c10s, c9s and c8s");
        assert_eq!(or(&items[..2]), "c10s or c9s");
        assert_eq!(epel_name("c9s"), "EPEL 9");
        assert_eq!(epel_name("rawhide"), "EPEL for rawhide");
    }
}
