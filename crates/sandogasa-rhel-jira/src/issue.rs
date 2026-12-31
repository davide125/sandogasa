// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Finding or drafting the RHEL issue a CentOS Stream change needs.
//!
//! CentOS Stream's merge request template asks for an approved Jira
//! issue, named in the description, and Red Hat wants one issue per
//! branch, so the issue comes before the merge request. What a tool
//! filing one needs is here: the affected version Red Hat expects for a
//! RHEL major ([`affected_version`]); the search for issues already
//! open, per CVE when there are any, sorted by that major ([`Search`],
//! [`search`], [`render_search`]); what finding none can mean, since
//! Product Security's trackers are restricted and Red Hat's security
//! data says whether one is likely ([`rhel_state`],
//! [`empty_search_notes`]); what the sources say about a CVE
//! ([`cves_facts`]); and the summary, priority and description made
//! from that ([`summary_for`], [`settle_priority`],
//! [`compose_description`]).
//!
//! Red Hat's Jira cannot be edited once an issue is filed, only
//! commented on, so [`render_draft`] shows a draft exactly as it would
//! be filed, for the caller to show before it files anything, and
//! [`filing_failure`] says of a filing that failed whether the issue
//! may exist all the same, with where to look before filing again.
//! Which package, release and CVEs, logging in, and the filing itself
//! stay with the caller: the release is given as its RHEL major, which
//! the caller reads from the branch (`sandogasa_cbs::stream_major`).
//!
//! The types a caller fills in ([`Search`], [`SummaryParts`],
//! [`CveBlock`], [`CveLookup`]) are made with their `new` and then set
//! field by field, so one more field is not a breaking change.

use sandogasa_cve::severity::{Level, Rating};
use sandogasa_cve::sources::Endpoints;
use sandogasa_jira::{CreateError, Issue, JiraClient, NewIssue};

/// The Jira project CentOS Stream changes are filed in.
pub const PROJECT: &str = "RHEL";

/// The longest summary Jira takes, in characters.
pub const SUMMARY_MAX: usize = 255;

/// NVD's client, with its answers and its pace: one per run, so the pace
/// holds across every CVE the run asks about.
pub type Nvd = sandogasa_cve::NvdCache<sandogasa_nvd::models::CveResponse>;

/// A yes/no question put to the person at the terminal, answering
/// whether they said yes: how [`settle_priority`] asks, so the caller
/// chooses the prompt and a test can answer for it.
pub type Confirm<'a> = &'a dyn Fn(&str) -> std::io::Result<bool>;

/// Where Red Hat's security data puts one package in one RHEL major.
/// It prints as Red Hat's word for it: `Fixed (RHSA-2026:1234)`,
/// `Affected`.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum RhelState {
    /// Fixed, by this advisory.
    Fixed(String),
    /// Not fixed yet, as Red Hat words it: `Affected`, `Fix deferred`,
    /// `Will not fix`, `Not affected`, `Out of support scope`, …
    Listed(String),
}

impl RhelState {
    /// Whether Red Hat means to fix it, and so has probably filed a
    /// tracker for it.
    pub fn pending(&self) -> bool {
        matches!(self, RhelState::Listed(s)
            if matches!(s.as_str(), "Affected" | "Fix deferred" | "Under investigation"))
    }

    /// Whether Red Hat assesses the CVE as not applicable to the
    /// release: the code is not built or not reachable there, or the
    /// platform it needs is not one RHEL runs on. The fix may still be
    /// worth carrying for uses Red Hat does not consider, but it is a
    /// harder case to make, so it does not set the issue's priority.
    pub fn not_applicable(&self) -> bool {
        matches!(self, RhelState::Listed(s) if s == "Not affected")
    }
}

/// One CVE's part of an issue's description.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct CveBlock<'a> {
    pub cve: &'a str,
    /// Every source's rating, the one to trust first.
    pub ratings: &'a [Rating],
    /// NVD's description, or cve.org's when NVD has none.
    pub description: Option<&'a str>,
    /// The RHEL major Red Hat assesses the CVE as not applicable to.
    pub not_applicable_in: Option<u32>,
}

impl<'a> CveBlock<'a> {
    /// `cve` with its `ratings`, not described, and applicable.
    pub fn new(cve: &'a str, ratings: &'a [Rating]) -> Self {
        CveBlock {
            cve,
            ratings,
            description: None,
            not_applicable_in: None,
        }
    }
}

/// One search for a package's open issues, and what its report says of
/// the tool that made it.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Search<'a> {
    /// The component searched: the source package.
    pub package: &'a str,
    /// The RHEL major the change is for, which what is found is sorted
    /// by.
    pub major: u32,
    /// Whether the search is made as an account. An anonymous one gets
    /// a note on what it cannot see.
    pub logged_in: bool,
    /// The command that sets up Jira credentials, as the caller's tool
    /// names it, for that note.
    pub set_up: Option<&'a str>,
    /// The Jira the issues found are linked on.
    pub site: &'a str,
}

impl<'a> Search<'a> {
    /// A search for `package` in RHEL `major`, made anonymously on Red
    /// Hat's Jira ([`sandogasa_jira::SITE`]).
    pub fn new(package: &'a str, major: u32) -> Self {
        Search {
            package,
            major,
            logged_in: false,
            set_up: None,
            site: sandogasa_jira::SITE,
        }
    }
}

/// What [`summary_for`] makes an issue's summary from.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SummaryParts<'a> {
    /// The package the issue is about.
    pub package: &'a str,
    /// A `--summary`, which is taken as it is.
    pub explicit: Option<&'a str>,
    /// The issue asks for an enhancement.
    pub rfe: bool,
    /// A title to make the summary from: a merge request's, say.
    pub title: Option<&'a str>,
    /// The CVEs the issue is for.
    pub cves: &'a [&'a str],
    /// The one CVE's own title ([`cve_summary`]), for when there is no
    /// `title`.
    pub cve_title: Option<&'a str>,
}

impl<'a> SummaryParts<'a> {
    /// A summary for `package`, with nothing yet to make it from.
    pub fn new(package: &'a str) -> Self {
        SummaryParts {
            package,
            explicit: None,
            rfe: false,
            title: None,
            cves: &[],
            cve_title: None,
        }
    }
}

/// What the search found for one CVE, or for the package when the
/// change names none.
#[derive(Debug)]
#[non_exhaustive]
pub struct Lookup {
    pub cve: Option<String>,
    /// Open issues for the branch's RHEL major.
    pub here: Vec<Issue>,
    /// Open issues for other releases only.
    pub elsewhere: Vec<Issue>,
}

impl Lookup {
    /// The issues one search `found`, sorted by whether they name an
    /// affected version of RHEL `major`.
    pub fn new(cve: Option<String>, found: Vec<Issue>, major: u32) -> Self {
        let (here, elsewhere) = found.into_iter().partition(|i| for_major(i, major));
        Lookup {
            cve,
            here,
            elsewhere,
        }
    }
}

/// What the sources say about a CVE.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct CveFacts {
    /// Every severity rating, Red Hat's first.
    pub ratings: Vec<Rating>,
    /// NVD's description, or cve.org's when NVD has none.
    pub description: Option<String>,
    /// The title the CVE's CNA gave it on cve.org.
    pub title: Option<String>,
    /// Red Hat's security data, as JSON.
    pub redhat: Option<String>,
    /// GitHub's advisories for it, as JSON.
    pub ghsa: Option<String>,
    /// cve.org lists it as rejected: its CNA withdrew the id.
    pub rejected: bool,
    /// Some source answered at all; none did when they could not be
    /// reached, which says nothing about the id.
    pub answered: bool,
}

/// How [`cves_facts`] asks the sources, for the tool asking. It prints
/// (`{:?}`) without its GitHub token.
#[derive(Clone)]
#[non_exhaustive]
pub struct CveLookup {
    /// The tool's name: Red Hat's, cve.org's and GitHub's answers are
    /// kept under its cache directory (`~/.cache/<tool>/advisories`).
    pub tool: String,
    /// The User-Agent the requests carry, `<tool>/<version>`.
    pub user_agent: String,
    /// Where the sources are asked, when not at each service's own
    /// address: a test's server. NVD is not asked here: [`cves_facts`]
    /// asks it through the [`Nvd`] client it is given, at the address
    /// that client was made with, and reads no [`Endpoints::nvd`].
    pub endpoints: Endpoints,
    /// A GitHub token, which lifts the rate limit of its advisory API.
    pub github_token: Option<String>,
    /// Say what is being asked even for a single CVE.
    pub verbose: bool,
}

impl CveLookup {
    /// The sources at their own addresses, asked without a GitHub
    /// token and without saying so for a single CVE.
    pub fn new(tool: impl Into<String>, user_agent: impl Into<String>) -> Self {
        CveLookup {
            tool: tool.into(),
            user_agent: user_agent.into(),
            endpoints: Endpoints::default(),
            github_token: None,
            verbose: false,
        }
    }

    /// Ask the sources at `endpoints`.
    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// Ask GitHub with `token`, when there is one.
    pub fn with_github_token(mut self, token: Option<String>) -> Self {
        self.github_token = token;
        self
    }

    /// Say what is being asked even for a single CVE.
    pub fn verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }
}

/// The Jira priority for a severity: one step per level, Blocker left
/// to Red Hat. Red Hat's `Important` is `High`, so it maps to Major.
pub fn priority_for(level: Level) -> &'static str {
    match level {
        Level::Critical => "Critical",
        Level::High => "Major",
        Level::Medium => "Normal",
        Level::Low => "Minor",
    }
}

/// The affected version an issue for RHEL `major` names, and is
/// searched by: that major's CentOS Stream version, or `rhel-8.10` for
/// 8, whose last minor stands in for it. One, because RHEL takes one: since
/// 2026-10 its "single-value policy" allows a single affected version,
/// Red Hat's bot trims issues listing more, and which of them survives
/// is not predictable (RHEL-123605 and RHEL-123606 kept a RHEL minor
/// beside CentOS Stream). Red Hat sets the RHEL versions itself.
pub fn affected_version(major: u32) -> String {
    match major {
        8 => "rhel-8.10".to_string(),
        n => format!("CentOS Stream {n}"),
    }
}

/// Where Red Hat's security data (`json`, from
/// [`sandogasa_cve::severity::redhat_url`]) puts `package` in RHEL
/// `major`: fixed by an advisory for the major itself (not an EUS or
/// other minor stream), else its `package_state`. `None` when Red Hat
/// says nothing about the package there.
pub fn rhel_state(json: &str, package: &str, major: u32) -> Option<RhelState> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let product = format!("Red Hat Enterprise Linux {major}");
    let is_build_of = |nevr: &str| {
        nevr.strip_prefix(package)
            .and_then(|r| r.strip_prefix('-'))
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
    };
    let fixed = v["affected_release"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| {
            a["product_name"].as_str() == Some(product.as_str())
                && a["package"].as_str().is_some_and(is_build_of)
        });
    if let Some(a) = fixed {
        let advisory = a["advisory"].as_str().unwrap_or("an advisory");
        return Some(RhelState::Fixed(advisory.to_string()));
    }
    v["package_state"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| {
            p["product_name"].as_str() == Some(product.as_str())
                && p["package_name"].as_str() == Some(package)
        })
        .and_then(|p| p["fix_state"].as_str())
        .map(|s| RhelState::Listed(s.to_string()))
}

/// What finding no issue for a CVE can and cannot mean, one note per
/// CVE in `states` (each with where Red Hat puts the package in the
/// RHEL major searched), after a note on searching anonymously. Product
/// Security's CVE trackers are restricted, hidden from anonymous
/// searches and from ordinary community accounts alike, so finding
/// nothing does not mean nothing was filed; Red Hat's security data
/// says whether a tracker is likely.
pub fn empty_search_notes(what: &Search<'_>, states: &[(&str, Option<&RhelState>)]) -> Vec<String> {
    let (package, major) = (what.package, what.major);
    let mut notes = Vec::new();
    if !what.logged_in {
        let set_up = match what.set_up {
            Some(command) => format!(" ({command})"),
            None => String::new(),
        };
        notes.push(format!(
            "Searched anonymously: configure Jira credentials{set_up} \
             to see issues only logged-in accounts can"
        ));
    }
    for (cve, state) in states {
        notes.push(match state {
            Some(s @ RhelState::Listed(word)) if s.pending() => format!(
                "Red Hat lists RHEL {major} as {word} by {cve}, so Product Security has \
                 probably filed a tracker, restricted and so unlikely to show here. \
                 Filing may duplicate it, which Red Hat will link; name {cve} in the \
                 merge request so the two can be matched"
            ),
            Some(s @ RhelState::Listed(_)) if s.not_applicable() => format!(
                "Red Hat assesses {cve} as not applicable to RHEL {major} (Not affected), \
                 so it does not count toward the priority"
            ),
            Some(RhelState::Listed(word)) => {
                format!("Red Hat lists RHEL {major} as {word} for {cve}")
            }
            Some(RhelState::Fixed(advisory)) => format!(
                "Red Hat fixed {cve} in RHEL {major} with {advisory}: check whether \
                 CentOS Stream already has the fix"
            ),
            None => format!(
                "Red Hat's security data says nothing of {package} in RHEL {major} \
                 for {cve}"
            ),
        });
    }
    notes
}

/// The open issues for the package searched (`what`): one search per
/// CVE in `cves`, or one for the package when there are none. An issue
/// may exist already: Product Security files its own for many CVEs, one
/// per CVE and release, and a duplicate is closed as one, so each CVE
/// is searched on its own and its issues sorted by whether they are for
/// the RHEL major searched. `on_query` hears each search's JQL before
/// it is sent, for a caller that names its requests. An error is the
/// client's own, as [`JiraClient::search`] returns it.
pub async fn search(
    client: &JiraClient,
    what: &Search<'_>,
    cves: &[String],
    mut on_query: impl FnMut(&str),
) -> Result<Vec<Lookup>, reqwest::Error> {
    let (package, major) = (what.package, what.major);
    let queries: Vec<Option<&str>> = if cves.is_empty() {
        vec![None]
    } else {
        cves.iter().map(|c| Some(c.as_str())).collect()
    };
    let mut lookups = Vec::with_capacity(queries.len());
    for cve in queries {
        let jql = search_jql(package, cve);
        on_query(&jql);
        let found = client
            .search(&jql, &["summary", "status", "versions", "priority"], 20)
            .await?;
        lookups.push(Lookup::new(cve.map(str::to_string), found, major));
    }
    Ok(lookups)
}

/// The issue keys found for the branch's release, each once, in order:
/// the `Resolves:` lines the merge request needs before anything is filed. Only a
/// search by CVE finds one: without a CVE there is nothing to match an
/// issue on, and an open issue for the package may be about anything
/// (see [`render_search`]).
pub fn found_keys(lookups: &[Lookup]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for i in lookups
        .iter()
        .filter(|l| l.cve.is_some())
        .flat_map(|l| &l.here)
    {
        if !keys.contains(&i.key) {
            keys.push(i.key.clone());
        }
    }
    keys
}

/// What the searches found: for each CVE (or the package, when the
/// change names none), the open issues on the release (`branch`, as
/// the report names it) or that there are none, then those open for
/// other releases only, then what an empty search may be missing
/// (`notes`). The issues are linked on the Jira searched (`what`).
pub fn render_search(
    what: &Search<'_>,
    branch: &str,
    lookups: &[Lookup],
    notes: &[String],
) -> String {
    let (package, site) = (what.package, what.site);
    let who = if what.logged_in {
        "searched as this account"
    } else {
        "searched anonymously"
    };
    let mut o = format!("Open {PROJECT} issues for {package} on {branch} ({who}):\n");
    for l in lookups {
        let label = match l.cve.as_deref() {
            Some(c) => format!("{c}: "),
            None if l.here.is_empty() => String::new(),
            None => "possibly related: ".to_string(),
        };
        if l.here.is_empty() {
            o.push_str(&format!("  {label}none visible\n"));
        }
        for i in &l.here {
            o.push_str(&format!("  {label}{}", issue_line(i, site)));
        }
    }
    let mut shown: Vec<&str> = lookups
        .iter()
        .flat_map(|l| &l.here)
        .map(|i| i.key.as_str())
        .collect();
    let mut elsewhere = String::new();
    for i in lookups.iter().flat_map(|l| &l.elsewhere) {
        if !shown.contains(&i.key.as_str()) {
            shown.push(&i.key);
            elsewhere.push_str(&format!("  {}", issue_line(i, site)));
        }
    }
    if !elsewhere.is_empty() {
        o.push_str("Open for other releases only:\n");
        o.push_str(&elsewhere);
    }
    for n in notes {
        o.push_str(&format!("note: {n}\n"));
    }
    o.push('\n');
    o
}

/// The submitter's text with the upstream links the fix comes from
/// after it, as a list, so a reader can check the fix against its
/// source. `None` when there is neither.
pub fn with_upstream(text: Option<&str>, upstream: &[String]) -> Option<String> {
    let text = text.map(unpadded).filter(|t| !t.is_empty());
    if upstream.is_empty() {
        return text.map(str::to_string);
    }
    let links: Vec<String> = upstream.iter().map(|u| format!("- {u}")).collect();
    let block = format!("Upstream:\n{}", links.join("\n"));
    Some(match text {
        Some(t) => format!("{t}\n\n{block}"),
        None => block,
    })
}

/// The issue's description: the submitter's own text first, then for
/// each CVE its severity by every source that rated it, its description
/// and NVD link, then the merge request.
pub fn compose_description(text: Option<&str>, cves: &[CveBlock], mr_url: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = text.map(unpadded).filter(|t| !t.is_empty()) {
        parts.push(t.to_string());
    }
    let several = cves.len() > 1;
    for c in cves {
        let mut block = Vec::new();
        if several {
            block.push(format!("{}:", c.cve));
        }
        if let Some((first, rest)) = c.ratings.split_first() {
            block.push(format!("Severity: {} ({first})", first.level.as_str()));
            if !rest.is_empty() {
                let others: Vec<String> = rest.iter().map(Rating::to_string).collect();
                block.push(format!("Also rated: {}", others.join("; ")));
            }
        }
        if let Some(major) = c.not_applicable_in {
            block.push(format!(
                "Red Hat's assessment: not applicable to RHEL {major} (Not affected), {}",
                redhat_cve_page(c.cve)
            ));
        }
        if let Some(d) = c.description {
            block.push(String::new());
            block.push(d.trim().to_string());
        }
        block.push(String::new());
        block.push(format!("https://nvd.nist.gov/vuln/detail/{}", c.cve));
        parts.push(block.join("\n"));
    }
    if let Some(url) = mr_url {
        parts.push(format!("Merge request: {url}"));
    }
    parts.join("\n\n")
}

/// The CVE whose most trusted rating is the most severe, with that
/// rating: what a draft covering several CVEs takes its priority from.
/// On a tie, the first.
pub fn strongest<'a>(cves: &[(&'a str, &'a [Rating])]) -> Option<(&'a str, &'a Rating)> {
    let mut best: Option<(&str, &Rating)> = None;
    for (cve, ratings) in cves {
        if let Some(r) = ratings.first()
            && best.is_none_or(|(_, b)| r.level > b.level)
        {
            best = Some((cve, r));
        }
    }
    best
}

/// The priority to file with, and why, following the workspace rule:
/// the severity (of `strongest`, the most severe CVE's most trusted
/// rating) fills it when no flag does; a flag that disagrees is
/// confirmed through `confirm`, a yes/no question at a terminal whose
/// "no" takes the severity's, and kept with a note when there is nobody
/// to ask (`None`). The only error is the question's own.
pub fn settle_priority(
    flag: Option<&str>,
    strongest: Option<(&str, &Rating)>,
    confirm: Option<Confirm<'_>>,
) -> std::io::Result<(Option<String>, Option<String>)> {
    let derived = strongest.map(|(cve, r)| {
        (
            priority_for(r.level),
            format!("{} rates {cve} {}", r.source, r.detail),
        )
    });
    match (flag, derived) {
        (None, Some((p, why))) => Ok((Some(p.to_string()), Some(why))),
        (None, None) => Ok((None, None)),
        (Some(f), None) => Ok((Some(f.to_string()), Some("as given".to_string()))),
        (Some(f), Some((p, _))) if f == p => {
            Ok((Some(f.to_string()), Some("as given".to_string())))
        }
        (Some(f), Some((p, why))) => {
            let mismatch = format!("{why}, which maps to {p}");
            let Some(confirm) = confirm else {
                eprintln!("note: {mismatch}; filing as {f}, as given");
                return Ok((Some(f.to_string()), Some(format!("as given; {mismatch}"))));
            };
            eprintln!("\n{mismatch}.");
            let keep = confirm(&format!("File as {f} anyway?"))?;
            if keep {
                Ok((Some(f.to_string()), Some(format!("as given; {mismatch}"))))
            } else {
                Ok((Some(p.to_string()), Some(why)))
            }
        }
    }
}

/// The priority note, saying which CVEs were not counted because Red
/// Hat assesses them as not applicable to RHEL `major`.
pub fn with_not_counted(
    note: Option<String>,
    not_applicable: &[&str],
    major: u32,
) -> Option<String> {
    if not_applicable.is_empty() {
        return note;
    }
    let skipped = format!(
        "not counted: {}, not applicable to RHEL {major} per Red Hat",
        not_applicable.join(", ")
    );
    Some(match note {
        Some(n) => format!("{n}; {skipped}"),
        None => skipped,
    })
}

/// A summary made from a title, a merge request's say: the CVE in front when the title
/// does not name it, `RFE: ` for an enhancement.
pub fn derived_summary(title: &str, cve: Option<&str>, rfe: bool) -> String {
    let mut s = match cve {
        Some(cve) if !title.to_ascii_uppercase().contains(cve) => format!("{cve}: {title}"),
        _ => title.to_string(),
    };
    if rfe && !s.to_ascii_uppercase().starts_with("RFE:") {
        s = format!("RFE: {s}");
    }
    s
}

/// The summary: the explicit one, a `--summary`; else, for one CVE or
/// none, the title (a merge request's, say) with the CVE in front when
/// it does not name it, or the CVE's own title ([`cve_summary`]); for
/// several, the title as it is, since no one CVE's title names a change
/// fixing them all. `RFE: ` goes in front for an enhancement, as Red
/// Hat's RFEs read. An explicit summary is never rewritten; one for an
/// enhancement without the prefix gets a note. A made summary over the
/// [`SUMMARY_MAX`] characters Jira takes is fitted to it: the package
/// and the CVE alone, else cut short with an ellipsis. `None` when
/// there is nothing to call the issue.
pub fn summary_for(parts: &SummaryParts<'_>) -> Option<String> {
    let rfe = parts.rfe;
    let has_rfe = |s: &str| s.to_ascii_uppercase().starts_with("RFE:");
    if let Some(s) = parts.explicit {
        if rfe && !has_rfe(s) {
            eprintln!("note: Red Hat's enhancement requests start \"RFE: \"; --summary does not");
        }
        return Some(s.to_string());
    }
    match parts.cves {
        [] | [_] => {
            let title = parts.title.or(parts.cve_title)?;
            let cve = parts.cves.first().copied();
            let package = parts.package;
            let short = cve.map(|c| derived_summary(&format!("{package}: {c}"), None, rfe));
            Some(fitted(derived_summary(title, cve, rfe), short))
        }
        _ => Some(fitted(derived_summary(parts.title?, None, rfe), None)),
    }
}

/// What names an issue for the one CVE it fixes, as Red Hat's bug for
/// it reads (`<package>: <what> (<CVE>)`): the CVE's title, which is
/// Red Hat's name for its bug, else the summary of GitHub's first
/// advisory, else the title its CNA gave it on cve.org; or, when no
/// source titles it, the first sentence of its description, with a
/// note saying so, since a summary made that way is the tool's wording
/// and cannot be changed once the issue is filed. Neither when no
/// source describes the CVE either.
pub fn cve_summary(package: &str, cve: &str, facts: &CveFacts) -> (Option<String>, Option<String>) {
    if let Some(title) = cve_title(
        package,
        cve,
        facts.redhat.as_deref(),
        facts.ghsa.as_deref(),
        facts.title.as_deref(),
    ) {
        return (Some(title), None);
    }
    let Some(title) = facts
        .description
        .as_deref()
        .and_then(|d| described_title(package, cve, d))
    else {
        return (None, None);
    };
    let how = if title == format!("{package}: {cve}") {
        "the summary only names it"
    } else {
        "the summary is the first sentence of its description"
    };
    let note = format!(
        "nothing titles {cve}, so {how}; it cannot be changed once filed: pass --summary \
         to word it"
    );
    (Some(title), Some(note))
}

/// Each of `cves`' severity ratings, its description (NVD's, or
/// cve.org's when NVD has no record of it yet or does not answer), and
/// Red Hat's security data on it, in the order given.
///
/// One NVD client asks about the CVEs in turn, so NVD's pace holds
/// across them, while Red Hat, cve.org and GitHub are asked about
/// four CVEs at a time. Each source is asked once per CVE: a
/// failed answer is not kept, so asking again for the description
/// would ask again, and NVD at its pace. `how` says for which tool, and
/// where, the sources are asked, except NVD, which is asked through
/// `nvd` at the address that client was made with: a test that points
/// `how.endpoints` at its server points `nvd` there too
/// (`sandogasa_cve::NvdCache::with`), or it reaches the real NVD.
pub async fn cves_facts(cves: &[&str], nvd: &mut Nvd, how: &CveLookup) -> Vec<CveFacts> {
    if cves.is_empty() {
        return Vec::new();
    }
    // NVD's pace makes several CVEs slow enough to notice.
    if how.verbose || cves.len() > 1 {
        eprintln!(
            "Rating {} by Red Hat, NVD, cve.org and GitHub (NVD answers one \
             request per 6 s)...",
            cves.join(", ")
        );
    }
    let http = match sandogasa_cli::http::builder(&how.user_agent).build() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("warning: no HTTP client for the severity lookup ({e})");
            return cves.iter().map(|_| CveFacts::default()).collect();
        }
    };
    // `Sources` is not `Send`, so its tasks run on a LocalSet: one
    // thread, but the work is waiting on the network, so the requests
    // in flight together are what matters.
    let local = tokio::task::LocalSet::new();
    let answers = local
        .run_until(async {
            let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(CVE_JOBS));
            let tasks: Vec<_> = cves
                .iter()
                .map(|cve| {
                    let (http, how, permits, cve) =
                        (http.clone(), how.clone(), permits.clone(), cve.to_string());
                    tokio::task::spawn_local(async move {
                        let _permit = permits.acquire_owned().await;
                        other_sources(&http, &how, &cve).await
                    })
                })
                .collect();
            // NVD in turn, at its pace, while the others are asked.
            let nvd_asked = async {
                for cve in cves {
                    nvd.get(cve, |r| r).await;
                }
            };
            let others = async {
                let mut answers = Vec::with_capacity(tasks.len());
                for (cve, task) in cves.iter().zip(tasks) {
                    answers.push(task.await.unwrap_or_else(|e| {
                        eprintln!("warning: asking about {cve} failed ({e})");
                        (None, None, None)
                    }));
                }
                answers
            };
            tokio::join!(nvd_asked, others).1
        })
        .await;
    cves.iter()
        .zip(answers)
        .map(|(cve, (redhat, record, ghsa))| facts_from(redhat, nvd.cached(cve), record, ghsa))
        .collect()
}

/// What the create metadata says is wrong with the draft: a required
/// field it does not set, a version the project does not offer. Empty
/// when nothing is, or when the metadata cannot be read (it needs Jira
/// credentials), which is said instead, naming `set_up`, the command that
/// configures them in the caller's tool.
pub async fn check_against_metadata(
    client: &JiraClient,
    issue: &NewIssue,
    set_up: &str,
) -> Vec<String> {
    let project = &issue.project;
    let fields = match client.create_metadata(project, &issue.issue_type).await {
        Ok(Some(f)) => f,
        Ok(None) => {
            return vec![format!(
                "{project} offers no {} issue type",
                issue.issue_type
            )];
        }
        Err(_) => {
            return vec![format!(
                "not checked against Jira's required fields (needs Jira credentials: \
                 {set_up})"
            )];
        }
    };
    let set = [
        "project",
        "issuetype",
        "summary",
        "description",
        "components",
        "versions",
        "priority",
        "reporter",
    ];
    let mut out: Vec<String> = fields
        .iter()
        .filter(|f| f.required && !f.has_default_value && !set.contains(&f.field_id.as_str()))
        .map(|f| format!("Jira also requires {} ({})", f.name, f.field_id))
        .collect();
    if let Some(v) = fields.iter().find(|f| f.field_id == "versions")
        && !v.allowed_values.is_empty()
    {
        out.extend(
            issue
                .versions
                .iter()
                .filter(|name| !v.allowed_values.contains(name))
                .map(|name| format!("{project} does not offer the version {name}")),
        );
    }
    out
}

/// The draft exactly as it would be filed, field by field.
pub fn render_draft(issue: &NewIssue, priority_note: Option<&str>) -> String {
    let mut o = String::new();
    o.push_str(&format!("  project:     {}\n", issue.project));
    o.push_str(&format!("  type:        {}\n", issue.issue_type));
    o.push_str(&format!("  summary:     {}\n", issue.summary));
    o.push_str(&format!("  component:   {}\n", issue.components.join(", ")));
    o.push_str(&format!("  versions:    {}\n", issue.versions.join(", ")));
    match (&issue.priority, priority_note) {
        (Some(p), Some(n)) => o.push_str(&format!("  priority:    {p} ({n})\n")),
        (Some(p), None) => o.push_str(&format!("  priority:    {p}\n")),
        (None, Some(n)) => o.push_str(&format!("  priority:    (Jira's default; {n})\n")),
        (None, None) => o.push_str("  priority:    (Jira's default)\n"),
    }
    o.push_str("  description:\n");
    for line in issue.description.lines() {
        if line.is_empty() {
            o.push('\n');
        } else {
            o.push_str(&format!("    {line}\n"));
        }
    }
    o
}

/// The page listing the issues the person logged in reported in the
/// RHEL project over the last day, newest first: where to look for an
/// issue whose filing got no clear answer, before filing it again.
pub fn recent_link() -> String {
    format!(
        "{}/issues/?jql=project%20%3D%20{PROJECT}%20AND%20reporter%20%3D%20currentUser()\
         %20AND%20created%20%3E%3D%20-1d%20ORDER%20BY%20created%20DESC",
        sandogasa_jira::SITE
    )
}

/// What to say of a filing that failed with `error`: the error, then
/// whether the issue was certainly not filed, may have been, or was. An
/// issue cannot be taken back, so when it may exist the text gives
/// [`recent_link`] to look at before filing again. The request is sent
/// once ([`JiraClient::try_create_issue`]), and nothing here sends it
/// again. The text does not count on the draft having been shown, as a
/// run that answers in JSON shows none.
///
/// Every line ends with a newline, for a caller to add its own after:
/// how to file by hand, or what to do with the issue once found.
pub fn filing_failure(error: &CreateError) -> String {
    if !error.may_have_filed() {
        return format!("{error}\nThe draft was not filed.\n");
    }
    let state = match error {
        CreateError::Filed(_) => "The issue was filed, and its key could not be read.",
        _ => {
            "The request was sent, and whether the issue was filed is not known: it may \
             have been."
        }
    };
    format!(
        "{error}\n{state}\nLook for it before filing it again, as an issue cannot be taken \
         back:\n    {}\n",
        recent_link()
    )
}

impl std::fmt::Display for RhelState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RhelState::Fixed(advisory) => write!(f, "Fixed ({advisory})"),
            RhelState::Listed(word) => f.write_str(word),
        }
    }
}

/// Written out so that the GitHub token is never printed: only whether
/// there is one.
impl std::fmt::Debug for CveLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let token = self.github_token.as_ref().map(|_| "<hidden>");
        f.debug_struct("CveLookup")
            .field("tool", &self.tool)
            .field("user_agent", &self.user_agent)
            .field("endpoints", &self.endpoints)
            .field("github_token", &token)
            .field("verbose", &self.verbose)
            .finish()
    }
}

/// How many CVEs are asked about Red Hat's, cve.org's and GitHub's
/// sources at once.
const CVE_JOBS: usize = 4;

/// The JQL that finds open issues for `package`, about `cve` when there
/// is one, on any release: Product Security's trackers name RHEL
/// versions (`rhel-9.6`), not CentOS Stream's, so the release is sorted
/// out afterwards by [`for_major`] rather than filtered on here.
fn search_jql(package: &str, cve: Option<&str>) -> String {
    let mut jql =
        format!("project = {PROJECT} AND component = \"{package}\" AND statusCategory != Done");
    if let Some(cve) = cve {
        jql.push_str(&format!(" AND text ~ \"{cve}\""));
    }
    jql.push_str(" ORDER BY created DESC");
    jql
}

/// The RHEL major an affected version is for: `CentOS Stream 9`,
/// `rhel-9.6` and `rhel-9.6.z` are all 9.
fn version_major(name: &str) -> Option<u32> {
    let rest = name
        .strip_prefix("CentOS Stream ")
        .or_else(|| name.strip_prefix("rhel-"))?;
    rest.split('.').next()?.parse().ok()
}

/// Whether `issue` names an affected version of RHEL `major`, CentOS
/// Stream's or a minor's.
fn for_major(issue: &Issue, major: u32) -> bool {
    issue
        .fields
        .versions
        .iter()
        .any(|v| version_major(&v.name) == Some(major))
}

/// Red Hat's public page for a CVE.
fn redhat_cve_page(cve: &str) -> String {
    format!(
        "https://access.redhat.com/security/cve/{}",
        cve.to_ascii_lowercase()
    )
}

/// `summary` as Jira takes it, at most [`SUMMARY_MAX`] characters: as it
/// is when it fits, else `short` (the package and the CVE alone), else
/// cut short with an ellipsis.
fn fitted(summary: String, short: Option<String>) -> String {
    if summary.chars().count() <= SUMMARY_MAX {
        return summary;
    }
    match short {
        Some(short) if short.chars().count() <= SUMMARY_MAX => short,
        _ => {
            let mut cut: String = summary.chars().take(SUMMARY_MAX - 1).collect();
            cut.push('…');
            cut
        }
    }
}

/// `<package>: <what> (<CVE>)`, the shape of a summary naming a CVE:
/// the package said once however often `what` opens with it
/// (`rsync: rsync: Denial of Service …`), and the CVE added only when
/// `what` does not name it. `None` when nothing is left of `what`.
fn titled(package: &str, cve: &str, what: &str) -> Option<String> {
    let prefix = format!("{}: ", package.to_ascii_lowercase());
    let mut what = what.trim();
    while what.to_ascii_lowercase().starts_with(&prefix) {
        what = what[prefix.len()..].trim_start();
    }
    if what.is_empty() {
        return None;
    }
    let mut title = format!("{package}: {what}");
    if !title.to_ascii_uppercase().contains(cve) {
        title.push_str(&format!(" ({cve})"));
    }
    Some(title)
}

/// A CVE's title for an issue summary, as Red Hat's bug for it reads:
/// `<package>: <what>  (<CVE>)`. Red Hat's security data names the bug
/// (`bugzilla.description`), often with the package said twice
/// (`rsync: rsync: Denial of Service …`), which is collapsed; else the
/// summary of GitHub's first advisory for it; else the title its CNA
/// gave it on cve.org (`cveorg`). NVD has no title.
fn cve_title(
    package: &str,
    cve: &str,
    redhat: Option<&str>,
    ghsa: Option<&str>,
    cveorg: Option<&str>,
) -> Option<String> {
    let parse = |j: Option<&str>| j.and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok());
    let from_redhat =
        parse(redhat).and_then(|v| v["bugzilla"]["description"].as_str().map(str::to_string));
    let from_ghsa = || {
        parse(ghsa).and_then(|v| {
            v.as_array()?
                .iter()
                .find_map(|a| a["summary"].as_str().map(str::to_string))
        })
    };
    let raw = from_redhat
        .or_else(from_ghsa)
        .or_else(|| cveorg.map(str::to_string))?;
    titled(package, cve, &raw)
}

/// A title made from a CVE's description, for a CVE no source titles:
/// its first sentence, without the article it opens with or its full
/// stop, in the shape [`cve_title`] gives
/// (`zstd: information disclosure vulnerability in Zstandard … (CVE-2026-124851)`).
/// Only the package and the CVE (`zstd: CVE-2026-124851`) when that is
/// longer than Jira takes for a summary. `None` when there is nothing
/// to make one from.
fn described_title(package: &str, cve: &str, description: &str) -> Option<String> {
    let sentence = sandogasa_cve::facts::first_sentence(description)?;
    let mut what = sentence.trim_end_matches('.').trim();
    for article in ["A ", "An ", "The "] {
        if let Some(rest) = what.strip_prefix(article) {
            what = rest.trim_start();
            break;
        }
    }
    let title = titled(package, cve, what)?;
    Some(if title.chars().count() > SUMMARY_MAX {
        format!("{package}: {cve}")
    } else {
        title
    })
}

/// What Red Hat, cve.org and GitHub say about `cve`, asked together.
async fn other_sources(
    http: &reqwest::Client,
    how: &CveLookup,
    cve: &str,
) -> (
    Option<String>,
    Option<sandogasa_cve::cveorg::Record>,
    Option<String>,
) {
    let cache = sandogasa_cli::cache::DiskCache::new(
        &how.tool,
        "advisories",
        Some(sandogasa_cve::cache::NVD_TTL),
        false,
    );
    let sources = sandogasa_cve::sources::Sources::new(http, &cache, how.github_token.as_deref())
        .with_endpoints(how.endpoints.clone());
    tokio::join!(
        sources.redhat_cve(cve),
        sources.cveorg(cve),
        sources.ghsa_json(cve),
    )
}

/// What the sources' answers say about a CVE.
fn facts_from(
    redhat: Option<String>,
    nvd_answer: Option<&sandogasa_nvd::models::CveResponse>,
    record: Option<sandogasa_cve::cveorg::Record>,
    ghsa: Option<String>,
) -> CveFacts {
    let ratings = sandogasa_cve::severity::ratings_from(
        redhat.as_deref(),
        nvd_answer,
        record.as_ref(),
        ghsa.as_deref(),
    );
    let answered = redhat.is_some() || nvd_answer.is_some() || record.is_some() || ghsa.is_some();
    let nvd_description = nvd_answer
        .and_then(|r| r.english_description())
        .map(str::to_string);
    let rejected = record.as_ref().is_some_and(|r| r.is_rejected());
    // A rejected record's text says why the id was withdrawn, not what
    // the vulnerability is, so it neither describes nor titles one.
    let record = record.filter(|r| !r.is_rejected());
    let description =
        nvd_description.or_else(|| record.as_ref().and_then(|r| r.description.clone()));
    CveFacts {
        ratings,
        description,
        title: record.and_then(|r| r.title),
        redhat,
        ghsa,
        rejected,
        answered,
    }
}

/// `text` without the blank lines around it. Its first line keeps its
/// indentation, as the others do: a description may open with code.
fn unpadded(text: &str) -> &str {
    let text = text.trim_end();
    let blank: usize = text
        .split_inclusive('\n')
        .take_while(|line| line.trim().is_empty())
        .map(str::len)
        .sum();
    &text[blank..]
}

/// An issue's affected versions, comma-separated.
fn versions_of(issue: &Issue) -> String {
    let names: Vec<&str> = issue
        .fields
        .versions
        .iter()
        .map(|v| v.name.as_str())
        .collect();
    if names.is_empty() {
        "no version".to_string()
    } else {
        names.join(", ")
    }
}

/// One found issue, as a line of the report.
fn issue_line(issue: &Issue, site: &str) -> String {
    format!(
        "{} [{}] {} ({})\n",
        sandogasa_jira::browse_url(site, &issue.key),
        issue.status(),
        issue.summary(),
        versions_of(issue)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use sandogasa_config::test_support::EnvGuard;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// The command a tool names for setting up Jira credentials.
    const SET_UP: &str = "some-tool config";

    /// The Jira the reports link issues on.
    const SITE: &str = "https://jira.example";

    /// A search for rsync in RHEL 9 on the tests' Jira, as an account
    /// or anonymously, by a tool that says how to set one up.
    fn rsync_search(logged_in: bool) -> Search<'static> {
        let mut search = Search::new("rsync", 9);
        search.logged_in = logged_in;
        search.set_up = Some(SET_UP);
        search.site = SITE;
        search
    }

    #[test]
    fn a_major_names_one_affected_version() {
        assert_eq!(affected_version(9), "CentOS Stream 9");
        assert_eq!(affected_version(10), "CentOS Stream 10");
        // 8 is past its last minor, which stands in for it.
        assert_eq!(affected_version(8), "rhel-8.10");
    }

    #[test]
    fn priority_steps_down_one_level_per_severity() {
        assert_eq!(priority_for(Level::Critical), "Critical");
        assert_eq!(priority_for(Level::High), "Major");
        assert_eq!(priority_for(Level::Medium), "Normal");
        assert_eq!(priority_for(Level::Low), "Minor");
    }

    #[test]
    fn the_search_is_by_package_and_cve_on_any_release() {
        assert_eq!(
            search_jql("freetype", Some("CVE-2025-27363")),
            "project = RHEL AND component = \"freetype\" AND statusCategory != Done \
             AND text ~ \"CVE-2025-27363\" ORDER BY created DESC"
        );
        assert!(!search_jql("freetype", None).contains("affectedVersion"));
    }

    /// An issue as Jira's search returns it.
    fn issue(key: &str, versions: &[&str]) -> Issue {
        serde_json::from_value(serde_json::json!({
            "key": key,
            "fields": {
                "summary": format!("{key} summary"),
                "status": {"name": "New"},
                "versions": versions.iter().map(|v| serde_json::json!({"name": v}))
                    .collect::<Vec<_>>(),
            }
        }))
        .unwrap()
    }

    #[test]
    fn stream_and_minor_versions_belong_to_their_major() {
        assert_eq!(version_major("CentOS Stream 9"), Some(9));
        assert_eq!(version_major("CentOS Stream 10"), Some(10));
        assert_eq!(version_major("rhel-9.6"), Some(9));
        assert_eq!(version_major("rhel-10.1.z"), Some(10));
        assert_eq!(version_major("rhel-8.10"), Some(8));
        assert_eq!(version_major("something else"), None);
        // Product Security's tracker names a minor, and still counts.
        assert!(for_major(&issue("RHEL-1", &["rhel-9.6"]), 9));
        assert!(!for_major(&issue("RHEL-2", &["rhel-10.1"]), 9));
        assert!(!for_major(&issue("RHEL-3", &[]), 9));
    }

    /// Red Hat's security data, trimmed to what is read.
    const REDHAT: &str = r#"{
        "affected_release": [
            {"product_name": "Red Hat Enterprise Linux 8", "advisory": "RHSA-2025:8292",
             "package": "mingw-freetype-0:2.8-3.el8_10.1"},
            {"product_name": "Red Hat Enterprise Linux 8.6 Extended Update Support",
             "advisory": "RHSA-2025:3385", "package": "freetype-0:2.9.1-6.el8_6.3"},
            {"product_name": "Red Hat Enterprise Linux 9", "advisory": "RHSA-2025:3407",
             "package": "freetype-0:2.10.4-10.el9_5"}
        ],
        "package_state": [
            {"product_name": "Red Hat Enterprise Linux 10", "fix_state": "Affected",
             "package_name": "freetype"},
            {"product_name": "Red Hat Enterprise Linux 8", "fix_state": "Will not fix",
             "package_name": "freetype"},
            {"product_name": "Red Hat Enterprise Linux 9", "fix_state": "Not affected",
             "package_name": "java-21-openjdk"}
        ]
    }"#;

    #[test]
    fn red_hat_s_state_is_read_for_the_package_in_the_major() {
        assert_eq!(
            rhel_state(REDHAT, "freetype", 9),
            Some(RhelState::Fixed("RHSA-2025:3407".into()))
        );
        assert_eq!(
            rhel_state(REDHAT, "freetype", 10),
            Some(RhelState::Listed("Affected".into()))
        );
        // mingw-freetype and an EUS stream's fix are not the major's.
        assert_eq!(
            rhel_state(REDHAT, "freetype", 8),
            Some(RhelState::Listed("Will not fix".into()))
        );
        assert_eq!(rhel_state(REDHAT, "rsync", 9), None);
        assert_eq!(rhel_state("not json", "freetype", 9), None);
        // Each prints as Red Hat's word for it.
        assert_eq!(
            RhelState::Fixed("RHSA-2025:3407".into()).to_string(),
            "Fixed (RHSA-2025:3407)"
        );
        assert_eq!(RhelState::Listed("Affected".into()).to_string(), "Affected");
        assert!(RhelState::Listed("Affected".into()).pending());
        assert!(RhelState::Listed("Fix deferred".into()).pending());
        assert!(!RhelState::Listed("Will not fix".into()).pending());
        assert!(!RhelState::Fixed("RHSA-1".into()).pending());
    }

    #[test]
    fn an_empty_search_says_what_it_may_be_missing() {
        let affected = RhelState::Listed("Affected".into());
        let notes = empty_search_notes(&rsync_search(false), &[("CVE-1", Some(&affected))]);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            notes[0].starts_with("Searched anonymously")
                && notes[0].contains("credentials (some-tool config)"),
            "{notes:?}"
        );
        assert!(
            notes[1].starts_with("Red Hat lists RHEL 9 as Affected by CVE-1")
                && notes[1].contains("probably filed a tracker"),
            "{notes:?}"
        );
        // A tool that names no command for it leaves the command out,
        // and a search is anonymous on Red Hat's Jira until said otherwise.
        let plain = Search::new("rsync", 9);
        assert_eq!(
            empty_search_notes(&plain, &[]),
            [
                "Searched anonymously: configure Jira credentials to see issues only \
              logged-in accounts can"
            ]
        );
        assert_eq!(plain.site, sandogasa_jira::SITE);
        // Logged in, without a CVE: nothing to add.
        assert!(empty_search_notes(&rsync_search(true), &[]).is_empty());
        // Other answers are stated as they are, one per CVE.
        let wont = RhelState::Listed("Will not fix".into());
        let fixed = RhelState::Fixed("RHSA-2025:3407".into());
        let notes = empty_search_notes(
            &rsync_search(true),
            &[
                ("CVE-1", Some(&wont)),
                ("CVE-2", Some(&fixed)),
                ("CVE-3", None),
            ],
        );
        assert_eq!(notes[0], "Red Hat lists RHEL 9 as Will not fix for CVE-1");
        assert!(
            notes[1].contains("CVE-2 in RHEL 9 with RHSA-2025:3407"),
            "{notes:?}"
        );
        assert_eq!(
            notes[2],
            "Red Hat's security data says nothing of rsync in RHEL 9 for CVE-3"
        );
    }

    fn lookup(cve: Option<&str>, here: Vec<Issue>, elsewhere: Vec<Issue>) -> Lookup {
        Lookup {
            cve: cve.map(str::to_string),
            here,
            elsewhere,
        }
    }

    #[test]
    fn each_cve_shows_its_issue_and_other_releases_are_listed_once() {
        let other = || issue("RHEL-10", &["rhel-10.1", "CentOS Stream 10"]);
        let lookups = [
            lookup(
                Some("CVE-1"),
                vec![issue("RHEL-9", &["rhel-9.6"])],
                vec![other()],
            ),
            lookup(Some("CVE-2"), vec![], vec![other()]),
        ];
        let shown = render_search(
            &rsync_search(false),
            "c9s",
            &lookups,
            &["something".to_string()],
        );
        assert!(
            shown.starts_with("Open RHEL issues for rsync on c9s (searched anonymously):\n"),
            "{shown}"
        );
        assert!(shown.contains("  CVE-1: "), "{shown}");
        assert!(
            shown.contains("https://jira.example/browse/RHEL-9 [New]"),
            "{shown}"
        );
        assert!(shown.contains("  CVE-2: none visible\n"), "{shown}");
        assert_eq!(shown.matches("RHEL-10 [").count(), 1, "{shown}");
        assert!(
            shown.contains("Open for other releases only:\n")
                && shown.contains("(rhel-10.1, CentOS Stream 10)"),
            "{shown}"
        );
        assert!(shown.contains("note: something\n"), "{shown}");
        assert_eq!(found_keys(&lookups), ["RHEL-9"]);

        // Without a CVE, the package's issues are unlabeled.
        let plain = render_search(
            &rsync_search(true),
            "c9s",
            &[lookup(None, vec![], vec![])],
            &[],
        );
        assert_eq!(
            plain,
            "Open RHEL issues for rsync on c9s (searched as this account):\n  none visible\n\n"
        );
    }

    #[test]
    fn without_a_cve_an_open_issue_is_only_possibly_related() {
        // rsync had RHEL-303720 open for its CVE when an unrelated fix
        // without one was to be filed: that issue is not the new one.
        let lookups = [lookup(
            None,
            vec![issue("RHEL-303720", &["CentOS Stream 9"])],
            vec![],
        )];
        assert!(found_keys(&lookups).is_empty());
        let shown = render_search(&rsync_search(true), "c9s", &lookups, &[]);
        assert!(
            shown.contains("  possibly related: ") && shown.contains("RHEL-303720 ["),
            "{shown}"
        );
        // With a CVE, the issue the search found is the one.
        let by_cve = [lookup(
            Some("CVE-1"),
            vec![issue("RHEL-303720", &["CentOS Stream 9"])],
            vec![],
        )];
        assert_eq!(found_keys(&by_cve), ["RHEL-303720"]);
    }

    #[test]
    fn found_issues_are_keyed_once_and_sorted_by_release() {
        let found = vec![
            issue("RHEL-1", &["rhel-9.8"]),
            issue("RHEL-2", &["rhel-10.2"]),
            issue("RHEL-3", &[]),
        ];
        let sorted = Lookup::new(Some("CVE-1".into()), found, 9);
        let keys = |issues: &[Issue]| issues.iter().map(|i| i.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&sorted.here), ["RHEL-1"]);
        // An issue naming no version is not this release's.
        assert_eq!(keys(&sorted.elsewhere), ["RHEL-2", "RHEL-3"]);
        let lookups = [
            sorted,
            lookup(Some("CVE-2"), vec![issue("RHEL-1", &["rhel-9.8"])], vec![]),
            lookup(None, vec![issue("RHEL-4", &["rhel-9.8"])], vec![]),
        ];
        assert_eq!(found_keys(&lookups), ["RHEL-1"]);
        assert_eq!(versions_of(&issue("RHEL-3", &[])), "no version");
    }

    #[test]
    fn upstream_links_follow_the_submitter_s_text() {
        let up = ["https://github.com/RsyncProject/rsync/issues/1157".to_string()];
        assert_eq!(
            with_upstream(Some("sum2 is 16 bytes, sha1 is 20."), &up).as_deref(),
            Some(
                "sum2 is 16 bytes, sha1 is 20.\n\nUpstream:\n\
                 - https://github.com/RsyncProject/rsync/issues/1157"
            )
        );
        assert_eq!(
            with_upstream(None, &up).as_deref(),
            Some("Upstream:\n- https://github.com/RsyncProject/rsync/issues/1157")
        );
        assert_eq!(with_upstream(Some("  "), &[]), None);
        // A text that opens with code keeps its first line's
        // indentation, as it keeps the others'.
        let code = "\n\n    if x:\n        y()\n\n";
        assert_eq!(
            with_upstream(Some(code), &[]).as_deref(),
            Some("    if x:\n        y()")
        );
        assert_eq!(
            compose_description(Some(code), &[], None),
            "    if x:\n        y()"
        );
    }

    fn rating(level: Level, source: &str, detail: &str) -> Rating {
        Rating {
            level,
            source: source.to_string(),
            detail: detail.to_string(),
        }
    }

    #[test]
    fn the_description_carries_every_rating_and_the_links() {
        let ratings = [
            rating(Level::High, "Red Hat", "Important (CVSS 3: 8.1)"),
            rating(Level::High, "NVD", "CVSS 3.1 8.1 high (nvd@nist.gov)"),
        ];
        let d = compose_description(
            Some("Backport of the upstream fix, tested against the reproducer."),
            &[CveBlock {
                cve: "CVE-2025-27363",
                ratings: &ratings,
                description: Some(
                    "An out of bounds write exists in FreeType versions 2.13.0 and below.",
                ),
                not_applicable_in: None,
            }],
            Some("https://gitlab.com/redhat/centos-stream/rpms/freetype/-/merge_requests/8"),
        );
        assert_eq!(
            d,
            "Backport of the upstream fix, tested against the reproducer.\n\n\
             Severity: high (Red Hat: Important (CVSS 3: 8.1))\n\
             Also rated: NVD: CVSS 3.1 8.1 high (nvd@nist.gov)\n\n\
             An out of bounds write exists in FreeType versions 2.13.0 and below.\n\n\
             https://nvd.nist.gov/vuln/detail/CVE-2025-27363\n\n\
             Merge request: https://gitlab.com/redhat/centos-stream/rpms/freetype/-/merge_requests/8"
        );
        // A non-CVE update is only the text and the MR.
        assert_eq!(
            compose_description(Some("RFE: ship pcilmr"), &[], None),
            "RFE: ship pcilmr"
        );
        // Several CVEs: a block each, headed by its id.
        let low = [rating(Level::Low, "Red Hat", "Low")];
        let d = compose_description(
            None,
            &[
                CveBlock::new("CVE-1", &ratings),
                CveBlock::new("CVE-2", &low),
            ],
            None,
        );
        assert_eq!(
            d,
            "CVE-1:\nSeverity: high (Red Hat: Important (CVSS 3: 8.1))\n\
             Also rated: NVD: CVSS 3.1 8.1 high (nvd@nist.gov)\n\n\
             https://nvd.nist.gov/vuln/detail/CVE-1\n\n\
             CVE-2:\nSeverity: low (Red Hat: Low)\n\n\
             https://nvd.nist.gov/vuln/detail/CVE-2"
        );
    }

    #[test]
    fn several_cves_take_the_most_severe_one_s_priority() {
        let low = [rating(Level::Low, "Red Hat", "Low")];
        let high = [rating(Level::High, "NVD", "CVSS 3.1 8.1 high")];
        let also_high = [rating(Level::High, "Red Hat", "Important")];
        let (cve, r) = strongest(&[
            ("CVE-1", &low[..]),
            ("CVE-2", &[][..]),
            ("CVE-3", &high[..]),
            ("CVE-4", &also_high[..]),
        ])
        .unwrap();
        // The first of the most severe.
        assert_eq!((cve, r.source.as_str()), ("CVE-3", "NVD"));
        assert!(strongest(&[("CVE-1", &[][..])]).is_none());
    }

    #[test]
    fn a_cve_red_hat_finds_not_applicable_is_described_but_not_counted() {
        let na = RhelState::Listed("Not affected".into());
        assert!(na.not_applicable());
        assert!(!RhelState::Listed("Will not fix".into()).not_applicable());
        assert!(!RhelState::Fixed("RHSA-1".into()).not_applicable());
        assert_eq!(
            empty_search_notes(&rsync_search(true), &[("CVE-2", Some(&na))]),
            [
                "Red Hat assesses CVE-2 as not applicable to RHEL 9 (Not affected), \
              so it does not count toward the priority"
            ]
        );
        // The priority note says which were not counted, with or
        // without a priority derived from the others.
        assert_eq!(
            with_not_counted(Some("Red Hat rates CVE-1 Important".into()), &["CVE-2"], 9)
                .as_deref(),
            Some(
                "Red Hat rates CVE-1 Important; not counted: CVE-2, not applicable to \
                 RHEL 9 per Red Hat"
            )
        );
        assert_eq!(
            with_not_counted(None, &["CVE-2", "CVE-3"], 9).as_deref(),
            Some("not counted: CVE-2, CVE-3, not applicable to RHEL 9 per Red Hat")
        );
        assert_eq!(with_not_counted(None, &[], 9), None);
        // The description says so in the CVE's own section.
        let d = compose_description(
            None,
            &[CveBlock {
                cve: "CVE-2024-12084",
                ratings: &[],
                description: None,
                not_applicable_in: Some(9),
            }],
            None,
        );
        assert_eq!(
            d,
            "Red Hat's assessment: not applicable to RHEL 9 (Not affected), \
             https://access.redhat.com/security/cve/cve-2024-12084\n\n\
             https://nvd.nist.gov/vuln/detail/CVE-2024-12084"
        );
        // A priority Jira will default shows why there is none.
        let mut issue = NewIssue::new("RHEL", "Bug", "s");
        issue.description = String::new();
        assert!(
            render_draft(&issue, Some("not counted: CVE-2"))
                .contains("priority:    (Jira's default; not counted: CVE-2)")
        );
    }

    #[test]
    fn a_disagreeing_priority_is_kept_with_a_note_when_nobody_can_be_asked() {
        let important = rating(Level::High, "Red Hat", "Important");
        let rated = Some(("CVE-1", &important));
        // No flag: the severity's.
        let (p, why) = settle_priority(None, rated, None).unwrap();
        assert_eq!(p.as_deref(), Some("Major"));
        assert_eq!(why.as_deref(), Some("Red Hat rates CVE-1 Important"));
        // A flag that agrees, or with nothing to compare against.
        assert_eq!(
            settle_priority(Some("Major"), rated, None)
                .unwrap()
                .0
                .as_deref(),
            Some("Major")
        );
        assert_eq!(
            settle_priority(Some("Minor"), None, None)
                .unwrap()
                .0
                .as_deref(),
            Some("Minor")
        );
        // A flag that disagrees, unattended: kept, with why it differs.
        let (p, why) = settle_priority(Some("Critical"), rated, None).unwrap();
        assert_eq!(p.as_deref(), Some("Critical"));
        assert!(why.unwrap().contains("which maps to Major"));
        // Nothing to go on: Jira's default.
        assert_eq!(settle_priority(None, None, None).unwrap(), (None, None));
    }

    #[test]
    fn an_agreeing_or_lone_priority_flag_is_as_given() {
        let r = rating(Level::High, "Red Hat", "Important");
        assert_eq!(
            settle_priority(Some("Major"), Some(("CVE-1", &r)), None).unwrap(),
            (Some("Major".into()), Some("as given".into()))
        );
        assert_eq!(
            settle_priority(Some("Minor"), None, None).unwrap(),
            (Some("Minor".into()), Some("as given".into()))
        );
        assert_eq!(settle_priority(None, None, None).unwrap(), (None, None));
        let (p, why) = settle_priority(None, Some(("CVE-1", &r)), None).unwrap();
        assert_eq!(p.as_deref(), Some("Major"));
        assert!(why.unwrap().contains("CVE-1"));
    }

    #[test]
    fn a_disagreeing_priority_is_confirmed_when_somebody_can_be_asked() {
        let important = rating(Level::High, "Red Hat", "Important");
        let rated = Some(("CVE-1", &important));
        // Kept: as given, with why it differs.
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let yes = |q: &str| -> std::io::Result<bool> {
            asked.borrow_mut().push(q.to_string());
            Ok(true)
        };
        let (p, why) = settle_priority(Some("Critical"), rated, Some(&yes)).unwrap();
        assert_eq!(p.as_deref(), Some("Critical"));
        assert_eq!(
            why.as_deref(),
            Some("as given; Red Hat rates CVE-1 Important, which maps to Major")
        );
        assert_eq!(*asked.borrow(), ["File as Critical anyway?"]);
        // Declined: the severity's, and where it came from.
        let no = |_: &str| -> std::io::Result<bool> { Ok(false) };
        assert_eq!(
            settle_priority(Some("Critical"), rated, Some(&no)).unwrap(),
            (
                Some("Major".into()),
                Some("Red Hat rates CVE-1 Important".into())
            )
        );
        // A question that cannot be asked is an error, not a guess.
        let broken =
            |_: &str| -> std::io::Result<bool> { Err(std::io::Error::other("no terminal")) };
        assert_eq!(
            settle_priority(Some("Critical"), rated, Some(&broken))
                .unwrap_err()
                .to_string(),
            "no terminal"
        );
        // Nothing is asked when the flag agrees, or there is none.
        let never = |_: &str| -> std::io::Result<bool> { panic!("asked") };
        assert_eq!(
            settle_priority(Some("Major"), rated, Some(&never)).unwrap(),
            (Some("Major".into()), Some("as given".into()))
        );
        assert_eq!(
            settle_priority(None, rated, Some(&never))
                .unwrap()
                .0
                .as_deref(),
            Some("Major")
        );
    }

    #[test]
    fn a_summary_from_the_mr_names_the_cve_and_marks_an_rfe() {
        assert_eq!(
            derived_summary(
                "OOB write fixes for CVE-2025-27363",
                Some("CVE-2025-27363"),
                false
            ),
            "OOB write fixes for CVE-2025-27363"
        );
        assert_eq!(
            derived_summary("OOB write fixes", Some("CVE-2025-27363"), false),
            "CVE-2025-27363: OOB write fixes"
        );
        assert_eq!(
            derived_summary("ship pcilmr", None, true),
            "RFE: ship pcilmr"
        );
        assert_eq!(
            derived_summary("RFE: ship pcilmr", None, true),
            "RFE: ship pcilmr"
        );
    }

    #[test]
    fn a_cve_names_the_issue_as_red_hat_s_bug_does() {
        let redhat = r#"{"bugzilla": {"description":
            "rsync: rsync: Denial of Service via crafted checksums during delta transfer"}}"#;
        assert_eq!(
            cve_title("rsync", "CVE-2026-119741", Some(redhat), None, None).as_deref(),
            Some(
                "rsync: Denial of Service via crafted checksums during delta transfer \
                 (CVE-2026-119741)"
            )
        );
        // GitHub's advisory when Red Hat has none.
        let ghsa = r#"[{"ghsa_id": "GHSA-1", "summary": "FreeType OOB write"}]"#;
        assert_eq!(
            cve_title("freetype", "CVE-2025-27363", Some("{}"), Some(ghsa), None).as_deref(),
            Some("freetype: FreeType OOB write (CVE-2025-27363)")
        );
        // cve.org's title when neither has one, and only then. Red Hat's
        // CNA titles a CVE with the package capitalized.
        let cna = "Rsync: heap buffer overflow in rsync due to improper checksum length handling";
        assert_eq!(
            cve_title("rsync", "CVE-2024-12084", None, Some("[]"), Some(cna)).as_deref(),
            Some(
                "rsync: heap buffer overflow in rsync due to improper checksum length handling \
                 (CVE-2024-12084)"
            )
        );
        assert_eq!(
            cve_title("freetype", "CVE-2025-27363", None, Some(ghsa), Some(cna)).as_deref(),
            Some("freetype: FreeType OOB write (CVE-2025-27363)")
        );
        // A title naming the CVE already is not given it twice.
        let named = r#"{"bugzilla": {"description": "xz: CVE-2024-3094 backdoor"}}"#;
        assert_eq!(
            cve_title("xz", "CVE-2024-3094", Some(named), None, None).as_deref(),
            Some("xz: CVE-2024-3094 backdoor")
        );
        assert_eq!(cve_title("rsync", "CVE-1", None, None, None), None);
    }

    /// cve.org's description of CVE-2026-124851, which no source titled
    /// on the day it was published.
    const ZSTD: &str = "An information disclosure vulnerability in Zstandard versions 1.5.1 \
        through 1.5.7 allows specially crafted compressed data to expose the contents of an \
        internal buffer through decompressed output. The buffer is 64 KiB in the default \
        configuration and may contain uninitialized memory.";

    #[test]
    fn a_cve_nothing_titles_is_named_by_its_description_s_first_sentence() {
        assert_eq!(
            described_title("zstd", "CVE-2026-124851", ZSTD).as_deref(),
            Some(
                "zstd: information disclosure vulnerability in Zstandard versions 1.5.1 \
                 through 1.5.7 allows specially crafted compressed data to expose the \
                 contents of an internal buffer through decompressed output (CVE-2026-124851)"
            )
        );
        // A description with no full stop, opening with the package and
        // naming the CVE, is not given either a second time.
        assert_eq!(
            described_title("xz", "CVE-2024-3094", "xz: The CVE-2024-3094 backdoor").as_deref(),
            Some("xz: The CVE-2024-3094 backdoor")
        );
        assert_eq!(
            described_title("xz", "CVE-1", "The liblzma build was tampered with.").as_deref(),
            Some("xz: liblzma build was tampered with (CVE-1)")
        );
        // Longer than Jira takes: only what is certain.
        let long = format!("A flaw in {}.", "very ".repeat(60));
        assert_eq!(
            described_title("zstd", "CVE-1", &long).as_deref(),
            Some("zstd: CVE-1")
        );
        let fits = format!("{}.", "x".repeat(SUMMARY_MAX - "zstd:  (CVE-1)".len()));
        assert_eq!(
            described_title("zstd", "CVE-1", &fits).map(|t| t.chars().count()),
            Some(SUMMARY_MAX)
        );
        assert_eq!(described_title("zstd", "CVE-1", "  "), None);
    }

    #[test]
    fn a_title_made_from_the_description_comes_with_a_note() {
        // A source's own title is used as it is, with nothing to say.
        let titled = CveFacts {
            title: Some("Zstandard buffer disclosure".into()),
            description: Some(ZSTD.into()),
            ..CveFacts::default()
        };
        assert_eq!(
            cve_summary("zstd", "CVE-2026-124851", &titled),
            (
                Some("zstd: Zstandard buffer disclosure (CVE-2026-124851)".to_string()),
                None
            )
        );
        // Only a description: its first sentence, and a note.
        let described = CveFacts {
            description: Some(ZSTD.into()),
            ..CveFacts::default()
        };
        let (title, note) = cve_summary("zstd", "CVE-2026-124851", &described);
        assert!(
            title
                .as_deref()
                .is_some_and(|t| t.starts_with("zstd: information disclosure vulnerability")),
            "{title:?}"
        );
        assert_eq!(
            note.as_deref(),
            Some(
                "nothing titles CVE-2026-124851, so the summary is the first sentence of its \
                 description; it cannot be changed once filed: pass --summary to word it"
            )
        );
        // One too long to be a summary: the note says what was done instead.
        let long = CveFacts {
            description: Some(format!("A flaw in {}.", "very ".repeat(60))),
            ..CveFacts::default()
        };
        let (title, note) = cve_summary("zstd", "CVE-1", &long);
        assert_eq!(title.as_deref(), Some("zstd: CVE-1"));
        assert!(
            note.is_some_and(|n| n.contains("so the summary only names it")),
            "the short form is said"
        );
        // Nothing known of the CVE: nothing to call the issue.
        assert_eq!(
            cve_summary("zstd", "CVE-1", &CveFacts::default()),
            (None, None)
        );
    }

    #[test]
    fn a_summary_over_jira_s_limit_is_fitted_to_it() {
        let rfe = |title: &str, cves: &[&str]| {
            let mut parts = SummaryParts::new("rsync");
            parts.rfe = true;
            parts.title = Some(title);
            parts.cves = cves;
            summary_for(&parts).unwrap()
        };
        // Fits before "RFE: " is added, not after: the package and the
        // CVE alone, still an RFE.
        let title = format!("CVE-1: {}", "x".repeat(SUMMARY_MAX - 9));
        assert_eq!(title.chars().count(), SUMMARY_MAX - 2);
        assert_eq!(rfe(&title, &["CVE-1"]), "RFE: rsync: CVE-1");
        // Several CVEs, or none: cut with an ellipsis.
        let long = "y".repeat(SUMMARY_MAX + 20);
        for cves in [&["CVE-1", "CVE-2"][..], &[]] {
            let s = rfe(&long, cves);
            assert_eq!(s.chars().count(), SUMMARY_MAX, "{cves:?}");
            assert!(s.starts_with("RFE: yyy") && s.ends_with('…'));
        }
        // A CNA's long title, from cve.org, with no MR to name it.
        let cna = format!("rsync: {} (CVE-1)", "v".repeat(SUMMARY_MAX));
        let mut parts = SummaryParts::new("rsync");
        parts.cves = &["CVE-1"];
        parts.cve_title = Some(&cna);
        assert_eq!(summary_for(&parts).as_deref(), Some("rsync: CVE-1"));
        // What fits is left alone.
        assert_eq!(fitted("short".into(), None), "short");
        // A short form that does not fit either is cut too.
        let s = fitted("z".repeat(300), Some("w".repeat(300)));
        assert!(s.starts_with('z') && s.chars().count() == SUMMARY_MAX);
    }

    #[test]
    fn the_summary_comes_from_the_flag_the_mr_or_the_cve() {
        // With nothing to make one from, there is none.
        assert_eq!(summary_for(&SummaryParts::new("rsync")), None);
        let summary =
            |explicit: Option<&str>, mr: Option<&str>, cves: &[&str], cve_title: Option<&str>| {
                let mut parts = SummaryParts::new("rsync");
                parts.explicit = explicit;
                parts.title = mr;
                parts.cves = cves;
                parts.cve_title = cve_title;
                summary_for(&parts)
            };
        let title = Some("rsync: from the CVE (CVE-1)");
        let one = ["CVE-1"];
        assert_eq!(
            summary(Some("mine"), None, &one, title).as_deref(),
            Some("mine")
        );
        assert_eq!(summary(None, None, &one, title).as_deref(), title);
        assert_eq!(summary(None, None, &one, None), None);
        // Several CVEs: never a title made up from them.
        let two = ["CVE-1", "CVE-2"];
        assert_eq!(summary(None, None, &two, None), None);
        assert_eq!(
            summary(Some("rsync: rebase to 3.5.2"), None, &two, None).as_deref(),
            Some("rsync: rebase to 3.5.2")
        );
        let mr = Some("MR title");
        assert_eq!(
            summary(None, mr, &one, title).as_deref(),
            Some("CVE-1: MR title")
        );
        // The MR's title is a person's, and is taken as it is.
        assert_eq!(summary(None, mr, &two, None).as_deref(), Some("MR title"));
        // An enhancement's own summary is kept as written, with or
        // without the prefix Red Hat's RFEs carry.
        for own in ["ship pcilmr", "RFE: ship pcilmr"] {
            let mut parts = SummaryParts::new("pciutils");
            parts.explicit = Some(own);
            parts.rfe = true;
            assert_eq!(summary_for(&parts).as_deref(), Some(own));
        }
    }

    #[test]
    fn the_recent_link_searches_what_the_person_reported_today() {
        let link = recent_link();
        assert!(
            link.starts_with("https://redhat.atlassian.net/issues/?jql=project%20%3D%20RHEL%20"),
            "{link}"
        );
        assert!(link.contains("reporter%20%3D%20currentUser()"), "{link}");
        assert!(!link.contains(' '), "{link}");
    }

    /// An issue cannot be taken back, so "not filed" is said only when
    /// it is certain.
    #[test]
    fn a_failed_filing_says_whether_the_issue_may_exist() {
        let refused = CreateError::NotFiled("Jira refused the issue (400): no".to_string());
        assert_eq!(
            filing_failure(&refused),
            "Jira refused the issue (400): no\nThe draft was not filed.\n"
        );
        let unknown = filing_failure(&CreateError::Unknown("no answer came".to_string()));
        assert_eq!(
            unknown,
            format!(
                "no answer came\nThe request was sent, and whether the issue was filed is not \
                 known: it may have been.\nLook for it before filing it again, as an issue \
                 cannot be taken back:\n    {}\n",
                recent_link()
            )
        );
        assert!(!unknown.contains("was not filed"), "{unknown}");
        let filed = filing_failure(&CreateError::Filed("the answer was no JSON".to_string()));
        assert!(
            filed.starts_with(
                "the answer was no JSON\nThe issue was filed, and its key could not be \
                 read.\nLook for it before filing it again"
            ),
            "{filed}"
        );
        assert!(
            filed.ends_with(&format!("    {}\n", recent_link())),
            "{filed}"
        );
    }

    #[test]
    fn the_draft_shows_every_field_as_filed() {
        let mut issue = NewIssue::new("RHEL", "Bug", "CVE-2025-27363: OOB write fixes");
        issue.components = vec!["freetype".into()];
        issue.versions = vec!["CentOS Stream 9".into()];
        issue.priority = Some("Major".into());
        issue.description = "line one\n\nline two".into();
        let shown = render_draft(&issue, Some("Red Hat rates CVE-2025-27363 Important"));
        assert!(
            shown.contains("summary:     CVE-2025-27363: OOB write fixes"),
            "{shown}"
        );
        assert!(shown.contains("versions:    CentOS Stream 9\n"), "{shown}");
        assert!(
            shown.contains("priority:    Major (Red Hat rates CVE-2025-27363 Important)"),
            "{shown}"
        );
        assert!(shown.contains("    line one\n\n    line two\n"), "{shown}");
    }

    // ---- against a mock Jira, and mock CVE sources ----

    /// An issue as the mock's search answers it.
    fn found(key: &str, version: &str) -> serde_json::Value {
        json!({
            "key": key,
            "fields": {
                "summary": format!("{key} summary"),
                "status": {"name": "New"},
                "versions": [{"name": version}],
            }
        })
    }

    /// Answer the search `jql` with `issues`, once.
    async fn mount_search(server: &MockServer, jql: String, issues: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search/jql"))
            .and(query_param("jql", jql))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"issues": issues, "isLast": true})),
            )
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn each_cve_is_searched_on_its_own_and_sorted_by_release() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            search_jql("rsync", Some("CVE-2026-1111")),
            vec![found("RHEL-5", "rhel-9.8"), found("RHEL-6", "rhel-10.2")],
        )
        .await;
        mount_search(&server, search_jql("rsync", Some("CVE-2026-2222")), vec![]).await;
        mount_search(
            &server,
            search_jql("zlib", None),
            vec![found("RHEL-7", "CentOS Stream 9")],
        )
        .await;
        let client = JiraClient::new(&server.uri());

        let cves = ["CVE-2026-1111".to_string(), "CVE-2026-2222".to_string()];
        let mut asked = Vec::new();
        let lookups = search(&client, &Search::new("rsync", 9), &cves, |jql| {
            asked.push(jql.to_string())
        })
        .await
        .unwrap();
        // The caller hears each search, in the order the CVEs came.
        assert_eq!(
            asked,
            cves.each_ref()
                .map(|c| search_jql("rsync", Some(c.as_str())))
        );
        assert_eq!(lookups[0].cve.as_deref(), Some("CVE-2026-1111"));
        assert_eq!(lookups[0].here[0].key, "RHEL-5");
        assert_eq!(lookups[0].elsewhere[0].key, "RHEL-6");
        assert_eq!(lookups[1].cve.as_deref(), Some("CVE-2026-2222"));
        assert!(lookups[1].here.is_empty() && lookups[1].elsewhere.is_empty());
        assert_eq!(found_keys(&lookups), ["RHEL-5"]);

        // Without a CVE: one search, for the package.
        let zlib = Search::new("zlib", 9);
        let lookups = search(&client, &zlib, &[], |_| {}).await.unwrap();
        assert_eq!(lookups.len(), 1);
        assert_eq!(lookups[0].cve, None);
        assert_eq!(lookups[0].here[0].key, "RHEL-7");

        // A search Jira refuses is an error, not an empty answer.
        let unknown = Search::new("unknown", 9);
        assert!(search(&client, &unknown, &[], |_| {}).await.is_err());
    }

    /// Answer RHEL's create metadata: the issue type Bug, and `fields`
    /// for it.
    async fn mount_metadata(server: &MockServer, fields: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issueTypes": [{"id": "2", "name": "Bug"}], "total": 1,
            })))
            .mount(server)
            .await;
        let total = fields.as_array().map_or(0, Vec::len);
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes/2"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"fields": fields, "total": total})),
            )
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_draft_is_checked_against_what_jira_requires_and_offers() {
        let server = MockServer::start().await;
        mount_metadata(
            &server,
            json!([
                {"fieldId": "summary", "name": "Summary", "required": true},
                {"fieldId": "customfield_1", "name": "Team", "required": true},
                {"fieldId": "customfield_2", "name": "Severity", "required": true,
                 "hasDefaultValue": true},
                {"fieldId": "customfield_3", "name": "Story Points", "required": false},
                {"fieldId": "versions", "name": "Affects Versions", "required": true,
                 "allowedValues": [{"name": "rhel-9.8"}]},
            ]),
        )
        .await;
        let client = JiraClient::new(&server.uri());
        let mut issue = NewIssue::new(PROJECT, "Bug", "rsync: fix a crash");
        issue.versions = vec!["CentOS Stream 9".into()];
        // A required field the draft leaves out, unless Jira fills it
        // in; and a version the project does not have.
        assert_eq!(
            check_against_metadata(&client, &issue, SET_UP).await,
            [
                "Jira also requires Team (customfield_1)",
                "RHEL does not offer the version CentOS Stream 9"
            ]
        );
        issue.versions = vec!["rhel-9.8".into()];
        assert_eq!(
            check_against_metadata(&client, &issue, SET_UP).await,
            ["Jira also requires Team (customfield_1)"]
        );
        // A type the project does not have.
        let story = NewIssue::new(PROJECT, "Story", "s");
        assert_eq!(
            check_against_metadata(&client, &story, SET_UP).await,
            ["RHEL offers no Story issue type"]
        );
    }

    #[tokio::test]
    async fn a_free_version_field_takes_any_version() {
        let server = MockServer::start().await;
        mount_metadata(
            &server,
            json!([{"fieldId": "versions", "name": "Affects Versions", "required": true}]),
        )
        .await;
        let client = JiraClient::new(&server.uri());
        let mut issue = NewIssue::new(PROJECT, "Bug", "s");
        issue.versions = vec!["CentOS Stream 10".into()];
        assert!(
            check_against_metadata(&client, &issue, SET_UP)
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn metadata_that_cannot_be_read_is_said_with_how_to_set_up() {
        // Anonymously Jira answers 404, as this server does for
        // everything.
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        let issue = NewIssue::new(PROJECT, "Bug", "s");
        assert_eq!(
            check_against_metadata(&client, &issue, SET_UP).await,
            [
                "not checked against Jira's required fields (needs Jira credentials: \
              some-tool config)"
            ]
        );
    }

    /// The pace of a test's NVD: a test's server has no rate limit to
    /// keep, so a short one, which a test can see kept without waiting
    /// NVD's 6 s.
    const NVD_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

    /// NVD's client at `server`, keeping nothing on disk.
    fn nvd_at(server: &MockServer) -> Nvd {
        sandogasa_cve::NvdCache::with(
            sandogasa_nvd::NvdClient::with_base_url(&format!(
                "{}/rest/json/cves/2.0",
                server.uri()
            )),
            sandogasa_cli::cache::DiskCache::at(None, false, None),
            sandogasa_cve::cache::NVD_BACKOFF,
            false,
        )
        .with_interval(NVD_INTERVAL)
    }

    /// The other sources at `server`.
    fn sources_at(server: &MockServer) -> CveLookup {
        CveLookup::new("sandogasa-rhel-jira-tests", "sandogasa-rhel-jira-tests/0")
            .with_endpoints(
                Endpoints::default()
                    .with_redhat(server.uri())
                    .with_cveorg(server.uri())
                    .with_github(server.uri()),
            )
            .with_github_token(None)
            .verbose(true)
    }

    #[test]
    fn a_lookup_prints_without_its_github_token() {
        let lookup = CveLookup::new("tool", "tool/1").with_github_token(Some("ghp_secret".into()));
        let printed = format!("{lookup:?} {lookup:#?}");
        assert!(!printed.contains("ghp_secret"), "{printed}");
        // That there is one is still told, and the rest is as derived.
        assert!(
            printed.contains(r#"github_token: Some("<hidden>")"#),
            "{printed}"
        );
        assert!(printed.contains(r#"tool: "tool""#), "{printed}");
        let none = format!("{:?}", CveLookup::new("tool", "tool/1"));
        assert!(none.contains("github_token: None"), "{none}");
    }

    /// Keep the sources' answers under `home`, not in the user's cache.
    fn cache_at(home: &std::path::Path) -> EnvGuard {
        EnvGuard::new(&[("XDG_CACHE_HOME", &home.to_string_lossy())])
    }

    /// CVE-2024-35918, as cve.org answers for it: withdrawn by its CNA.
    const REJECTED_RECORD: &str = r#"{"cveMetadata": {"cveId": "CVE-2024-35918",
            "state": "REJECTED", "assignerShortName": "Linux"},
        "containers": {"cna": {"providerMetadata": {"shortName": "Linux"},
            "rejectedReasons": [{"lang": "en", "value":
                "This CVE ID has been rejected or withdrawn by its CVE Numbering Authority."}]}}}"#;

    /// NVD's answer for a CVE it has no record of, as the real service
    /// gives it: an empty list, not a 404.
    fn nvd_unknown() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"totalResults": 0, "vulnerabilities": []}))
    }

    #[test]
    #[serial_test::serial]
    fn a_rejected_cve_s_withdrawal_neither_titles_nor_describes_it() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            // Nothing but cve.org knows the id; every other source 404s.
            Mock::given(method("GET"))
                .and(path("/api/cve/CVE-2024-35918"))
                .respond_with(ResponseTemplate::new(200).set_body_string(REJECTED_RECORD))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/rest/json/cves/2.0"))
                .respond_with(nvd_unknown())
                .mount(&server)
                .await;
        });
        let home = tempfile::tempdir().unwrap();
        let _env = cache_at(home.path());
        let facts = runtime
            .block_on(cves_facts(
                &["CVE-2024-35918"],
                &mut nvd_at(&server),
                &sources_at(&server),
            ))
            .remove(0);
        assert!(facts.rejected && facts.answered);
        assert_eq!(facts.description, None);
        assert_eq!(facts.title, None);
        assert_eq!(
            cve_summary("kernel", "CVE-2024-35918", &facts),
            (None, None)
        );
    }

    /// A draft's CVEs share one NVD client, so NVD's pace holds between
    /// them, and each source is asked once about each; the answers come
    /// back in the order the CVEs were given.
    #[test]
    #[serial_test::serial]
    fn a_draft_s_cves_are_asked_about_together_at_nvd_s_pace() {
        let cves = ["CVE-2026-70011", "CVE-2026-70012"];
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            for cve in cves {
                let record = json!({
                    "cveMetadata": {"cveId": cve, "state": "PUBLISHED"},
                    "containers": {"cna": {"title": format!("title of {cve}")}}
                });
                Mock::given(method("GET"))
                    .and(path(format!("/api/cve/{cve}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(record))
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/rest/json/cves/2.0"))
                .respond_with(nvd_unknown())
                .expect(2)
                .mount(&server)
                .await;
        });
        let home = tempfile::tempdir().unwrap();
        let _env = cache_at(home.path());
        let how = sources_at(&server);
        let started = std::time::Instant::now();
        let mut nvd = nvd_at(&server);
        let facts = runtime.block_on(cves_facts(&cves, &mut nvd, &how));
        // Two NVD requests, one pace apart.
        assert!(
            started.elapsed() >= NVD_INTERVAL,
            "NVD's pace was not kept between CVEs: {:?}",
            started.elapsed()
        );
        let titles: Vec<_> = facts.iter().map(|f| f.title.clone()).collect();
        assert_eq!(titles, cves.map(|c| Some(format!("title of {c}"))).to_vec());
        // The same client asked again, as a tool does for its next
        // issue: what it has is not asked for again.
        runtime.block_on(cves_facts(&cves[..1], &mut nvd, &how));
        runtime.block_on(server.verify());
        assert!(runtime.block_on(cves_facts(&[], &mut nvd, &how)).is_empty());
        // The answers are kept under the tool's name.
        assert!(
            home.path()
                .join("sandogasa-rhel-jira-tests/advisories")
                .is_dir()
        );
    }

    #[test]
    #[serial_test::serial]
    fn each_source_is_asked_once_for_a_cve_none_has() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            // A failed answer is not kept, so a second lookup for the
            // description would ask again, and NVD only after its pace.
            Mock::given(method("GET"))
                .and(path("/api/cve/CVE-2026-70007"))
                .respond_with(ResponseTemplate::new(404))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/rest/json/cves/2.0"))
                .respond_with(ResponseTemplate::new(404))
                .expect(1)
                .mount(&server)
                .await;
        });
        let home = tempfile::tempdir().unwrap();
        let _env = cache_at(home.path());
        let facts = runtime
            .block_on(cves_facts(
                &["CVE-2026-70007"],
                &mut nvd_at(&server),
                &sources_at(&server),
            ))
            .remove(0);
        runtime.block_on(server.verify());
        assert!(!facts.answered, "no source answered");
        assert!(facts.ratings.is_empty() && facts.description.is_none());
    }
}
