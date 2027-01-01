// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A contribution from the first question to the steps for its merge
//! request: which package, what kind, the RHEL issue it needs (found,
//! or drafted, previewed and filed), then the fork and checkout.
//!
//! Every question has a flag that answers it, and without a terminal
//! or under `--json` nothing is asked. An issue in Red Hat's Jira
//! cannot be edited once filed, so the draft is shown exactly as it
//! would be filed and filing is confirmed; `--yes` alone never files.
//! A security fix says first whether its issue is public: one that is
//! not leaves this path at once, for [`crate::embargo`], before
//! anything is looked up, and one that is names its CVE or CVEs.

use std::path::PathBuf;
use std::sync::Arc;

use sandogasa_cbs::SourceGitProject;
use sandogasa_cve::disclosure::Record;
use sandogasa_cve::severity::Rating;
use sandogasa_jira::browse_url;
use sandogasa_jira::{CreateError, NewIssue};
use sandogasa_pkgref::Rpm;
use sandogasa_pkgref::resolve::{FedrqLookup, Lookup};
use sandogasa_rhel_jira::issue::{
    Confirm, CveBlock, CveLookup, Nvd, PROJECT, RhelState, SUMMARY_MAX, Search, SummaryParts,
    affected_version, check_against_metadata, compose_description, cve_summary, cves_facts,
    derived_summary, empty_search_notes, render_draft, render_search, rhel_state, search,
    settle_priority, strongest, summary_for, with_not_counted, with_upstream,
};

use crate::ask;
use crate::embargo::{self, Mail, ReportArgs};
use crate::guide::{self, Prepared};
use crate::jira::{self, SET_UP, TOOL};
use crate::kind::{self, Given, Kind};
use crate::prep;
use crate::source::{self, Answer};
use crate::stream;

/// How the tool names itself to the services it asks.
pub const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

/// How many CVEs are asked about at once.
const CVE_JOBS: usize = 4;

/// How long a source may take to say whether a CVE is public. One that
/// is stuck is asked four times before it is given up on, so the usual
/// two minutes would be eight.
const CVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The flags of a run. Each answers a question the tool would ask.
#[derive(clap::Args, Debug, Default, Clone)]
pub struct RunArgs {
    /// Architecture whose packages a name is looked up among, such as
    /// aarch64 (default: this machine's)
    #[arg(long, value_name = "ARCH", value_parser = arch, help_heading = "Selection")]
    pub arch: Option<String>,

    /// CentOS Stream branch the change is for, such as c10s
    #[arg(long, value_name = "BRANCH", help_heading = "Selection")]
    pub branch: Option<String>,

    /// Package: its name, a build, an RPM file, or a file it ships
    #[arg(long, value_name = "PACKAGE", value_parser = stream::package_ref, help_heading = "Selection")]
    pub package: Option<String>,

    /// Kind of contribution
    #[arg(
        long = "type",
        value_name = "TYPE",
        value_enum,
        help_heading = "Selection"
    )]
    pub kind: Option<Kind>,

    /// Public CVE a security fix is for (repeatable, or separated by
    /// commas)
    #[arg(
        long,
        value_name = "CVE-ID",
        value_delimiter = ',',
        value_parser = cve_id,
        help_heading = "Issue"
    )]
    pub cve: Vec<String>,

    /// What is wrong or wanted, and why. For an embargoed report,
    /// answer at the prompt or use --description-file: a flag's text
    /// stays in the shell's history
    #[arg(long, value_name = "TEXT", help_heading = "Issue")]
    pub description: Option<String>,

    /// Read the description from a file
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "description",
        help_heading = "Issue"
    )]
    pub description_file: Option<PathBuf>,

    /// RHEL issue that exists already: nothing is filed, and the
    /// merge request steps are for it (repeatable, or separated by
    /// commas)
    #[arg(
        long,
        value_name = "KEY",
        value_delimiter = ',',
        value_parser = issue_key,
        conflicts_with_all = [
            "cve",
            "description",
            "description_file",
            "file",
            "priority",
            "summary",
            "upstream",
        ],
        help_heading = "Issue"
    )]
    pub issue: Vec<String>,

    /// Priority (default: from the most severe CVE, else Jira's own)
    #[arg(
        long,
        value_name = "LEVEL",
        value_parser = ["Critical", "Major", "Normal", "Minor"],
        help_heading = "Issue"
    )]
    pub priority: Option<String>,

    /// One-line summary of the issue (default for one CVE: its title)
    #[arg(long, value_name = "TEXT", help_heading = "Issue")]
    pub summary: Option<String>,

    /// Upstream commit, issue or merge request the change comes from,
    /// for the description (repeatable)
    #[arg(long, value_name = "URL", help_heading = "Issue")]
    pub upstream: Vec<String>,

    /// The security issue is not public yet: prepare a report to send
    /// by mail, and look up, file and fork nothing
    #[arg(long, help_heading = "Security report")]
    pub embargoed: bool,

    #[command(flatten, next_help_heading = "Security report")]
    pub report: ReportArgs,

    /// Show what would be filed, sent and run, and do none of it
    #[arg(long, help_heading = "Writing")]
    pub dry_run: bool,

    /// File the drafted issue (asked first at a terminal; with --yes,
    /// without asking)
    #[arg(long, conflicts_with = "dry_run", help_heading = "Writing")]
    pub file: bool,

    /// Fork the package into your GitLab namespace and check it out,
    /// without asking
    #[arg(long, conflicts_with = "no_fork", help_heading = "Writing")]
    pub fork: bool,

    /// Don't fork or check out the package
    #[arg(long, help_heading = "Writing")]
    pub no_fork: bool,

    /// Don't ask to confirm: file only with --file, fork only with
    /// --fork
    #[arg(short = 'y', long, help_heading = "Writing")]
    pub yes: bool,

    /// Narrate the fork and checkout commands, pausing before each
    #[arg(long, conflicts_with = "json", help_heading = "Output")]
    pub explain: bool,

    /// Print the result as JSON; nothing is asked
    #[arg(long, help_heading = "Output")]
    pub json: bool,

    /// Name each request on stderr
    #[arg(short, long, help_heading = "Output")]
    pub verbose: bool,
}

/// Where a run happens, which a test replaces: whether somebody can be
/// asked, where the checkout goes, and the programs it runs.
#[derive(Debug, Clone)]
pub struct Env {
    /// Whether standard input is a terminal.
    pub terminal: bool,
    pub cwd: PathBuf,
    pub prep: prep::Tools,
    pub mail: embargo::Tools,
    /// Whether `centpkg` is installed, for the steps to say how to get
    /// it.
    pub has_centpkg: bool,
    /// `rpm`, to read a package's own header with; `None` when it is
    /// not installed.
    pub rpm: Option<Rpm>,
    /// What asks each release's repositories which source package a
    /// name or a file comes from; `None` when `fedrq` is not installed.
    pub lookup: Option<Arc<dyn Lookup>>,
}

/// What a run did, for `--json` and for the exit status.
#[derive(Debug, Default, serde::Serialize)]
pub struct Outcome {
    /// The source package the change goes to.
    pub package: String,
    /// What was given for the package, when it was not the source
    /// package's name: a binary package, a build, a file.
    pub asked_for: Option<String>,
    pub kind: String,
    /// Whether it is a security issue that is not public: the one
    /// reported by mail.
    pub embargoed: bool,
    pub branch: Option<String>,
    /// The public CVEs a security fix is for.
    pub cves: Vec<String>,
    /// The open issues the search found on the branch's release.
    pub found: Vec<String>,
    pub notes: Vec<String>,
    /// The drafted issue's fields, as they would be sent.
    pub draft: Option<serde_json::Value>,
    /// The CVEs the draft is for: those with no issue on the release.
    pub draft_cves: Vec<String>,
    pub priority_from: Option<String>,
    /// What Jira's own metadata says the draft lacks.
    pub checks: Vec<String>,
    pub filed: Option<String>,
    /// The issues the merge request names: found, filed, or `--issue`.
    pub issues: Vec<String>,
    pub issue_urls: Vec<String>,
    pub prepared: Option<Prepared>,
    /// Why the fork and checkout stopped, when it did.
    pub prepare_error: Option<String>,
    /// The report by mail, for an issue that is not public.
    pub mail: Option<Mail>,
}

impl Env {
    /// The process's own: its terminal, directory and installed tools.
    /// The repositories asked are `arch`'s, which is `--arch`'s, and
    /// this machine's without one.
    pub fn detect(arch: Option<&str>) -> Result<Self, String> {
        Ok(Self {
            terminal: std::io::IsTerminal::is_terminal(&std::io::stdin()),
            cwd: std::env::current_dir()
                .map_err(|e| format!("cannot tell the current directory: {e}"))?,
            prep: prep::Tools::default(),
            mail: embargo::Tools::detect(),
            has_centpkg: sandogasa_cli::tool_exists("centpkg"),
            rpm: sandogasa_cli::tool_exists("rpm").then(Rpm::default),
            lookup: sandogasa_cli::tool_exists("fedrq")
                .then(|| Arc::new(lookup_of(arch)) as Arc<dyn Lookup>),
        })
    }
}

/// `--arch`'s value: the architecture whose packages are asked about.
/// What a build's name can end in without being one is refused: a
/// `noarch` package is in every architecture's repositories, and a
/// source package in none of them.
pub fn arch(value: &str) -> Result<String, String> {
    let wanted = value.trim();
    let word = !wanted.is_empty()
        && wanted
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    match wanted {
        "noarch" | "src" | "nosrc" => Err(format!(
            "'{wanted}' has no repositories of its own: say the architecture whose packages \
             to look among, such as x86_64 or aarch64"
        )),
        _ if word => Ok(wanted.to_string()),
        _ => Err(format!(
            "'{value}' is not an architecture (such as x86_64 or aarch64)"
        )),
    }
}

/// One `--cve` value, or one typed: a single CVE id, upper-cased.
pub fn cve_id(value: &str) -> Result<String, String> {
    let wanted = value.trim().to_ascii_uppercase();
    match sandogasa_cve::facts::cve_id_in(&wanted) {
        Some(id) if id == wanted => Ok(wanted),
        _ => Err(format!(
            "'{value}' is not a CVE id (CVE-YYYY-NNNN, 4 or more digits)"
        )),
    }
}

/// The CVE ids in one typed answer, separated by spaces or commas:
/// each as [`cve_id`] takes it, once, in the order typed. None is an
/// error that says where a security fix with no CVE goes.
pub fn cve_ids(answer: &str) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    for word in answer.split(|c: char| c.is_whitespace() || c == ',') {
        if word.is_empty() {
            continue;
        }
        let id = cve_id(word)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    match ids.is_empty() {
        true => Err(
            "A public security fix is filed under its CVE id or ids. With none: an issue \
             that is not public yet is embargoed (run again, and say so), and one that is \
             public is a bug fix (--type bugfix)."
                .to_string(),
        ),
        false => Ok(ids),
    }
}

/// One `--issue` value: a RHEL issue's key, upper-cased.
pub fn issue_key(value: &str) -> Result<String, String> {
    let wanted = value.trim().to_ascii_uppercase();
    let number = wanted.strip_prefix("RHEL-").unwrap_or("");
    match !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
        true => Ok(wanted),
        false => Err(format!(
            "'{value}' is not a RHEL issue's key (RHEL-NNNN): CentOS Stream's merge \
             requests name an issue in the {PROJECT} project"
        )),
    }
}

/// Run the flow for `args` in `env`.
pub fn run(args: &RunArgs, env: &Env) -> Result<Outcome, String> {
    let interactive = env.terminal && !args.json;
    let given = given(args);
    check(args, &given, interactive)?;
    let text = match &args.description_file {
        Some(p) => Some(
            std::fs::read_to_string(p)
                .map_err(|e| format!("cannot read --description-file {}: {e}", p.display()))?,
        ),
        None => args.description.clone(),
    };
    let asked_package = args.package.is_none();
    let package = ask::flag_or_ask(
        args.package.clone(),
        "--package",
        "which package",
        interactive,
        ask_package,
    )?;
    // Whose build it is, as far as its release says, which looks
    // nothing up: a CentOS SIG's is not this tool's to guide, whatever
    // kind of change it is.
    let typed = source::place(&package, None, false)?;
    let kind = match kind_said(args, &given) {
        Some(kind) => kind,
        None => {
            let options: Vec<(&str, &str)> =
                Kind::ALL.iter().map(|k| (k.name(), k.describe())).collect();
            let at = ask::flag_or_ask(
                None,
                "--type",
                "what kind of contribution",
                interactive,
                || ask::pick("What kind of contribution is it?", &options),
            )?;
            Kind::ALL[at]
        }
    };
    kind::check_flags(kind, &given)?;
    // Again for a kind that was asked for: it says what goes in front
    // of the summary.
    if let Some(s) = &args.summary {
        fits(s, Some(kind), "--summary")?;
    }
    // A security fix says whether its issue is public before anything
    // is looked up: one that is not goes by mail, and a public one is
    // filed under its CVEs.
    let mut cves = Vec::new();
    if kind == Kind::Security {
        if is_embargoed(args, &given, interactive)? {
            kind::check_embargoed(&given, "as you answered")?;
            let about = (typed.reported(), args.branch.clone());
            return embargoed(args, env, interactive, about, &[], text);
        }
        if args.issue.is_empty() {
            cves = fixed_cves(args, interactive)?;
        }
    }
    public(
        args,
        env,
        interactive,
        (package, asked_package),
        (kind, cves),
        text,
    )
}

/// What can be refused before anything is asked or looked up: a flag
/// of another kind, a summary Jira would refuse, and a `--file` nobody
/// could confirm.
fn check(args: &RunArgs, given: &Given, interactive: bool) -> Result<(), String> {
    let kind = kind_said(args, given);
    if let Some(kind) = kind {
        kind::check_flags(kind, given)?;
    }
    if let Some(s) = &args.summary {
        fits(s, kind, "--summary")?;
    }
    if args.file && !args.yes && !interactive {
        return Err("filing needs a terminal to confirm at, or --yes with --file".to_string());
    }
    Ok(())
}

/// `summary` as the issue of a `kind` carries it: an enhancement's
/// with `RFE: ` in front, as Red Hat's read, unless it has it already.
fn as_filed(summary: &str, kind: Kind) -> String {
    derived_summary(summary, None, kind == Kind::Enhancement)
}

/// `summary`, when Jira takes one that long; named `what` otherwise.
/// With the `kind` known it is measured as that kind's issue carries
/// it, so one that only fits before `RFE: ` goes in front is refused
/// here, and not once everything has been looked up.
fn fits(summary: &str, kind: Option<Kind>, what: &str) -> Result<(), String> {
    let typed = summary.chars().count();
    let filed = match kind {
        Some(kind) => as_filed(summary, kind).chars().count(),
        None => typed,
    };
    if filed <= SUMMARY_MAX {
        return Ok(());
    }
    let grown = match filed > typed {
        true => format!(", {filed} with \"RFE: \" in front"),
        false => String::new(),
    };
    Err(format!(
        "{what} is {typed} characters{grown}; Jira takes at most {SUMMARY_MAX}"
    ))
}

/// The kind the flags say: `--type`'s, else a security fix when one of
/// its own flags is given, which no other kind takes.
fn kind_said(args: &RunArgs, given: &Given) -> Option<Kind> {
    args.kind.or(given.security().map(|_| Kind::Security))
}

/// Whether a security fix's issue is embargoed, not public yet: what
/// its flags say, else the answer at a terminal. `--cve` names public
/// CVEs and `--issue` an issue anyone can read, so either says it is
/// not. Enter says it is not either: a public fix still has each of
/// its CVEs checked before anything is searched or drafted.
fn is_embargoed(args: &RunArgs, given: &Given, interactive: bool) -> Result<bool, String> {
    if given.embargo().is_some() {
        return Ok(true);
    }
    if given.cve || !args.issue.is_empty() {
        return Ok(false);
    }
    if !interactive {
        return Err(
            "say whether the security issue is public: --cve with its CVE id or ids, or \
             --embargoed when it is not public yet; without a terminal, or with --json, \
             nothing is asked"
                .to_string(),
        );
    }
    println!(
        "{}",
        sandogasa_cli::wrap_prefixed(
            "An embargoed issue, one that is not public yet, is reported to Red Hat \
             Product Security by mail: nothing is looked up, filed or pushed for it.",
            "",
            78
        )
    );
    ask::yes_no("Is the issue embargoed?", false).map_err(|e| e.to_string())
}

/// The CVEs a public security fix is for: `--cve`'s, else the ones
/// typed at a terminal. At least one, each once.
fn fixed_cves(args: &RunArgs, interactive: bool) -> Result<Vec<String>, String> {
    let mut said: Vec<String> = Vec::new();
    for cve in &args.cve {
        if !said.contains(cve) {
            said.push(cve.clone());
        }
    }
    ask::flag_or_ask(
        Some(said).filter(|s| !s.is_empty()),
        "--cve",
        "which CVE or CVEs it fixes",
        interactive,
        || {
            ask::line_until(
                "Which CVE or CVEs does it fix? (CVE-YYYY-NNNN; several separated by spaces): ",
                cve_ids,
            )
        },
    )
}

/// The flags given that belong to some kinds only.
fn given(args: &RunArgs) -> Given {
    let issue = [
        ("--issue", !args.issue.is_empty()),
        ("--file", args.file),
        ("--priority", args.priority.is_some()),
        ("--summary", args.summary.is_some()),
        ("--upstream", !args.upstream.is_empty()),
    ]
    .into_iter()
    .find_map(|(flag, set)| set.then_some(flag));
    Given {
        arch: args.arch.is_some(),
        cve: !args.cve.is_empty(),
        embargoed: args.embargoed,
        report: args.report.given(),
        encrypt: args.report.encrypt_given(),
        issue,
        fork: args.fork,
    }
}

/// What asks the repositories: of `arch`'s packages, or this machine's.
fn lookup_of(arch: Option<&str>) -> FedrqLookup {
    match arch {
        Some(arch) => FedrqLookup::new().with_arch(arch),
        None => FedrqLookup::new(),
    }
}

/// `missing`, the sentence for a name nothing answers to, with whose
/// packages were asked: a package built for one architecture alone
/// (`grub2-efi-aa64`) is in no other's repositories.
fn among(missing: String, arch: Option<&str>) -> String {
    match arch {
        Some(arch) => {
            format!("{missing}. Only packages built for {arch} were looked among (--arch)")
        }
        None => format!(
            "{missing}. Only packages built for this machine's architecture were looked \
             among: --arch names another"
        ),
    }
}

fn ask_package() -> std::io::Result<String> {
    ask::line_until(
        "Which package? (its name, a build as rpm -q prints it, an RPM file, or the path of \
         a file it ships): ",
        stream::package_ref,
    )
}

/// Print `text` unless the run prints JSON.
fn say(args: &RunArgs, text: &str) {
    if !args.json {
        print!("{text}");
    }
}

/// Say what a slow step is doing: a line on stderr, unless the run
/// prints JSON or names each request anyway.
fn progress(args: &RunArgs, what: &str) {
    if !args.json && !args.verbose {
        eprintln!("{what}...");
    }
}

/// The flags given that a report by mail has no use for, when a fix
/// first given as public turns into one: those about the Jira issue
/// and the fork. [`kind::check_embargoed`] refuses them where the issue
/// was said to be embargoed from the start; here the person has
/// answered questions since, so they are named and left out instead.
fn left_out(args: &RunArgs) -> Vec<&'static str> {
    [
        ("--file", args.file),
        ("--fork", args.fork),
        ("--priority", args.priority.is_some()),
        ("--summary", args.summary.is_some()),
        ("--upstream", !args.upstream.is_empty()),
    ]
    .into_iter()
    .filter_map(|(flag, set)| set.then_some(flag))
    .collect()
}

/// The path of a security issue that is not public: the report by mail,
/// about the `package` and its `release`, when one is known, and naming
/// `cves`. It is handed nothing that looks anything up.
fn embargoed(
    args: &RunArgs,
    env: &Env,
    interactive: bool,
    (package, release): (String, Option<String>),
    cves: &[String],
    text: Option<String>,
) -> Result<Outcome, String> {
    let mode = embargo::Mode {
        interactive,
        yes: args.yes,
        dry_run: args.dry_run,
        json: args.json,
        verbose: args.verbose,
    };
    let mail = embargo::run(
        &package,
        release.as_deref(),
        cves,
        text,
        &args.report,
        mode,
        &env.mail,
    )?;
    Ok(Outcome {
        package,
        kind: Kind::Security.name().to_string(),
        embargoed: true,
        branch: release,
        mail: Some(mail),
        ..Default::default()
    })
}

/// The path of a public contribution: the package and branch checked
/// on GitLab, the issue found or drafted and filed, then the fork and
/// the steps.
fn public(
    args: &RunArgs,
    env: &Env,
    interactive: bool,
    (typed, asked_package): (String, bool),
    (kind, cves): (Kind, Vec<String>),
    text: Option<String>,
) -> Result<Outcome, String> {
    // Whose build it is comes before everything: its own header says,
    // when `rpm` can read one, and one that is not CentOS Stream's
    // ends the run here.
    let mut placed = source::place(&typed, env.rpm.as_ref(), args.verbose)?;
    // The login is read next: it is local, and a run that could not
    // file is better told before the lookups than after them.
    let found = jira::login();
    for warning in found.warnings(&jira::site(), Some(SET_UP)) {
        eprintln!("warning: {warning}");
    }
    let mut login = (found.email, found.token);
    if login.1.is_none() && args.issue.is_empty() {
        if args.file && !interactive {
            return Err(format!("--file needs a Jira login: {}", jira::no_login()));
        }
        if interactive && !args.dry_run {
            // Not offered when `JIRA_EMAIL` names another account than
            // the saved one, which a login set up now would be for.
            if jira::other_account().is_none() {
                println!("No Jira login is set up: an issue can be drafted, but not filed.");
                if ask::yes_no("Set one up now?", true).map_err(|e| e.to_string())? {
                    match jira::configure(&sandogasa_cli::ConfigArgs::default()) {
                        Ok(()) => login = jira::credentials(),
                        Err(e) => eprintln!("warning: {e}; carrying on with a draft"),
                    }
                }
            }
            // Asked again, as the login just set up can be for another
            // account than the variable's too.
            if login.1.is_none() && jira::other_account().is_some() {
                println!(
                    "An issue can be drafted, but not filed: {}.",
                    jira::no_login()
                );
            }
        }
    }

    progress(args, "Looking the package up in CentOS Stream");
    let live = stream::source_projects(args.verbose)?;
    let released = match env.lookup {
        Some(_) => stream::released(args.verbose)?,
        None => Vec::new(),
    };
    let how = source::How {
        interactive,
        yes: args.yes,
        verbose: args.verbose,
        quiet: args.json,
    };
    let (package, settled, heads, source) = loop {
        // Asked again for, when it was asked for and nothing answers
        // to it: in the repositories, or as a dist-git project.
        let again = |missing: &str| -> Result<source::Placed, String> {
            if !(asked_package && interactive) {
                return Err(missing.to_string());
            }
            println!("{missing}.");
            loop {
                let typed = ask_package().map_err(|e| e.to_string())?;
                match source::place(&typed, env.rpm.as_ref(), args.verbose) {
                    Ok(placed) => return Ok(placed),
                    // A SIG's build typed at the prompt is told so and
                    // another package asked for.
                    Err(elsewhere) => println!("{elsewhere}."),
                }
            }
        };
        let settled = match source::settle(
            &placed,
            args.branch.as_deref(),
            &released,
            env.lookup.as_ref(),
            &how,
        )? {
            Answer::Settled(settled) => settled,
            Answer::Missing(missing) => {
                placed = again(&among(missing, args.arch.as_deref()))?;
                continue;
            }
        };
        for line in &settled.said {
            say(args, &format!("{line}\n"));
        }
        let package = settled.package.clone();
        let major_hint = settled
            .branch
            .as_deref()
            .and_then(sandogasa_cbs::stream_major);
        let source = match sandogasa_cbs::source_git_project(&package, major_hint, &live) {
            Some(SourceGitProject::Branches(project)) => Some(project),
            // The kernel's is a project per release, with no branch of
            // it to weigh against dist-git's: it settles it by being
            // there. So does a kind of project this tool does not know.
            Some(other) => {
                return Err(stream::source_git_refusal(&package, other.path(), &[]));
            }
            None => None,
        };
        // Without the lookup a binary package's name was taken for a
        // source package's, which is the likeliest way to end here.
        let unresolved = match (settled.assumed, &env.lookup) {
            (false, _) => "",
            (true, Some(_)) => {
                "; if it is a binary package, name its source package (--package): no \
                 release could be asked which one that is"
            }
            (true, None) => {
                "; if it is a binary package, install fedrq (sudo dnf install fedrq) to have \
                 its source package found"
            }
        };
        let missing = format!(
            "CentOS Stream has no package {package}: there is no {}{unresolved}",
            stream::project_url(&sandogasa_cbs::stream_project(&package))
        );
        match stream::branches(&package, args.verbose)? {
            Some(heads) => break (package, settled, heads, source),
            None => placed = again(&missing)?,
        }
    };
    // A branch whose release does not build the package is left over
    // from before it was renamed or replaced: `zlib` keeps a c10s
    // branch, and CentOS Stream 10 builds `zlib-ng`. One of a release
    // still to come cannot be asked about, and stays.
    let heads: Vec<stream::Head> = heads
        .into_iter()
        .filter(|head| match &settled.built_in {
            Some(built_in) => !released.contains(&head.name) || built_in.contains(&head.name),
            None => true,
        })
        .collect();
    // The branch asked for: the flag's, or the one the package's own
    // release or the lookup settled.
    let wanted = settled.branch.clone();
    // A source-git project settles nothing by being there: a release's
    // changes go to it only while it keeps a branch for the release up.
    // openssl's has one branch, which dist-git left behind years ago.
    let project = source.as_deref().unwrap_or_default();
    let source_heads = match &source {
        Some(project) => stream::source_heads(project, args.verbose)?,
        None => Vec::new(),
    };
    let state = |head: &stream::Head| {
        source
            .as_ref()
            .map(|_| stream::source_git(head, &source_heads))
    };
    let names = |heads: Vec<&stream::Head>| -> Vec<String> {
        heads.into_iter().map(|h| h.name.clone()).collect()
    };
    let (theirs, ours): (Vec<_>, Vec<_>) = heads
        .iter()
        .partition(|h| state(h) == Some(stream::SourceGit::Maintained));
    let (theirs, ours) = (names(theirs), names(ours));
    if wanted.is_none() && !theirs.is_empty() && !ours.is_empty() {
        say(
            args,
            &format!(
                "Left out: {}, which {package} maintains in source-git, at {}.\n",
                theirs.join(", "),
                stream::project_url(project)
            ),
        );
    }
    let branch = match (&wanted, ours.as_slice()) {
        (Some(wanted), _) => {
            let branch = stream::chosen_branch(&package, wanted, &names(heads.iter().collect()))?;
            if theirs.contains(&branch) {
                return Err(stream::source_git_refusal(&package, project, &[branch]));
            }
            branch
        }
        (None, []) if !theirs.is_empty() => {
            return Err(stream::source_git_refusal(&package, project, &theirs));
        }
        (None, []) => {
            return Err(format!(
                "{package} has no CentOS Stream branch that takes contributions"
            ));
        }
        // One branch, and none left out: there is nothing to choose.
        // With some left out the one remaining is still asked for, so
        // nobody is steered to a release they did not mean.
        (None, [only]) if theirs.is_empty() => {
            say(
                args,
                &format!("{package} has one CentOS Stream branch: {only}.\n"),
            );
            only.clone()
        }
        (None, several) => {
            let options: Vec<(&str, &str)> = several.iter().map(|b| (b.as_str(), "")).collect();
            let at = ask::flag_or_ask(None, "--branch", "which branch", interactive, || {
                ask::pick(
                    "Which CentOS Stream branch is the change for? (an issue is for one \
                     branch: run again for another)",
                    &options,
                )
            })?;
            several[at].clone()
        }
    };
    // Every branch settled on above is a release's own, such as `c10s`.
    let major = sandogasa_cbs::stream_major(&branch)
        .ok_or_else(|| format!("{branch} is not a CentOS Stream release's branch"))?;
    let mut outcome = Outcome {
        package: package.clone(),
        asked_for: (placed.typed != package).then(|| placed.typed.clone()),
        kind: kind.name().to_string(),
        branch: Some(branch.clone()),
        ..Default::default()
    };
    // A source-git project that does not carry the branch is said, so
    // the person can judge the call this made.
    let passed_over = heads
        .iter()
        .find(|h| h.name == branch)
        .and_then(state)
        .and_then(|state| stream::dist_git_note(&package, project, &branch, &state));
    if let Some(note) = passed_over {
        say(
            args,
            &format!("{}\n\n", sandogasa_cli::wrap_prefixed(&note, "", 78)),
        );
        outcome.notes.push(note);
    }

    let keys = match args.issue.as_slice() {
        [] => {
            // Not public after all, and the person took the path by
            // mail.
            let embargoed_cves = not_public(args, &cves, interactive)?;
            if !embargoed_cves.is_empty() {
                let unused = left_out(args);
                if !unused.is_empty() {
                    let flags: String = unused.iter().map(|f| format!("  {f}\n")).collect();
                    say(
                        args,
                        &format!(
                            "Left out, as a report by mail files no issue and forks \
                             nothing:\n{flags}\n"
                        ),
                    );
                }
                let about = (package, Some(branch));
                // Those already public are not what the report is about.
                return embargoed(args, env, interactive, about, &embargoed_cves, text);
            }
            outcome.cves = cves.clone();
            issue_for(
                args,
                interactive,
                &login,
                (&package, &branch, major, settled.assumed),
                (kind, &cves),
                text,
                &mut outcome,
            )?
        }
        said => {
            let mut keys: Vec<String> = Vec::new();
            for key in said {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
            keys
        }
    };
    if keys.is_empty() {
        return Ok(outcome);
    }
    let site = jira::site();
    outcome.issue_urls = keys.iter().map(|k| browse_url(&site, k)).collect();
    outcome.issues = keys.clone();
    say(
        args,
        &match outcome.issue_urls.as_slice() {
            [one] => format!("\nThe issue for the merge request: {one}\n"),
            urls => format!(
                "\nThe issues for the merge request:\n{}",
                urls.iter().map(|u| format!("  {u}\n")).collect::<String>()
            ),
        },
    );

    let fork = prep::wanted(args.fork, args.no_fork, args.yes, interactive, || {
        ask::yes_no(
            &format!("Fork {package} into your GitLab namespace and check it out in ./{package}?"),
            false,
        )
    })?;
    // Under --json a dry run has nothing to show: the commands are in
    // the steps.
    if fork && !(args.json && args.dry_run) {
        let ui = sandogasa_cli::explain::Ui {
            explain: args.explain,
            dry_run: args.dry_run,
            quiet: args.json,
        };
        // The work branch is named after the first issue.
        match prep::run(&ui, &env.prep, &env.cwd, &package, &branch, &keys[0]) {
            Ok(prepared) => outcome.prepared = prepared,
            Err(e) => {
                eprintln!("warning: {e}; the steps below do it by hand");
                outcome.prepare_error = Some(e);
            }
        }
    }
    let steps = guide::steps(
        kind,
        &package,
        &branch,
        &keys,
        outcome.prepared.as_ref(),
        env.has_centpkg,
    );
    say(
        args,
        &format!("\nNext, the merge request:\n\n{}", guide::render(&steps)),
    );
    Ok(outcome)
}

/// Which of `cves`, which a security fix names as public, are not:
/// none, or those the person, asked, took the path by mail for; an error when one is not and nobody could be
/// asked, or when no source could say: an issue is public, so nothing
/// is searched or drafted for a CVE that may not be. With no CVE there
/// is nothing to ask.
fn not_public(args: &RunArgs, cves: &[String], interactive: bool) -> Result<Vec<String>, String> {
    if cves.is_empty() {
        return Ok(Vec::new());
    }
    let agree = |many: usize| match many {
        1 => ("is", "it"),
        _ => ("are", "them"),
    };
    let (named, (is, _)) = (cves.join(", "), agree(cves.len()));
    progress(args, &format!("Checking that {named} {is} public"));
    if args.verbose {
        eprintln!("[centos-contribute] asking Red Hat and cve.org whether {named} {is} public");
    }
    // Held back: Red Hat knows it, with its disclosure still to come.
    // Unknown: no source has it, which an id that is reserved and one
    // that was mistyped have in common.
    let (mut held, mut unknown): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for (cve, answer) in cves.iter().zip(disclosed(cves)?) {
        match answer {
            Ok(Record::Public) => {}
            Ok(Record::Missing) => unknown.push(cve),
            // Pending, and any state the check comes to tell apart:
            // only a public one is searched and drafted for.
            Ok(_) => held.push(cve),
            Err(e) => {
                return Err(format!(
                    "cannot tell whether {cve} is public ({e}), so nothing was searched or \
                     drafted; try again, or use --embargoed if it is not public"
                ));
            }
        }
    }
    if held.is_empty() && unknown.is_empty() {
        return Ok(Vec::new());
    }
    let mut why = String::new();
    if !held.is_empty() {
        let (named, (is, it)) = (held.join(", "), agree(held.len()));
        why.push_str(&format!(
            "{named} {is} not public yet: Red Hat's security data has {it} with a \
             disclosure date still to come, or none. "
        ));
    }
    if !unknown.is_empty() {
        let (named, (_, it)) = (unknown.join(", "), agree(unknown.len()));
        why.push_str(&format!(
            "No source has a record of {named}: neither Red Hat's security data nor \
             cve.org has published {it}, as for an id that is mistyped, or one that is \
             reserved and not public yet. "
        ));
    }
    why.push_str("An issue would be public, so nothing was searched or drafted.");
    // An id nobody knows is checked before it is taken for an embargo:
    // a typing mistake is the likelier reason.
    let by_mail = "report it to Red Hat Product Security by mail";
    if !interactive {
        return Err(match unknown.is_empty() {
            true => format!("{why} Use --embargoed to {by_mail}"),
            false => format!(
                "{why} Check what was typed; for an issue that is not public yet, use \
                 --embargoed to {by_mail}"
            ),
        });
    }
    println!("{}", sandogasa_cli::wrap_prefixed(&why, "", 78));
    let (question, default) = match unknown.is_empty() {
        true => (
            "Report it to Red Hat Product Security by mail instead?",
            true,
        ),
        false => (
            "Report it to Red Hat Product Security by mail instead, as an issue that is \
             not public yet?",
            false,
        ),
    };
    if ask::yes_no(question, default).map_err(|e| e.to_string())? {
        return Ok([held, unknown]
            .concat()
            .into_iter()
            .map(String::from)
            .collect());
    }
    Err(match unknown.as_slice() {
        [] => {
            let (named, (is, _)) = (held.join(", "), agree(held.len()));
            format!("{named} {is} not public yet: nothing was filed")
        }
        unknown => format!(
            "no source has a record of {}: nothing was filed",
            unknown.join(", ")
        ),
    })
}

/// What Red Hat and cve.org say of each of `cves`, in their order:
/// whether it is public, or why nobody could say. They are asked
/// together, [`CVE_JOBS`] at a time, and each source has
/// [`CVE_TIMEOUT`] to answer.
fn disclosed(cves: &[String]) -> Result<Vec<Result<Record, String>>, String> {
    let endpoints = cve_endpoints();
    let http = sandogasa_cli::http::builder(USER_AGENT)
        .timeout(CVE_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    sandogasa_cli::block_on(async {
        let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(CVE_JOBS));
        let tasks: Vec<_> = cves
            .iter()
            .map(|cve| {
                let (http, endpoints, permits, cve) = (
                    http.clone(),
                    endpoints.clone(),
                    permits.clone(),
                    cve.clone(),
                );
                tokio::spawn(async move {
                    let _permit = permits.acquire_owned().await;
                    sandogasa_cve::disclosure::record(&http, &cve, &endpoints)
                        .await
                        .map_err(|e| e.to_string())
                })
            })
            .collect();
        let mut answers = Vec::with_capacity(tasks.len());
        for task in tasks {
            answers.push(task.await.unwrap_or_else(|e| Err(e.to_string())));
        }
        answers
    })
}

/// Why the search for open issues failed with `error`. A login Jira
/// refused, with the status `refused` (`403 Forbidden`), is said to be
/// that, with what replaces it: the HTTP error alone names neither.
fn search_failure(
    refused: Option<&str>,
    error: &dyn std::fmt::Display,
    login: &(Option<String>, Option<String>),
) -> String {
    match (refused, login) {
        (Some(status), (email, Some(_))) => {
            let whose = email
                .as_ref()
                .map(|e| format!(" for {e}"))
                .unwrap_or_default();
            format!(
                "Red Hat's Jira refused the login{whose} ({status}): the token may have \
                 expired or been revoked. `{SET_UP}` checks it and takes a new one. Nothing \
                 was searched or filed."
            )
        }
        _ => format!("cannot search Red Hat's Jira: {error}"),
    }
}

/// The issues the contribution goes under: for a security fix, the
/// one each CVE has on the release already, and the draft for the rest
/// once filed; otherwise one the person picks of those found, or the
/// draft once filed. Empty when a draft was shown and not filed, with
/// how to file it by hand said.
///
/// `assumed` says that nothing confirmed that `package` is the source
/// package the release builds, such as when the lookup failed. A name
/// can be wrong and still have a branch there, as `zlib` has in c10s, so
/// only the person filing can answer for it, and `--file` does not.
fn issue_for(
    args: &RunArgs,
    interactive: bool,
    login: &(Option<String>, Option<String>),
    (package, branch, major, assumed): (&str, &str, u32, bool),
    (kind, cves): (Kind, &[String]),
    text: Option<String>,
    outcome: &mut Outcome,
) -> Result<Vec<String>, String> {
    let client = jira::client(login)?;
    let logged_in = login.1.is_some();
    let site = jira::site();
    let who = if logged_in {
        "logged in"
    } else {
        "anonymously"
    };
    let mut what = Search::new(package, major);
    what.logged_in = logged_in;
    what.set_up = Some(SET_UP);
    what.site = &site;
    progress(args, &format!("Searching {PROJECT} for open issues"));
    let lookups = sandogasa_cli::block_on(search(&client, &what, cves, |jql| {
        if args.verbose {
            eprintln!("[centos-contribute] searching {PROJECT} {who}: {jql}");
        }
    }))?
    .map_err(|e| {
        let refused = e.status().filter(|s| matches!(s.as_u16(), 401 | 403));
        search_failure(refused.map(|s| s.to_string()).as_deref(), &e, login)
    })?;
    let mut here: Vec<String> = Vec::new();
    for issue in lookups.iter().flat_map(|l| &l.here) {
        if !here.contains(&issue.key) {
            here.push(issue.key.clone());
        }
    }
    outcome.found = here.clone();

    // A CVE has one issue per release: one that is open is the one. An
    // issue may track several of the CVEs, and is named once.
    let covered: Vec<(&str, &str)> = lookups
        .iter()
        .filter_map(|l| Some((l.cve.as_deref()?, l.here.first()?.key.as_str())))
        .collect();
    let uncovered: Vec<&str> = lookups
        .iter()
        .filter(|l| l.here.is_empty())
        .filter_map(|l| l.cve.as_deref())
        .collect();
    let mut keys: Vec<String> = Vec::new();
    for (_, key) in &covered {
        if !keys.iter().any(|k| k == key) {
            keys.push(key.to_string());
        }
    }
    let tracked = tracked_report(&covered, &uncovered, branch);
    if !cves.is_empty() && uncovered.is_empty() {
        say(args, &render_search(&what, branch, &lookups, &[]));
        say(args, &tracked);
        return Ok(keys);
    }

    let drafted = match uncovered.as_slice() {
        // A change that names no CVE is drafted from the person's own
        // words, so what the search found is shown before they are
        // asked for: one of the issues may be this very thing.
        [] => {
            let mut notes = Vec::new();
            if !here.is_empty() {
                notes.push(
                    "without a CVE there is nothing to match an issue on: the open issues \
                     above are only possibly related, so check them before filing"
                        .to_string(),
                );
            }
            say(args, &render_search(&what, branch, &lookups, &notes));
            if !here.is_empty() && interactive {
                let chosen = ask::line_until(
                    "Is one of these the same issue? Its key to use it, or Enter to go on \
                     with a new one: ",
                    |answer| match answer.trim() {
                        "" => Ok(None),
                        key => match here.iter().find(|k| k.eq_ignore_ascii_case(key)) {
                            Some(k) => Ok(Some(k.clone())),
                            None => Err(format!("{key} is not one of: {}", here.join(", "))),
                        },
                    },
                )
                .map_err(|e| e.to_string())?;
                if let Some(chosen) = chosen {
                    return Ok(vec![chosen]);
                }
            }
            let mut drafted = plain_draft(args, interactive, package, kind, text)?;
            drafted.notes = notes;
            drafted
        }
        // The CVEs' own sources draft the rest, and say what the search
        // left open.
        rest => {
            let drafted = cve_draft(args, interactive, &what, rest, text)?;
            say(
                args,
                &render_search(&what, branch, &lookups, &drafted.notes),
            );
            say(args, &tracked);
            drafted
        }
    };

    let mut issue = NewIssue::new(PROJECT, "Bug", &drafted.summary);
    issue.components = vec![package.to_string()];
    issue.versions = vec![affected_version(major)];
    issue.priority = drafted.priority.clone();
    issue.description = drafted.description.clone();
    if args.verbose {
        eprintln!("[centos-contribute] reading {PROJECT}'s create metadata for Bug");
    }
    let mut checks = sandogasa_cli::block_on(check_against_metadata(&client, &issue, SET_UP))?;
    let unconfirmed =
        format!("nothing confirmed that CentOS Stream builds {branch}'s package from {package}");
    if assumed {
        checks.push(format!("{unconfirmed}: check that before filing"));
    }
    say(args, "Draft, exactly as it would be filed:\n\n");
    say(
        args,
        &render_draft(&issue, drafted.priority_note.as_deref()),
    );
    for check in &checks {
        say(args, &format!("  ! {check}\n"));
    }
    outcome.notes.extend(drafted.notes);
    outcome.draft = Some(issue.to_json()["fields"].clone());
    outcome.draft_cves = uncovered.iter().map(|c| c.to_string()).collect();
    outcome.priority_from = drafted.priority_note;
    outcome.checks = checks;

    // The issues found go with the one filed by hand: the merge request
    // names them all.
    let found: String = keys.iter().map(|k| format!(" --issue {k}")).collect();
    let come_back = format!(
        "centos-contribute contribute --package {package} --type {} --branch {branch}{found} \
         --issue {PROJECT}-<number>",
        kind.name(),
    );
    let link = jira::create_link(major);
    let by_hand = by_hand(&link, &come_back);
    let not_filed = |why: &str| {
        say(args, &format!("\nNot filed: {why}.\n{by_hand}"));
        Ok(Vec::new())
    };
    if args.dry_run {
        return not_filed("--dry-run files nothing");
    }
    if !logged_in {
        return not_filed(&jira::no_login());
    }
    if args.yes && args.file && assumed {
        return Err(format!(
            "{unconfirmed}, and an issue cannot be taken back, so --file did not file it. \
             Run without --yes to be asked, or again once the package can be looked up.\n{by_hand}"
        ));
    }
    let go = match (args.yes, interactive) {
        (true, _) => args.file,
        (false, true) => ask::yes_no(
            "\nFile this issue? It cannot be edited afterwards, only commented on",
            false,
        )
        .map_err(|e| e.to_string())?,
        (false, false) => false,
    };
    if !go {
        return not_filed(match interactive && !args.yes {
            true => "you said no",
            false => "pass --file with --yes to file without being asked",
        });
    }
    if args.verbose {
        eprintln!("[centos-contribute] filing the issue in {PROJECT}");
    }
    let created = sandogasa_cli::block_on(client.try_create_issue(&issue))?
        .map_err(|e| filing_failure(&e, &link, &come_back))?;
    say(
        args,
        &format!("\nFiled {}\n", browse_url(&site, &created.key)),
    );
    outcome.filed = Some(created.key.clone());
    keys.push(created.key);
    Ok(keys)
}

/// What to say when filing failed with `error`. The draft is said not
/// to have been filed only where that is certain: an issue cannot be
/// taken back, and one filed by hand after a request that went through
/// all the same would be a second one. Otherwise the person is sent to
/// look for it first, among the issues they reported today. `link` is
/// the page that files the draft by hand, and `come_back` the command
/// that takes an issue's key.
fn filing_failure(error: &CreateError, link: &str, come_back: &str) -> String {
    let said = sandogasa_rhel_jira::issue::filing_failure(error);
    if !error.may_have_filed() {
        return format!("{said}{}", by_hand(link, come_back));
    }
    format!(
        "{said}When it is there, come back with its key for the merge request steps:\n    \
         {come_back}\nOnly when it is not there, file it by hand: {link}\n"
    )
}

/// How to file a draft by hand, at `link`, and the command to come
/// back with for the steps, `come_back`.
fn by_hand(link: &str, come_back: &str) -> String {
    format!(
        "To file it by hand: {link}\nThen come back for the merge request steps:\n    \
         {come_back}\n"
    )
}

/// What the search settled for a security fix: the issue each CVE has
/// on the branch's release already (`covered`, a CVE and its issue),
/// and what that leaves to file for the CVEs with none (`uncovered`).
/// Empty for a contribution that names no CVE.
fn tracked_report(covered: &[(&str, &str)], uncovered: &[&str], branch: &str) -> String {
    let mut out = String::new();
    for (cve, key) in covered {
        out.push_str(&format!("{key} tracks {cve} on {branch} already.\n"));
    }
    match (covered, uncovered) {
        ([], _) => {}
        (_, []) => out.push_str("Nothing is filed.\n"),
        (_, rest) => out.push_str(&format!(
            "The draft is for what has no issue yet: {}.\n",
            rest.join(", ")
        )),
    }
    out
}

/// A draft's parts that differ by kind.
struct Drafted {
    summary: String,
    description: String,
    priority: Option<String>,
    priority_note: Option<String>,
    notes: Vec<String>,
}

/// The draft for public CVEs, one issue covering them: a summary (one
/// CVE's title names it; several take the person's), a priority from
/// the most severe, and what each source says of each in the
/// description, after the person's own text.
fn cve_draft(
    args: &RunArgs,
    interactive: bool,
    what: &Search<'_>,
    cves: &[&str],
    text: Option<String>,
) -> Result<Drafted, String> {
    let (package, major) = (what.package, what.major);
    let named = cves.join(", ");
    // A single CVE can name the issue; several need a person to. Said
    // before the sources are read, which takes a while, not after.
    let unnamed =
        format!("one issue covers {named}, and no one CVE's title names a fix for them all");
    if cves.len() > 1 && args.summary.is_none() && !interactive {
        return Err(format!("{unnamed}; pass --summary to draft an issue"));
    }
    progress(
        args,
        &format!("Reading what Red Hat, NVD, cve.org and GitHub say of {named}"),
    );
    let facts = sandogasa_cli::block_on(cves_facts(
        cves,
        &mut nvd_cache(args.verbose),
        &cve_lookup(args.verbose),
    ))?;
    let listed = |which: &dyn Fn(usize) -> bool| -> Vec<&str> {
        (0..cves.len())
            .filter(|&at| which(at))
            .map(|at| cves[at])
            .collect()
    };
    let rejected = listed(&|at| facts[at].rejected);
    if !rejected.is_empty() {
        return Err(format!(
            "cve.org lists {} as rejected: its CNA withdrew the id, so there is no \
             vulnerability to file an issue for; check the id",
            rejected.join(", ")
        ));
    }
    let states: Vec<Option<RhelState>> = facts
        .iter()
        .map(|f| {
            f.redhat
                .as_deref()
                .and_then(|json| rhel_state(json, package, major))
        })
        .collect();
    // The CVEs Red Hat assesses as not applicable to this release:
    // still fixed and described, but not what the priority is set by.
    let not_applicable = listed(&|at| states[at].as_ref().is_some_and(RhelState::not_applicable));
    let pairs: Vec<(&str, Option<&RhelState>)> = cves
        .iter()
        .copied()
        .zip(states.iter().map(Option::as_ref))
        .collect();
    let mut notes = empty_search_notes(what, &pairs);

    let (title, title_note) = match (cves, facts.as_slice()) {
        ([cve], [facts]) => cve_summary(package, cve, facts),
        _ => (None, None),
    };
    if args.summary.is_none() {
        notes.extend(title_note);
    }
    let mut parts = SummaryParts::new(package);
    parts.explicit = args.summary.as_deref();
    parts.cves = cves;
    parts.cve_title = title.as_deref();
    let summary = match summary_for(&parts) {
        Some(summary) => summary,
        None => {
            let why = match (cves, facts.as_slice()) {
                ([cve], [facts]) if facts.answered => {
                    format!("no source titles or describes {cve} (check the id)")
                }
                ([cve], _) => format!(
                    "none of Red Hat, NVD, cve.org or GitHub answered about {cve} (try \
                     again later)"
                ),
                _ => unnamed,
            };
            if !interactive {
                return Err(format!("{why}; pass --summary to draft an issue"));
            }
            println!("{}{}.", why[..1].to_uppercase(), &why[1..]);
            ask_summary(package, Kind::Security)?
        }
    };

    // Red Hat's own assessment is that it does not apply here: the
    // package's maintainer reads why it does first.
    let (it_applies, applies) = match not_applicable.as_slice() {
        [_] => ("it applies", "applies"),
        _ => ("they apply", "apply"),
    };
    let text = match text {
        None if !not_applicable.is_empty() && interactive => Some(
            ask::text(&format!(
                "Red Hat assesses {} as not applicable to RHEL {major}. Say why {it_applies} \
                 here: the package's maintainer reads that first.",
                not_applicable.join(", ")
            ))
            .map_err(|e| e.to_string())?,
        ),
        None if !not_applicable.is_empty() => {
            notes.push(format!(
                "say in --description why {} {applies} here: it is what Red Hat's \
                 maintainer reads first, and the issue cannot be edited once filed",
                not_applicable.join(", ")
            ));
            None
        }
        given => given,
    };
    let rated: Vec<(&str, &[Rating])> = cves
        .iter()
        .zip(&facts)
        .filter(|(cve, _)| !not_applicable.contains(cve))
        .map(|(cve, facts)| (*cve, facts.ratings.as_slice()))
        .collect();
    let confirm = |question: &str| ask::yes_no(question, false);
    let ask_priority = interactive && !args.yes;
    let (priority, note) = settle_priority(
        args.priority.as_deref(),
        strongest(&rated),
        ask_priority.then_some(&confirm as Confirm),
    )
    .map_err(|e| e.to_string())?;
    // The CVEs that apply first, as the ones the case rests on.
    let mut blocks: Vec<CveBlock> = cves
        .iter()
        .zip(&facts)
        .map(|(cve, facts)| {
            let mut block = CveBlock::new(cve, &facts.ratings);
            block.description = facts.description.as_deref();
            block.not_applicable_in = not_applicable.contains(cve).then_some(major);
            block
        })
        .collect();
    blocks.sort_by_key(|b| b.not_applicable_in.is_some());
    let text = with_upstream(text.as_deref(), &upstream(args, interactive)?);
    Ok(Drafted {
        summary,
        description: compose_description(text.as_deref(), &blocks, None),
        priority,
        priority_note: with_not_counted(note, &not_applicable, major),
        notes,
    })
}

/// The draft for a bug fix or an enhancement: the person's summary
/// (`RFE: ` in front for an enhancement, as Red Hat's read) and
/// description, with the upstream links after it.
fn plain_draft(
    args: &RunArgs,
    interactive: bool,
    package: &str,
    kind: Kind,
    text: Option<String>,
) -> Result<Drafted, String> {
    // Either one was measured as it is filed, where it was given.
    let summary = match &args.summary {
        Some(summary) => summary.clone(),
        None if interactive => ask_summary(package, kind)?,
        None => {
            return Err(
                "say the issue's one-line summary with --summary: without a terminal, or \
                 with --json, nothing is asked"
                    .to_string(),
            );
        }
    };
    let summary = as_filed(&summary, kind);
    let text = ask::flag_or_ask(
        text,
        "--description or --description-file",
        "what is wrong or wanted",
        interactive,
        || {
            ask::text(match kind {
                Kind::Enhancement => {
                    "Describe the improvement: what should change, and what it is needed for."
                }
                _ => {
                    "Describe the bug: what happens, what should happen instead, and how \
                     to reproduce it."
                }
            })
        },
    )?;
    if text.trim().is_empty() {
        return Err("an issue needs a description: Red Hat's maintainer decides on it".to_string());
    }
    let (priority, priority_note) =
        settle_priority(args.priority.as_deref(), None, None).map_err(|e| e.to_string())?;
    let text = with_upstream(Some(&text), &upstream(args, interactive)?);
    Ok(Drafted {
        summary,
        description: compose_description(text.as_deref(), &[], None),
        priority,
        priority_note,
        notes: Vec::new(),
    })
}

/// A summary typed at the terminal: one line, not empty, as long as
/// Jira takes for an issue of the `kind`.
fn ask_summary(package: &str, kind: Kind) -> Result<String, String> {
    ask::line_until(
        &format!("One-line summary (such as \"{package}: what is wrong\"): "),
        |answer| match answer.trim() {
            "" => Err("An issue needs a summary.".to_string()),
            s => fits(s, Some(kind), "That").map(|()| s.to_string()),
        },
    )
    .map_err(|e| e.to_string())
}

/// The upstream links for the description: `--upstream`'s, else the
/// one typed at a terminal, if any.
fn upstream(args: &RunArgs, interactive: bool) -> Result<Vec<String>, String> {
    if !args.upstream.is_empty() || !interactive {
        return Ok(args.upstream.clone());
    }
    let typed = ask::line(
        "Upstream commit, issue or merge request it comes from, if any (URL; Enter to skip): ",
    )
    .map_err(|e| e.to_string())?;
    Ok(Some(typed).filter(|t| !t.is_empty()).into_iter().collect())
}

/// Where the CVE sources are asked: their own addresses, or the
/// `CENTOS_CONTRIBUTE_*_BASE` variables that point a test at its local
/// server.
fn cve_endpoints() -> sandogasa_cve::sources::Endpoints {
    let var = |name: &str| std::env::var(name).ok();
    let mut e = sandogasa_cve::sources::Endpoints::default();
    if let Some(b) = var("CENTOS_CONTRIBUTE_REDHAT_BASE") {
        e = e.with_redhat(b);
    }
    if let Some(b) = var("CENTOS_CONTRIBUTE_CVEORG_BASE") {
        e = e.with_cveorg(b);
    }
    if let Some(b) = var("CENTOS_CONTRIBUTE_GITHUB_BASE") {
        e = e.with_github(b);
    }
    if let Some(b) = var("CENTOS_CONTRIBUTE_NVD_BASE") {
        e = e.with_nvd(b);
    }
    e
}

/// How the CVE sources are asked for this tool: under its name, at
/// [`cve_endpoints`], with `GITHUB_TOKEN` when it is set, which lifts
/// the rate limit of GitHub's advisory API.
pub(crate) fn cve_lookup(verbose: bool) -> CveLookup {
    CveLookup::new(TOOL, USER_AGENT)
        .with_endpoints(cve_endpoints())
        .with_github_token(std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty()))
        .verbose(verbose)
}

/// NVD's client: its own service, at its unauthenticated pace (one CVE
/// is one request), or a test's at `CENTOS_CONTRIBUTE_NVD_BASE`, whose
/// answers stay out of the person's cache.
pub(crate) fn nvd_cache(verbose: bool) -> Nvd {
    match std::env::var("CENTOS_CONTRIBUTE_NVD_BASE") {
        Ok(base) => sandogasa_cve::NvdCache::with(
            sandogasa_nvd::NvdClient::with_base_url(&format!(
                "{}/rest/json/cves/2.0",
                base.trim_end_matches('/')
            )),
            sandogasa_cli::cache::DiskCache::at(None, false, None),
            sandogasa_cve::cache::NVD_BACKOFF,
            verbose,
        )
        .with_interval(std::time::Duration::from_millis(50)),
        Err(_) => sandogasa_cve::NvdCache::new(TOOL, String::new(), verbose, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_config::test_support::{Answers, EnvGuard};
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path, query_param_contains};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::source::tests::{Repositories, fake_rpm};
    use crate::stream::tests::{mount_heads, mount_package, mount_project, mount_source_git};

    const CVE: &str = "CVE-2026-70001";
    /// A second one, for a fix for several.
    const OTHER: &str = "CVE-2026-70002";

    /// A local server standing in for GitLab, Jira and the CVE sources,
    /// with the tool pointed at it and at empty config and cache
    /// directories, logged in to Jira when `token` is given.
    struct World {
        server: MockServer,
        home: tempfile::TempDir,
        _env: EnvGuard,
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        sandogasa_cli::block_on(future).unwrap()
    }

    fn world(token: Option<&str>) -> World {
        let server = block_on(MockServer::start());
        crate::jira::tests::forget_tokens(&server.uri());
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config").display().to_string();
        let cache = home.path().join("cache").display().to_string();
        let uri = server.uri();
        let mut vars = vec![
            ("CENTOS_CONTRIBUTE_JIRA_BASE", uri.as_str()),
            ("CENTOS_CONTRIBUTE_GITLAB_BASE", uri.as_str()),
            ("CENTOS_CONTRIBUTE_REDHAT_BASE", uri.as_str()),
            ("CENTOS_CONTRIBUTE_CVEORG_BASE", uri.as_str()),
            ("CENTOS_CONTRIBUTE_NVD_BASE", uri.as_str()),
            ("CENTOS_CONTRIBUTE_GITHUB_BASE", uri.as_str()),
            ("XDG_CONFIG_HOME", config.as_str()),
            ("XDG_CACHE_HOME", cache.as_str()),
        ];
        let mut unset = vec!["JIRA_EMAIL", "GITHUB_TOKEN"];
        match token {
            Some(t) => vars.push(("JIRA_TOKEN", t)),
            None => unset.push("JIRA_TOKEN"),
        }
        let env = EnvGuard::new(&vars).unset(&unset);
        block_on(async {
            mount_source_git(
                &server,
                &[
                    "redhat/centos-stream/src/qemu-kvm",
                    "redhat/centos-stream/src/openssl",
                    "redhat/centos-stream/src/sgabios",
                    "redhat/centos-stream/src/kernel/centos-stream-10",
                ],
            )
            .await;
            mount_package(&server, "zlib", &["c8s", "c9s", "c10s", "main"]).await;
        });
        World {
            server,
            home,
            _env: env,
        }
    }

    impl World {
        /// Where a run happens: at a terminal or not, with the fake
        /// `centpkg` and `git`, and no `gpg` or mail client.
        fn env(&self, terminal: bool) -> Env {
            let work = self.home.path().join("work");
            std::fs::create_dir_all(&work).unwrap();
            Env {
                terminal,
                cwd: work,
                prep: crate::prep::tests::fake_tools(self.home.path(), false),
                mail: embargo::Tools {
                    gpg: None,
                    xdg_email: None,
                    key_url: format!("{}/key.txt", self.server.uri()),
                    cache_dir: Some(self.home.path().join("cache").join(TOOL)),
                    desktop: false,
                },
                has_centpkg: true,
                rpm: None,
                lookup: None,
            }
        }

        /// A package with a source-git project: when each branch of
        /// its dist-git repository last changed, and each of the
        /// source-git project's.
        fn source_git(&self, package: &str, dist: &[(&str, &str)], source: &[(&str, &str)]) {
            block_on(async {
                mount_project(&self.server, package).await;
                mount_heads(&self.server, &format!("rpms/{package}"), dist).await;
                mount_heads(&self.server, &format!("src/{package}"), source).await;
            });
        }

        /// Answer every Jira search with `issues`.
        fn search(&self, issues: serde_json::Value) {
            block_on(
                Mock::given(method("GET"))
                    .and(path("/rest/api/2/search/jql"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"issues": issues, "isLast": true})),
                    )
                    .mount(&self.server),
            );
        }

        /// File an issue whose fields include `fields` as `key`, once.
        fn files(&self, fields: serde_json::Value, key: &str) {
            block_on(
                Mock::given(method("POST"))
                    .and(path("/rest/api/2/issue"))
                    .and(body_partial_json(json!({"fields": fields})))
                    .respond_with(
                        ResponseTemplate::new(201).set_body_json(json!({"id": "1", "key": key})),
                    )
                    .expect(1)
                    .mount(&self.server),
            );
        }

        /// Answer the Jira search for `cve` with `issues`.
        fn search_for(&self, cve: &str, issues: serde_json::Value) {
            block_on(
                Mock::given(method("GET"))
                    .and(path("/rest/api/2/search/jql"))
                    .and(query_param_contains("jql", cve))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"issues": issues, "isLast": true})),
                    )
                    .mount(&self.server),
            );
        }

        /// The CVE sources' answers for a public [`CVE`]: Red Hat's
        /// record (`redhat`), and nothing more from the others.
        fn public_cve(&self, redhat: serde_json::Value) {
            self.public(CVE, redhat);
        }

        /// The same for any `cve`.
        fn public(&self, cve: &str, redhat: serde_json::Value) {
            block_on(async {
                Mock::given(method("GET"))
                    .and(path(format!("/hydra/rest/securitydata/cve/{cve}.json")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(redhat))
                    .mount(&self.server)
                    .await;
                Mock::given(method("GET"))
                    .and(path(format!("/api/cve/{cve}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(
                        json!({"cveMetadata": {"cveId": cve, "state": "PUBLISHED"}}),
                    ))
                    .mount(&self.server)
                    .await;
                Mock::given(method("GET"))
                    .and(path("/rest/json/cves/2.0"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"totalResults": 0, "vulnerabilities": []})),
                    )
                    .mount(&self.server)
                    .await;
                Mock::given(method("GET"))
                    .and(path("/advisories"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                    .mount(&self.server)
                    .await;
            });
        }

        /// No source has a record of `cve`: Red Hat's own word that it
        /// has none, and cve.org's.
        fn unknown(&self, cve: &str) {
            block_on(async {
                Mock::given(method("GET"))
                    .and(path(format!("/hydra/rest/securitydata/cve/{cve}.json")))
                    .respond_with(
                        ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})),
                    )
                    .mount(&self.server)
                    .await;
                Mock::given(method("GET"))
                    .and(path(format!("/api/cve/{cve}")))
                    .respond_with(
                        ResponseTemplate::new(404)
                            .set_body_json(json!({"error": "CVE_RECORD_DNE"})),
                    )
                    .mount(&self.server)
                    .await;
            });
        }

        /// Red Hat has a record of `cve` that names no disclosure date.
        fn held(&self, cve: &str) {
            block_on(
                Mock::given(method("GET"))
                    .and(path(format!("/hydra/rest/securitydata/cve/{cve}.json")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": cve})))
                    .mount(&self.server),
            );
        }

        /// The paths of the requests the server got, in order.
        fn asked(&self) -> Vec<String> {
            block_on(self.server.received_requests())
                .unwrap()
                .iter()
                .map(|r| format!("{} {}", r.method, r.url.path()))
                .collect()
        }

        fn posted(&self) -> usize {
            self.asked()
                .iter()
                .filter(|r| r.starts_with("POST"))
                .count()
        }
    }

    /// An open issue as Jira's search answers it.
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

    /// The flags of a bug fix to zlib on c10s, drafted in full.
    fn bugfix() -> RunArgs {
        RunArgs {
            package: Some("zlib".to_string()),
            kind: Some(Kind::Bugfix),
            branch: Some("c10s".to_string()),
            summary: Some("zlib: inflate() crashes on an empty window".to_string()),
            description: Some("It crashes.".to_string()),
            no_fork: true,
            ..Default::default()
        }
    }

    /// The flags of a fix for [`CVE`] in zlib on c10s.
    fn cve_fix() -> RunArgs {
        RunArgs {
            package: Some("zlib".to_string()),
            kind: Some(Kind::Security),
            branch: Some("c10s".to_string()),
            cve: vec![CVE.to_string()],
            no_fork: true,
            ..Default::default()
        }
    }

    #[derive(clap::Parser)]
    struct Parsed {
        #[command(flatten)]
        run: RunArgs,
    }

    #[test]
    fn the_flags_parse_and_refuse_what_cannot_go_together() {
        use clap::Parser;
        let parsed = Parsed::try_parse_from([
            "x",
            "--package",
            " zlib ",
            "--type",
            "security",
            "--cve",
            "cve-2026-70001,CVE-2026-70002",
            "--cve",
            "CVE-2026-70003",
            "--arch",
            " testarch ",
            "-y",
        ])
        .unwrap()
        .run;
        assert_eq!(parsed.package.as_deref(), Some("zlib"));
        assert_eq!(parsed.kind, Some(Kind::Security));
        assert_eq!(parsed.cve, [CVE, OTHER, "CVE-2026-70003"]);
        // An architecture no host has: the flag takes any one's name.
        assert_eq!(parsed.arch.as_deref(), Some("testarch"));
        assert!(parsed.yes && !parsed.embargoed);
        let issues = ["x", "--issue", "rhel-12", "--issue", "RHEL-13,rhel-14"];
        let parsed = Parsed::try_parse_from(issues).unwrap().run;
        assert_eq!(parsed.issue, ["RHEL-12", "RHEL-13", "RHEL-14"]);
        let parsed = Parsed::try_parse_from(["x", "--embargoed", "--impact", "much"])
            .unwrap()
            .run;
        assert!(parsed.embargoed && parsed.kind.is_none());
        for bad in [
            vec!["x", "--type", "cve"],
            vec!["x", "--type", "embargoed"],
            vec!["x", "--cve", "CVE-1"],
            vec!["x", "--cve", "CVE-2026-70001,nope"],
            vec!["x", "--issue", "FEDORA-1"],
            vec!["x", "--issue", "RHEL-"],
            vec!["x", "--package", "two words"],
            vec!["x", "--priority", "Blocker"],
            // What a draft is made from has no use with an issue that
            // exists already.
            vec!["x", "--issue", "RHEL-1", "--file"],
            vec!["x", "--issue", "RHEL-1", "--summary", "s"],
            vec!["x", "--issue", "RHEL-1", "--cve", "CVE-2026-70001"],
            vec!["x", "--issue", "RHEL-1", "--description", "d"],
            vec!["x", "--issue", "RHEL-1", "--description-file", "f"],
            // What a build's name ends in is not always an architecture
            // with repositories.
            vec!["x", "--arch", "noarch"],
            vec!["x", "--arch", "src"],
            vec!["x", "--arch", "two words"],
            vec!["x", "--arch", ""],
            vec!["x", "--file", "--dry-run"],
            vec!["x", "--fork", "--no-fork"],
            vec!["x", "--encrypt", "--no-encrypt"],
            vec!["x", "--description", "d", "--description-file", "f"],
            vec!["x", "--explain", "--json"],
        ] {
            assert!(Parsed::try_parse_from(&bad).is_err(), "{bad:?}");
        }
        assert!(cve_id("CVE-2026-1234 and more").is_err());
        assert!(issue_key("RHEL-12a").is_err());
        let err = arch("nosrc").unwrap_err();
        assert!(
            err.starts_with("'nosrc' has no repositories of its own"),
            "{err}"
        );
        assert_eq!(
            arch("a/b").unwrap_err(),
            "'a/b' is not an architecture (such as x86_64 or aarch64)"
        );
    }

    #[test]
    fn several_cves_are_typed_on_one_line_each_named_once() {
        assert_eq!(cve_ids(&format!(" {CVE} ")).unwrap(), [CVE]);
        assert_eq!(
            cve_ids(&format!("{CVE}, cve-2026-70002  {CVE},{OTHER}")).unwrap(),
            [CVE, OTHER]
        );
        let err = cve_ids(&format!("{CVE} and {OTHER}")).unwrap_err();
        assert!(err.starts_with("'and' is not a CVE id"), "{err}");
        // None says where a security fix with no CVE goes.
        for none in ["", " , "] {
            let err = cve_ids(none).unwrap_err();
            assert!(err.contains("is embargoed"), "{err}");
            assert!(err.ends_with("is a bug fix (--type bugfix)."), "{err}");
        }
    }

    #[test]
    fn what_a_search_settled_for_each_cve_is_said() {
        assert_eq!(tracked_report(&[], &[], "c10s"), "");
        assert_eq!(tracked_report(&[], &[CVE], "c10s"), "");
        assert_eq!(
            tracked_report(&[(CVE, "RHEL-41")], &[], "c10s"),
            format!("RHEL-41 tracks {CVE} on c10s already.\nNothing is filed.\n")
        );
        assert_eq!(
            tracked_report(&[(CVE, "RHEL-41")], &[OTHER], "c9s"),
            format!(
                "RHEL-41 tracks {CVE} on c9s already.\nThe draft is for what has no issue \
                 yet: {OTHER}.\n"
            )
        );
    }

    #[test]
    #[serial_test::serial]
    fn what_cannot_work_is_refused_before_anything_is_asked_or_looked_up() {
        let world = world(None);
        let env = world.env(false);
        let refused = |args: RunArgs| run(&args, &env).unwrap_err();
        // A flag of another kind.
        let err = refused(RunArgs {
            cve: vec![CVE.to_string()],
            ..bugfix()
        });
        assert_eq!(err, "--cve belongs to --type security, not --type bugfix");
        let err = refused(RunArgs {
            embargoed: true,
            summary: None,
            ..bugfix()
        });
        assert_eq!(
            err,
            "--embargoed belongs to --type security, not --type bugfix"
        );
        // Nothing public goes with an issue that is not, whether or
        // not --type says it is a security fix.
        let embargoed = RunArgs {
            kind: None,
            embargoed: true,
            summary: None,
            ..bugfix()
        };
        let err = refused(RunArgs {
            no_fork: false,
            fork: true,
            ..embargoed.clone()
        });
        assert!(
            err.starts_with("--fork does not go with an embargoed report (--embargoed)"),
            "{err}"
        );
        let err = refused(RunArgs {
            issue: vec!["RHEL-1".to_string()],
            ..embargoed.clone()
        });
        assert!(err.starts_with("--issue is about a Jira issue"), "{err}");
        let err = refused(RunArgs {
            kind: Some(Kind::Security),
            embargoed: false,
            cve: vec![CVE.to_string()],
            report: ReportArgs {
                impact: Some("much".to_string()),
                ..Default::default()
            },
            ..embargoed
        });
        assert!(err.starts_with("--cve does not go with --impact"), "{err}");
        // A security fix says whether its issue is public.
        let err = refused(RunArgs {
            kind: Some(Kind::Security),
            summary: None,
            ..bugfix()
        });
        assert!(
            err.starts_with("say whether the security issue is public: --cve with"),
            "{err}"
        );
        // A summary Jira would refuse.
        let err = refused(RunArgs {
            summary: Some("s".repeat(256)),
            ..bugfix()
        });
        assert_eq!(err, "--summary is 256 characters; Jira takes at most 255");
        // Filing with nobody to confirm, and with no login.
        let err = refused(RunArgs {
            file: true,
            ..bugfix()
        });
        assert_eq!(
            err,
            "filing needs a terminal to confirm at, or --yes with --file"
        );
        let err = refused(RunArgs {
            file: true,
            yes: true,
            ..bugfix()
        });
        assert!(err.starts_with("--file needs a Jira login"), "{err}");
        // A description file that is not there.
        let err = refused(RunArgs {
            description: None,
            description_file: Some("/nonexistent/description".into()),
            ..bugfix()
        });
        assert!(err.starts_with("cannot read --description-file"), "{err}");
        // What nobody can be asked for names its flag, also under
        // --json at a terminal.
        let err = refused(RunArgs {
            package: None,
            ..bugfix()
        });
        assert!(err.starts_with("say which package with --package"), "{err}");
        let at_terminal = world.env(true);
        let err = run(
            &RunArgs {
                kind: None,
                json: true,
                ..bugfix()
            },
            &at_terminal,
        )
        .unwrap_err();
        assert!(
            err.starts_with("say what kind of contribution with --type"),
            "{err}"
        );
        assert!(world.asked().is_empty(), "{:?}", world.asked());
    }

    #[test]
    #[serial_test::serial]
    fn a_package_or_branch_centos_stream_lacks_is_refused() {
        let world = world(Some("tok"));
        let env = world.env(false);
        let refused = |args: RunArgs| run(&args, &env).unwrap_err();
        let err = refused(RunArgs {
            package: Some("nope".to_string()),
            ..bugfix()
        });
        assert!(
            err.starts_with("CentOS Stream has no package nope: there is no http"),
            "{err}"
        );
        // Nothing resolved the name, so it may be a binary package's.
        assert!(
            err.ends_with(
                "install fedrq (sudo dnf install fedrq) to have its source package found"
            ),
            "{err}"
        );
        // With fedrq there and its lookup failing, the name is taken
        // the same way, and installing fedrq is not the advice.
        let failing = Env {
            lookup: Some(Arc::new(Repositories::stream().failing("c10s"))),
            ..resolving(&world, false).0
        };
        let err = run(
            &RunArgs {
                package: Some("nope".to_string()),
                ..bugfix()
            },
            &failing,
        )
        .unwrap_err();
        assert!(
            err.starts_with("CentOS Stream has no package nope: there is no http"),
            "{err}"
        );
        assert!(
            err.ends_with(
                "if it is a binary package, name its source package (--package): no release \
                 could be asked which one that is"
            ),
            "{err}"
        );
        let err = refused(RunArgs {
            branch: Some("c8s".to_string()),
            ..bugfix()
        });
        assert!(err.starts_with("c8s has reached its end of life"), "{err}");
        let err = refused(RunArgs {
            branch: None,
            ..bugfix()
        });
        assert!(err.starts_with("say which branch with --branch"), "{err}");
        // Nothing was searched or filed for any of them.
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    #[test]
    #[serial_test::serial]
    fn a_source_git_package_is_refused_before_anything_is_looked_up() {
        let world = world(Some("tok"));
        // Kept up on both branches: a day or two ahead of dist-git.
        world.source_git(
            "qemu-kvm",
            &[("c10s", "2026-12-01"), ("c9s", "2026-10-26")],
            &[
                ("c10s", "2026-12-02"),
                ("c9s", "2026-10-27"),
                ("stage-c10s", "2026-11-01"),
            ],
        );
        let env = world.env(false);
        let at = format!("{}/redhat/centos-stream/src/qemu-kvm", world.server.uri());
        let err = run(
            &RunArgs {
                package: Some("qemu-kvm".to_string()),
                fork: true,
                no_fork: false,
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.starts_with(&format!(
                "qemu-kvm is maintained in source-git for c10s, at {at}: "
            )),
            "{err}"
        );
        // With no branch named, every one of them is the reason.
        let err = run(
            &RunArgs {
                package: Some("qemu-kvm".to_string()),
                branch: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.starts_with(&format!(
                "qemu-kvm is maintained in source-git for c10s, c9s, at {at}: "
            )),
            "{err}"
        );
        // The kernel has a project per release, and none of its
        // branches is read: with the release named or not.
        let before = world.asked().len();
        for (branch, project) in [(Some("c10s"), "kernel/centos-stream-10"), (None, "kernel")] {
            let err = run(
                &RunArgs {
                    package: Some("kernel".to_string()),
                    branch: branch.map(String::from),
                    ..bugfix()
                },
                &env,
            )
            .unwrap_err();
            assert!(
                err.starts_with(&format!(
                    "kernel is maintained in source-git, at {}/redhat/centos-stream/src/{project}: ",
                    world.server.uri()
                )),
                "{err}"
            );
        }
        assert_eq!(
            world.asked()[before..],
            ["GET /api/v4/groups/redhat%2Fcentos-stream%2Fsrc/projects"; 2]
        );
        // GitLab was read, and nothing else: no issue, no fork.
        assert!(world.asked().iter().all(|r| r.starts_with("GET /api/v4/")));
        assert!(crate::prep::tests::logged(world.home.path()).is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn a_source_git_project_that_does_not_carry_the_branch_is_noted_not_refused() {
        let world = world(Some("tok"));
        world.search(json!([found("RHEL-5", "CentOS Stream 10")]));
        // What openssl looks like: one source-git branch, which
        // dist-git left behind years ago.
        world.source_git(
            "openssl",
            &[("c10s", "2026-11-27"), ("c9s", "2026-11-27")],
            &[("c9s", "2022-09-12")],
        );
        let env = world.env(false);
        let at = format!("{}/redhat/centos-stream/src/openssl", world.server.uri());
        let openssl = |branch: &str| RunArgs {
            package: Some("openssl".to_string()),
            branch: Some(branch.to_string()),
            dry_run: true,
            ..bugfix()
        };

        // No branch for the release there.
        let outcome = run(&openssl("c10s"), &env).unwrap();
        assert_eq!(
            outcome.notes[0],
            format!(
                "openssl has a source-git project, {at}, with no c10s branch: changes to \
                 c10s are taken to go to dist-git."
            )
        );
        // The draft's own notes follow it, and the draft is made.
        assert!(
            outcome.notes[1].starts_with("without a CVE there is nothing to match"),
            "{:?}",
            outcome.notes
        );
        assert_eq!(outcome.draft.unwrap()["components"][0]["name"], "openssl");

        // A branch there that stopped.
        let outcome = run(&openssl("c9s"), &env).unwrap();
        assert_eq!(
            outcome.notes[0],
            format!(
                "openssl has a source-git project, {at}, whose c9s branch last changed on \
                 2022-09-12, and dist-git's on 2026-11-27: changes to c9s are taken to go \
                 to dist-git."
            )
        );
        assert!(outcome.draft.is_some());

        // An issue given skips the search, and the note is still made.
        let outcome = run(
            &RunArgs {
                issue: vec!["RHEL-7".to_string()],
                summary: None,
                description: None,
                dry_run: false,
                ..openssl("c9s")
            },
            &env,
        )
        .unwrap();
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        assert_eq!(outcome.issues, ["RHEL-7"]);
    }

    #[test]
    #[serial_test::serial]
    fn a_branch_maintained_in_source_git_is_left_out_of_the_choice() {
        let world = world(Some("tok"));
        world.search(json!([]));
        // What sgabios looks like: c9s kept up in source-git, well
        // ahead of dist-git, and c10s never there.
        world.source_git(
            "sgabios",
            &[("c10s", "2024-10-02"), ("c9s", "2021-08-10")],
            &[("c9s", "2026-10-09")],
        );
        let env = world.env(false);
        let sgabios = |branch: Option<&str>| RunArgs {
            package: Some("sgabios".to_string()),
            branch: branch.map(String::from),
            dry_run: true,
            ..bugfix()
        };
        // One branch is left, and it is still the person's to name:
        // they may have meant the other.
        let err = run(&sgabios(None), &env).unwrap_err();
        assert!(err.starts_with("say which branch with --branch"), "{err}");
        let answers = Answers::new(&["2", "1", ""]); // of c10s alone; no upstream link
        let outcome = run(&sgabios(None), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        assert!(
            outcome.notes[0].contains("with no c10s branch"),
            "{:?}",
            outcome.notes
        );
        // Asking for the other one is refused, for that branch alone.
        let err = run(&sgabios(Some("c9s")), &env).unwrap_err();
        assert!(
            err.starts_with("sgabios is maintained in source-git for c9s, at "),
            "{err}"
        );
        // A branch it does not have at all is still said to be that.
        let err = run(&sgabios(Some("c11s")), &env).unwrap_err();
        assert_eq!(
            err,
            "sgabios has no CentOS Stream branch c11s; it has c10s, c9s"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_bug_fix_is_filed_with_file_and_yes_and_not_with_either_alone() {
        let world = world(Some("tok"));
        world.search(json!([]));
        world.files(
            json!({
                "project": {"key": "RHEL"},
                "issuetype": {"name": "Bug"},
                "summary": "zlib: inflate() crashes on an empty window",
                "components": [{"name": "zlib"}],
                "versions": [{"name": "CentOS Stream 10"}],
                "priority": {"name": "Major"},
                "description": "It crashes.\n\nUpstream:\n- https://example.org/fix",
            }),
            "RHEL-777",
        );
        let env = confirming(&world);
        let args = RunArgs {
            priority: Some("Major".to_string()),
            upstream: vec!["https://example.org/fix".to_string()],
            verbose: true,
            ..bugfix()
        };
        // --yes alone, and a dry run, show the draft and file nothing.
        for unfiled in [
            RunArgs {
                yes: true,
                ..args.clone()
            },
            RunArgs {
                dry_run: true,
                ..args.clone()
            },
            args.clone(),
        ] {
            let outcome = run(&unfiled, &env).unwrap();
            assert_eq!(outcome.filed, None);
            assert!(outcome.issues.is_empty());
            assert_eq!(
                outcome.draft.as_ref().unwrap()["summary"],
                "zlib: inflate() crashes on an empty window"
            );
            assert_eq!(outcome.priority_from.as_deref(), Some("as given"));
            // The create metadata could not be read: said, not hidden.
            assert!(!outcome.checks.is_empty());
        }
        assert_eq!(world.posted(), 0);
        let outcome = run(
            &RunArgs {
                file: true,
                yes: true,
                json: true,
                ..args
            },
            &env,
        )
        .unwrap();
        assert_eq!(outcome.filed.as_deref(), Some("RHEL-777"));
        assert_eq!(outcome.issues, ["RHEL-777"]);
        assert_eq!(
            outcome.issue_urls,
            [format!("{}/browse/RHEL-777", world.server.uri())]
        );
        assert_eq!(
            (outcome.kind.as_str(), outcome.branch.as_deref()),
            ("bugfix", Some("c10s"))
        );
        assert_eq!(outcome.prepared, None);
        block_on(world.server.verify());
    }

    #[test]
    #[serial_test::serial]
    fn a_login_jira_refuses_is_said_with_what_replaces_it() {
        let world = world(Some("tok"));
        // What Atlassian answers a bearer token it cannot read.
        block_on(
            Mock::given(method("GET"))
                .and(path("/rest/api/2/search/jql"))
                .respond_with(
                    ResponseTemplate::new(403).set_body_json(
                        json!({"error": "Failed to parse Connect Session Auth Token"}),
                    ),
                )
                .mount(&world.server),
        );
        let err = run(&bugfix(), &world.env(false)).unwrap_err();
        assert_eq!(
            err,
            "Red Hat's Jira refused the login (403 Forbidden): the token may have expired \
             or been revoked. `centos-contribute config` checks it and takes a new one. \
             Nothing was searched or filed."
        );
        // The account is named when there is one.
        let login = (Some("me@example.com".to_string()), Some("t".to_string()));
        let err = search_failure(Some("401 Unauthorized"), &"boom", &login);
        assert!(
            err.starts_with(
                "Red Hat's Jira refused the login for me@example.com (401 Unauthorized): "
            ),
            "{err}"
        );
        // Anything else is the error as it came: a search that failed
        // some other way, or one refused with nobody logged in.
        for (refused, login) in [(None, login), (Some("403 Forbidden"), (None, None))] {
            assert_eq!(
                search_failure(refused, &"boom", &login),
                "cannot search Red Hat's Jira: boom"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_token_with_no_account_email_never_goes_to_red_hats_jira() {
        // A token in the environment, perhaps another Jira's, and
        // Red Hat's own site, not a test's server.
        let world = world(Some("tok"));
        let _site = EnvGuard::new(&[(
            "CENTOS_CONTRIBUTE_JIRA_BASE",
            sandogasa_cbs::rhel_jira::SITE,
        )]);
        // It is left unused, which leaves a run that files no login:
        // said before anything is looked up, and nothing is sent.
        let err = run(
            &RunArgs {
                file: true,
                yes: true,
                ..bugfix()
            },
            &world.env(false),
        )
        .unwrap_err();
        assert!(err.starts_with("--file needs a Jira login"), "{err}");
        assert!(world.asked().is_empty(), "{:?}", world.asked());
    }

    /// `zlib` keeps a c10s branch, and CentOS Stream 10 builds `zlib-ng`:
    /// a name nothing confirmed can be the wrong one, and an issue cannot
    /// be taken back.
    #[test]
    #[serial_test::serial]
    fn a_package_nothing_confirmed_is_filed_for_only_by_the_person_asked() {
        let world = world(Some("tok"));
        world.search(json!([]));
        world.files(json!({"components": [{"name": "zlib"}]}), "RHEL-777");
        let filing = RunArgs {
            file: true,
            yes: true,
            ..bugfix()
        };
        let failing = Env {
            lookup: Some(Repositories::stream().failing("c10s").shared()),
            ..resolving(&world, false).0
        };
        for env in [&world.env(false), &failing] {
            let err = run(&filing, env).unwrap_err();
            assert!(
                err.starts_with("nothing confirmed that CentOS Stream builds c10s's package"),
                "{err}"
            );
            assert!(err.contains("To file it by hand: https://"), "{err}");
        }
        assert_eq!(world.posted(), 0);
        // Asked, with the same said first, the person can.
        let answers = Answers::new(&["", "y"]);
        let outcome = run(&bugfix(), &world.env(true));
        let asked = answers.asked().join("|");
        assert_eq!(
            outcome.unwrap().filed.as_deref(),
            Some("RHEL-777"),
            "{asked}"
        );
        assert!(asked.contains("File this issue?"), "{asked}");
    }

    #[test]
    #[serial_test::serial]
    fn an_issue_jira_refuses_is_an_error_that_keeps_the_way_to_file_by_hand() {
        let world = world(Some("tok"));
        world.search(json!([]));
        block_on(
            Mock::given(method("POST"))
                .and(path("/rest/api/2/issue"))
                .respond_with(ResponseTemplate::new(400).set_body_json(
                    json!({"errors": {"versions": "Version name 'CentOS Stream 10' is not valid"}}),
                ))
                .mount(&world.server),
        );
        let err = run(
            &RunArgs {
                file: true,
                yes: true,
                ..bugfix()
            },
            &confirming(&world),
        )
        .unwrap_err();
        assert!(err.starts_with("Jira refused the issue (400"), "{err}");
        assert!(err.contains("is not valid"), "{err}");
        assert!(
            err.contains("To file it by hand: https://redhat.atlassian.net/secure/"),
            "{err}"
        );
        assert!(err.contains("--package zlib --type bugfix --branch c10s --issue RHEL-<number>"));
        // Refused is the one failure that is certain to have filed
        // nothing.
        assert!(err.contains("\nThe draft was not filed.\n"), "{err}");
    }

    /// An issue cannot be taken back: after a filing with no clear
    /// answer, the person is sent to look for it before filing again.
    #[test]
    #[serial_test::serial]
    fn a_filing_that_may_have_gone_through_is_checked_before_filing_again() {
        let filing = RunArgs {
            file: true,
            yes: true,
            ..bugfix()
        };
        let recent = "https://redhat.atlassian.net/issues/?jql=project%20%3D%20RHEL";
        for (answer, said) in [
            (
                ResponseTemplate::new(502).set_body_string("Bad Gateway"),
                "The request was sent, and whether the issue was filed is not known: it may \
                 have been.",
            ),
            (
                ResponseTemplate::new(201).set_body_string("created"),
                "The issue was filed, and its key could not be read.",
            ),
        ] {
            let world = world(Some("tok"));
            world.search(json!([]));
            block_on(
                Mock::given(method("POST"))
                    .and(path("/rest/api/2/issue"))
                    .respond_with(answer)
                    .expect(1)
                    .mount(&world.server),
            );
            let err = run(&filing, &confirming(&world)).unwrap_err();
            assert!(err.contains(said), "{err}");
            assert!(!err.contains("was not filed"), "{err}");
            let look = err.find("Look for it before filing it again").unwrap();
            let by_hand = err
                .find("Only when it is not there, file it by hand:")
                .unwrap();
            assert!(look < by_hand, "{err}");
            assert!(err.contains(recent), "{err}");
            assert!(
                err.contains("--package zlib --type bugfix --branch c10s --issue RHEL-<number>"),
                "{err}"
            );
        }
        // A connection that could not be made sent nothing.
        let unsent = filing_failure(
            &CreateError::NotFiled("could not reach Jira: refused".to_string()),
            "https://jira.example/create",
            "centos-contribute contribute --issue RHEL-<number>",
        );
        assert_eq!(
            unsent,
            "could not reach Jira: refused\nThe draft was not filed.\nTo file it by \
             hand: https://jira.example/create\nThen come back for the merge request \
             steps:\n    centos-contribute contribute --issue RHEL-<number>\n"
        );
    }

    #[test]
    #[serial_test::serial]
    fn at_a_terminal_each_missing_answer_is_asked_and_filing_is_confirmed() {
        let world = world(Some("tok"));
        world.search(json!([]));
        world.files(
            json!({
                "summary": "RFE: zlib: build with the new option",
                "versions": [{"name": "CentOS Stream 9"}],
                "description": "It is faster.\nMeasured.",
            }),
            "RHEL-900",
        );
        let env = world.env(true);
        let answers = Answers::new(&[
            "not a package", // refused where it stands
            "zlib",
            "enhancement",
            "2",                               // of c10s, c9s
            "zlib: build with the new option", // summary
            "It is faster.",                   // description…
            "Measured.",
            ".",
            "",  // no upstream link
            "y", // file it
            "n", // no fork
        ]);
        let outcome = run(&RunArgs::default(), &env).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.filed.as_deref(), Some("RHEL-900"));
        assert_eq!(outcome.branch.as_deref(), Some("c9s"));
        assert_eq!(outcome.kind, "enhancement");
        block_on(world.server.verify());
        // Enter at the confirmation files nothing.
        let answers = Answers::new(&["https://example.org/fix", ""]);
        let outcome = run(
            &RunArgs {
                no_fork: false,
                ..bugfix()
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!((outcome.filed, outcome.issues), (None, vec![]));
        assert_eq!(world.posted(), 1);
    }

    #[test]
    #[serial_test::serial]
    fn an_open_issue_that_is_the_same_thing_is_used_instead_of_a_new_one() {
        let world = world(Some("tok"));
        world.search(json!([
            found("RHEL-5", "CentOS Stream 10"),
            found("RHEL-6", "rhel-9.6"),
        ]));
        let env = world.env(true);
        // Not one of them, then one of them; then no fork. It is asked
        // before anything a new issue needs: no summary, description or
        // upstream link is asked for, though none was given.
        let answers = Answers::new(&["RHEL-6", "rhel-5", "n"]);
        let outcome = run(
            &RunArgs {
                no_fork: false,
                summary: None,
                description: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.found, ["RHEL-5"]);
        assert_eq!(outcome.issues, ["RHEL-5"]);
        assert_eq!(outcome.filed, None);
        assert_eq!(outcome.draft, None);
        drop(answers);
        // Enter goes on with a new one, which is then asked for.
        let answers = Answers::new(&["", "zlib: another crash", "Elsewhere.", ".", "", "n"]);
        let outcome = run(
            &RunArgs {
                summary: None,
                description: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.found, ["RHEL-5"]);
        assert_eq!(outcome.draft.unwrap()["summary"], "zlib: another crash");
        assert_eq!(outcome.issues, Vec::<String>::new());
        // Nobody to ask: the draft is noted as only possibly new.
        let outcome = run(&bugfix(), &world.env(false)).unwrap();
        assert!(outcome.issues.is_empty());
        assert!(outcome.notes[0].starts_with("without a CVE there is nothing to match"));
        assert_eq!(world.posted(), 0);
    }

    #[test]
    #[serial_test::serial]
    fn a_public_cve_with_an_open_issue_on_the_release_is_not_filed_again() {
        let world = world(Some("tok"));
        world.public_cve(json!({"public_date": "2026-01-01T00:00:00Z"}));
        world.search(json!([found("RHEL-41", "rhel-10.1")]));
        let outcome = run(
            &RunArgs {
                file: true,
                yes: true,
                ..cve_fix()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(outcome.issues, ["RHEL-41"]);
        assert_eq!((outcome.filed, outcome.draft), (None, None));
        assert_eq!(outcome.cves, [CVE]);
        assert_eq!(world.posted(), 0);
    }

    #[test]
    #[serial_test::serial]
    fn a_public_cve_is_drafted_from_what_its_sources_say() {
        let world = world(Some("tok"));
        world.public_cve(json!({
            "public_date": "2026-01-01T00:00:00Z",
            "threat_severity": "Important",
            "bugzilla": {"description": "zlib: heap overflow in inflate()"},
        }));
        world.search(json!([]));
        world.files(
            json!({
                "summary": format!("zlib: heap overflow in inflate() ({CVE})"),
                "priority": {"name": "Major"},
                "versions": [{"name": "CentOS Stream 10"}],
            }),
            "RHEL-1001",
        );
        let outcome = run(
            &RunArgs {
                file: true,
                yes: true,
                verbose: true,
                ..cve_fix()
            },
            &confirming(&world),
        )
        .unwrap();
        assert_eq!(outcome.filed.as_deref(), Some("RHEL-1001"));
        let note = outcome.priority_from.unwrap();
        assert!(note.contains(&format!("rates {CVE}")), "{note}");
        let description = outcome.draft.unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(description.contains(CVE), "{description}");
        block_on(world.server.verify());
    }

    /// The record Red Hat has of a public CVE in zlib, rated `severity`.
    fn rated(severity: &str, what: &str) -> serde_json::Value {
        json!({
            "public_date": "2026-01-01T00:00:00Z",
            "threat_severity": severity,
            "bugzilla": {"description": format!("zlib: {what}")},
        })
    }

    /// The flags of a fix for [`CVE`] and [`OTHER`] in zlib on c10s.
    fn fix_for_both() -> RunArgs {
        RunArgs {
            cve: vec![CVE.to_string(), OTHER.to_string(), CVE.to_string()],
            ..cve_fix()
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_fix_for_several_cves_names_the_issue_one_has_and_files_one_for_the_rest() {
        let world = world(Some("tok"));
        world.public(CVE, rated("Low", "a small leak"));
        world.public(OTHER, rated("Important", "heap overflow in inflate()"));
        world.search_for(CVE, json!([found("RHEL-41", "rhel-10.1")]));
        world.search_for(OTHER, json!([found("RHEL-30", "rhel-9.6")]));
        world.files(
            json!({
                "summary": format!("zlib: heap overflow in inflate() ({OTHER})"),
                "priority": {"name": "Major"},
                "versions": [{"name": "CentOS Stream 10"}],
            }),
            "RHEL-1002",
        );
        let env = confirming(&world);
        // A dry run drafts for the one with no issue on the release,
        // and has nothing to open a merge request under yet.
        let outcome = run(
            &RunArgs {
                dry_run: true,
                ..fix_for_both()
            },
            &env,
        )
        .unwrap();
        assert_eq!(outcome.cves, [CVE, OTHER]);
        assert_eq!(outcome.found, ["RHEL-41"]);
        assert_eq!(outcome.draft_cves, [OTHER]);
        assert_eq!((outcome.filed, outcome.issues), (None, vec![]));
        let description = outcome.draft.unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(description.contains(OTHER), "{description}");
        assert!(!description.contains(CVE), "{description}");
        // Filed, the merge request names both: the one found first.
        let outcome = run(
            &RunArgs {
                file: true,
                yes: true,
                ..fix_for_both()
            },
            &env,
        )
        .unwrap();
        assert_eq!(outcome.filed.as_deref(), Some("RHEL-1002"));
        assert_eq!(outcome.issues, ["RHEL-41", "RHEL-1002"]);
        assert_eq!(
            outcome.issue_urls,
            ["RHEL-41", "RHEL-1002"].map(|k| format!("{}/browse/{k}", world.server.uri()))
        );
        block_on(world.server.verify());
    }

    #[test]
    #[serial_test::serial]
    fn several_cves_with_no_issue_go_in_one_the_person_names() {
        let world = world(Some("tok"));
        world.public(CVE, rated("Low", "a small leak"));
        world.public(OTHER, rated("Important", "heap overflow in inflate()"));
        world.search(json!([]));
        let err = run(&fix_for_both(), &world.env(false)).unwrap_err();
        assert_eq!(
            err,
            format!(
                "one issue covers {CVE}, {OTHER}, and no one CVE's title names a fix for \
                 them all; pass --summary to draft an issue"
            )
        );
        // Said before the sources are read for the draft, NVD at its
        // pace among them.
        assert!(
            world
                .asked()
                .iter()
                .all(|r| !r.contains("/rest/json/cves/"))
        );
        let outcome = run(
            &RunArgs {
                summary: Some("zlib: a leak and an overflow".to_string()),
                ..fix_for_both()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(outcome.draft_cves, [CVE, OTHER]);
        let draft = outcome.draft.unwrap();
        assert_eq!(draft["summary"], "zlib: a leak and an overflow");
        // The most severe of them sets the priority.
        assert_eq!(draft["priority"]["name"], "Major");
        let note = outcome.priority_from.unwrap();
        assert!(note.contains(&format!("rates {OTHER}")), "{note}");
        let description = draft["description"].as_str().unwrap();
        assert!(
            description.contains(CVE) && description.contains(OTHER),
            "{description}"
        );
        // At a terminal the summary is asked for; then no upstream
        // link, and it is not filed.
        let answers = Answers::new(&["zlib: two of them", "", "n"]);
        let outcome = run(&fix_for_both(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.draft.unwrap()["summary"], "zlib: two of them");
        assert_eq!(world.posted(), 0);
    }

    #[test]
    #[serial_test::serial]
    fn cves_one_issue_tracks_name_it_once_and_file_nothing() {
        let world = world(Some("tok"));
        world.public(CVE, rated("Low", "a small leak"));
        world.public(OTHER, rated("Low", "another"));
        world.search(json!([
            found("RHEL-41", "rhel-10.1"),
            found("RHEL-43", "CentOS Stream 10"),
        ]));
        let outcome = run(
            &RunArgs {
                file: true,
                yes: true,
                ..fix_for_both()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(outcome.issues, ["RHEL-41"]);
        assert_eq!(outcome.found, ["RHEL-41", "RHEL-43"]);
        assert_eq!((outcome.filed, outcome.draft), (None, None));
        assert!(outcome.draft_cves.is_empty());
        assert_eq!(world.posted(), 0);
    }

    #[test]
    #[serial_test::serial]
    fn one_cve_of_several_that_is_not_public_stops_the_run_for_all() {
        let world = world(Some("tok"));
        // Neither is public: no source has either.
        world.unknown(OTHER);
        world.unknown("CVE-2026-70003");
        let neither = RunArgs {
            cve: vec![OTHER.to_string(), "CVE-2026-70003".to_string()],
            ..cve_fix()
        };
        let err = run(&neither, &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "No source has a record of {OTHER}, CVE-2026-70003: neither Red Hat's \
                 security data nor cve.org has published them, as for an id that is \
                 mistyped, or one that is reserved and not public yet."
            )),
            "{err}"
        );
        // One is: the other is named, and nothing is done for either.
        world.public(CVE, rated("Low", "a small leak"));
        let err = run(&fix_for_both(), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "No source has a record of {OTHER}: neither Red Hat's security data nor \
                 cve.org has published it,"
            )),
            "{err}"
        );
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_red_hat_holds_back_is_told_from_one_no_source_knows() {
        let world = world(Some("tok"));
        world.held(CVE);
        world.unknown(OTHER);
        // Held back alone: it is embargoed, and the path by mail is the
        // one offered.
        let err = run(&cve_fix(), &world.env(false)).unwrap_err();
        assert_eq!(
            err,
            format!(
                "{CVE} is not public yet: Red Hat's security data has it with a disclosure \
                 date still to come, or none. An issue would be public, so nothing was \
                 searched or drafted. Use --embargoed to report it to Red Hat Product \
                 Security by mail"
            )
        );
        let env = world.env(true);
        let args = RunArgs {
            description: Some("Not public.".to_string()),
            upstream: vec!["https://example.org/commit/1".to_string()],
            ..cve_fix()
        };
        // Enter takes it, and the report's items are asked for. The
        // report names the CVE the person gave, and the release.
        let answers = Answers::new(&["", "", "", ".", ".", "", ""]);
        let outcome = run(&args, &env).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.embargoed);
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        let body = outcome.mail.unwrap().body;
        assert!(
            body.contains(&format!(
                "Product: CentOS Stream (c10s)\nPackage: zlib\nCVE: {CVE}\n"
            )),
            "{body}"
        );
        let answers = Answers::new(&["n"]);
        let err = run(&args, &env).unwrap_err();
        assert_eq!(answers.left(), 0);
        assert_eq!(err, format!("{CVE} is not public yet: nothing was filed"));
        // With one no source knows, each is said, and what was typed is
        // checked first.
        let err = run(&fix_for_both(), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!("{CVE} is not public yet: Red Hat's security data")),
            "{err}"
        );
        assert!(
            err.contains(&format!(" No source has a record of {OTHER}: ")),
            "{err}"
        );
        assert!(
            err.ends_with(
                "Check what was typed; for an issue that is not public yet, use --embargoed \
                 to report it to Red Hat Product Security by mail"
            ),
            "{err}"
        );
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    #[test]
    #[serial_test::serial]
    fn a_security_fix_is_told_by_its_flags_or_asked_whether_it_is_public() {
        let world = world(Some("tok"));
        world.public_cve(rated("Low", "a small leak"));
        world.search(json!([found("RHEL-41", "rhel-10.1")]));
        // --cve alone says the kind, and that the issue is public.
        let outcome = run(
            &RunArgs {
                kind: None,
                ..cve_fix()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", false)
        );
        assert_eq!(outcome.issues, ["RHEL-41"]);
        // At a terminal: the kind, whether it is embargoed (Enter: it
        // is not), then its CVEs on one line.
        let answers = Answers::new(&["security", "", &format!("{CVE}, {CVE}")]);
        let outcome = run(
            &RunArgs {
                kind: None,
                cve: vec![],
                ..cve_fix()
            },
            &world.env(true),
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", false)
        );
        assert_eq!(outcome.cves, [CVE]);
        assert_eq!(outcome.issues, ["RHEL-41"]);
    }

    #[test]
    #[serial_test::serial]
    fn several_issues_given_are_each_named_and_the_branch_is_the_firsts() {
        let world = world(None);
        // An issue that exists is public: a security fix asks nothing.
        let outcome = run(
            &RunArgs {
                kind: Some(Kind::Security),
                issue: ["RHEL-7", "RHEL-9", "RHEL-7"].map(String::from).to_vec(),
                summary: None,
                description: None,
                no_fork: false,
                fork: true,
                ..bugfix()
            },
            &world.env(true),
        )
        .unwrap();
        assert_eq!(outcome.issues, ["RHEL-7", "RHEL-9"]);
        assert_eq!(outcome.issue_urls.len(), 2);
        assert!(outcome.cves.is_empty() && !outcome.embargoed);
        assert_eq!(outcome.prepared.unwrap().work_branch, "c10s-RHEL-7");
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    #[test]
    #[serial_test::serial]
    fn a_priority_that_disagrees_with_the_severity_is_confirmed_at_a_terminal() {
        let world = world(Some("tok"));
        world.public_cve(json!({
            "public_date": "2026-01-01T00:00:00Z",
            "threat_severity": "Low",
            "bugzilla": {"description": "zlib: a small leak"},
        }));
        world.search(json!([]));
        let args = RunArgs {
            priority: Some("Critical".to_string()),
            upstream: vec!["https://example.org/fix".to_string()],
            ..cve_fix()
        };
        // File as Critical anyway? no: the severity's. File it? no.
        let answers = Answers::new(&["n", "n"]);
        let outcome = run(&args, &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.draft.unwrap()["priority"]["name"], "Minor");
        // Nobody to ask: kept as given, and said.
        let outcome = run(&args, &world.env(false)).unwrap();
        assert_eq!(outcome.draft.unwrap()["priority"]["name"], "Critical");
        assert!(outcome.priority_from.unwrap().starts_with("as given; "));
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_red_hat_says_does_not_apply_needs_the_reason_it_does() {
        let world = world(Some("tok"));
        world.public_cve(json!({
            "public_date": "2026-01-01T00:00:00Z",
            "threat_severity": "Important",
            "bugzilla": {"description": "zlib: heap overflow in inflate()"},
            "package_state": [{
                "product_name": "Red Hat Enterprise Linux 10",
                "package_name": "zlib",
                "fix_state": "Not affected",
            }],
        }));
        world.search(json!([]));
        let outcome = run(&cve_fix(), &world.env(false)).unwrap();
        assert!(
            outcome
                .notes
                .iter()
                .any(|n| n.starts_with("say in --description why")),
            "{:?}",
            outcome.notes
        );
        // Its severity is not what the priority is set by.
        assert_eq!(outcome.draft.unwrap()["priority"], serde_json::Value::Null);
        assert!(outcome.priority_from.unwrap().starts_with("not counted: "));
        // At a terminal the reason is asked for, and leads the description.
        let answers = Answers::new(&["The bundled copy is built in here.", ".", "", "n"]);
        let outcome = run(&cve_fix(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        let description = outcome.draft.unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            description.starts_with("The bundled copy is built in here."),
            "{description}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_no_source_names_takes_a_summary_or_is_refused() {
        let world = world(Some("tok"));
        world.public_cve(json!({"public_date": "2026-01-01T00:00:00Z"}));
        world.search(json!([]));
        let err = run(&cve_fix(), &world.env(false)).unwrap_err();
        assert!(err.ends_with("pass --summary to draft an issue"), "{err}");
        let outcome = run(
            &RunArgs {
                summary: Some(format!("zlib: {CVE}")),
                ..cve_fix()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(outcome.draft.unwrap()["summary"], format!("zlib: {CVE}"));
        // At a terminal it is asked for: empty is refused, then taken.
        let answers = Answers::new(&["", "zlib: an overflow", "", "n"]);
        let outcome = run(&cve_fix(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.draft.unwrap()["summary"], "zlib: an overflow");
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_cve_org_withdrew_is_not_filed_for() {
        let world = world(Some("tok"));
        block_on(async {
            Mock::given(method("GET"))
                .and(path(format!("/hydra/rest/securitydata/cve/{CVE}.json")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"public_date": "2026-01-01T00:00:00Z"})),
                )
                .mount(&world.server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/api/cve/{CVE}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "cveMetadata": {"cveId": CVE, "state": "REJECTED"},
                    "containers": {"cna": {"rejectedReasons": [{"lang": "en", "value": "no"}]}},
                })))
                .mount(&world.server)
                .await;
        });
        world.search(json!([]));
        let err = run(&cve_fix(), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!("cve.org lists {CVE} as rejected")),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_that_is_not_public_is_never_searched_or_drafted() {
        let world = world(Some("tok"));
        world.unknown(CVE);
        let err = run(&cve_fix(), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!("No source has a record of {CVE}: ")),
            "{err}"
        );
        assert!(
            err.ends_with(
                "Check what was typed; for an issue that is not public yet, use --embargoed \
                 to report it to Red Hat Product Security by mail"
            ),
            "{err}"
        );
        // At a terminal: declined, nothing happens; taken, it goes by
        // mail, with the release known and the items asked for.
        let env = world.env(true);
        let args = RunArgs {
            cve: vec![],
            description: Some("Not public.".to_string()),
            ..cve_fix()
        };
        let nothing = format!("no source has a record of {CVE}: nothing was filed");
        // Embargoed? no. Which CVE? Then by mail instead? no.
        let answers = Answers::new(&["n", "nonsense", "", CVE, "n"]);
        let err = run(&args, &env).unwrap_err();
        assert_eq!(answers.left(), 0);
        assert_eq!(err, nothing);
        // Enter says it is not embargoed, and then declines the path by
        // mail too: an id nobody knows is more often mistyped.
        let answers = Answers::new(&["", CVE, ""]);
        let err = run(&args, &env).unwrap_err();
        assert_eq!(answers.left(), 0);
        assert_eq!(err, nothing);
        // Said to be not public, it goes by mail.
        let answers = Answers::new(&["", CVE, "y", "", "", ".", ".", "", ""]);
        let outcome = run(&args, &env).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", true)
        );
        assert!(outcome.cves.is_empty());
        let mail = outcome.mail.unwrap();
        assert!(
            mail.body.contains("Product: CentOS Stream (c10s)"),
            "{}",
            mail.body
        );
        assert!(
            mail.body.contains(&format!("CVE: {CVE}\n")),
            "{}",
            mail.body
        );
        // With a public one next to it, the mail names the other alone.
        let both = RunArgs {
            cve: vec![CVE.to_string(), OTHER.to_string()],
            ..args
        };
        let mixed = self::world(Some("tok"));
        mixed.public_cve(rated("Low", "a small leak"));
        mixed.held(OTHER);
        let _answers = Answers::new(&["", "y", "", "", ".", ".", "", ""]);
        let mail = run(&both, &mixed.env(true)).unwrap().mail.unwrap();
        assert!(
            mail.body.contains(&format!("CVE: {OTHER}\n")),
            "{}",
            mail.body
        );
        assert!(!mail.body.contains(CVE), "{}", mail.body);
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    /// A fix first given as public has flags a report by mail cannot
    /// use: each is named, where the person can see it was left out.
    #[test]
    fn the_flags_a_report_by_mail_leaves_out_are_named() {
        assert!(left_out(&cve_fix()).is_empty());
        let all = RunArgs {
            file: true,
            fork: true,
            priority: Some("Major".to_string()),
            summary: Some("zlib: an overflow".to_string()),
            upstream: vec!["https://example.org/commit/1".to_string()],
            ..cve_fix()
        };
        assert_eq!(
            left_out(&all),
            ["--file", "--fork", "--priority", "--summary", "--upstream"]
        );
        let one = RunArgs {
            upstream: vec!["https://example.org/commit/1".to_string()],
            ..cve_fix()
        };
        assert_eq!(left_out(&one), ["--upstream"]);
    }

    #[test]
    #[serial_test::serial]
    fn sources_that_cannot_say_whether_a_cve_is_public_stop_the_run() {
        let world = world(Some("tok"));
        block_on(
            Mock::given(method("GET"))
                .and(path(format!("/hydra/rest/securitydata/cve/{CVE}.json")))
                .respond_with(ResponseTemplate::new(400))
                .mount(&world.server),
        );
        let err = run(&cve_fix(), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(&format!("cannot tell whether {CVE} is public")),
            "{err}"
        );
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
    }

    #[test]
    #[serial_test::serial]
    fn an_existing_issue_goes_straight_to_the_fork_and_the_steps() {
        let world = world(None);
        let env = world.env(false);
        let args = RunArgs {
            issue: vec!["RHEL-1234".to_string()],
            summary: None,
            description: None,
            no_fork: false,
            ..bugfix()
        };
        // Not asked for and not at a terminal: no fork.
        let outcome = run(&args, &env).unwrap();
        assert_eq!(outcome.issues, ["RHEL-1234"]);
        assert_eq!(outcome.prepared, None);
        // A dry run shows the commands and runs none; under --json not
        // even that.
        for json in [false, true] {
            let dry = RunArgs {
                fork: true,
                dry_run: true,
                json,
                ..args.clone()
            };
            assert_eq!(run(&dry, &env).unwrap().prepared, None);
        }
        assert!(crate::prep::tests::logged(world.home.path()).is_empty());
        // Asked for: cloned, forked, on the work branch.
        let forked = RunArgs {
            fork: true,
            ..args.clone()
        };
        let outcome = run(&forked, &env).unwrap();
        assert_eq!(
            outcome.prepared,
            Some(Prepared {
                dir: "zlib".to_string(),
                work_branch: "c10s-RHEL-1234".to_string(),
                fork_remote: Some("me".to_string()),
            })
        );
        assert_eq!(outcome.prepare_error, None);
        // Jira was never asked: the issue was given.
        assert!(world.asked().iter().all(|r| !r.contains("/rest/api/2/")));
        // At a terminal it is asked, and Enter does not fork: an Enter
        // typed before the question was shown must not write.
        let fresh = Env {
            cwd: world.home.path().join("asked"),
            ..world.env(true)
        };
        std::fs::create_dir_all(&fresh.cwd).unwrap();
        let before = crate::prep::tests::logged(world.home.path()).len();
        let answers = Answers::new(&[""]);
        let outcome = run(&args, &fresh).unwrap();
        assert_eq!(
            answers.asked(),
            ["Fork zlib into your GitLab namespace and check it out in ./zlib? [y/N]: "]
        );
        assert_eq!(outcome.prepared, None);
        assert_eq!(crate::prep::tests::logged(world.home.path()).len(), before);
        drop(answers);
        let _answers = Answers::new(&["y"]);
        assert!(run(&args, &fresh).unwrap().prepared.is_some());
        drop(_answers);
        // A directory in the way stops the fork, not the steps.
        let blocked = Env {
            cwd: world.home.path().join("elsewhere"),
            ..world.env(true)
        };
        std::fs::create_dir_all(blocked.cwd.join("zlib")).unwrap();
        let _answers = Answers::new(&["y"]);
        let outcome = run(&args, &blocked).unwrap();
        assert!(outcome.prepare_error.unwrap().contains("is there already"));
        assert_eq!(outcome.prepared, None);
    }

    #[test]
    #[serial_test::serial]
    fn a_package_typed_wrong_is_asked_for_again() {
        let world = world(None);
        let env = world.env(true);
        let answers = Answers::new(&["nope", "zlib"]);
        let outcome = run(
            &RunArgs {
                package: None,
                issue: vec!["RHEL-1".to_string()],
                summary: None,
                description: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.package, "zlib");
    }

    #[test]
    #[serial_test::serial]
    fn a_package_with_one_branch_or_none_is_not_asked_which() {
        let world = world(None);
        block_on(async {
            mount_package(&world.server, "onlyten", &["c10s", "main"]).await;
            mount_package(&world.server, "retired", &["c8s"]).await;
        });
        let args = |package: &str| RunArgs {
            package: Some(package.to_string()),
            branch: None,
            issue: vec!["RHEL-1".to_string()],
            summary: None,
            description: None,
            ..bugfix()
        };
        let outcome = run(&args("onlyten"), &world.env(false)).unwrap();
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        let err = run(&args("retired"), &world.env(false)).unwrap_err();
        assert_eq!(
            err,
            "retired has no CentOS Stream branch that takes contributions"
        );
    }

    #[test]
    #[serial_test::serial]
    fn without_a_login_a_draft_is_shown_and_setting_one_up_is_offered() {
        let world = world(None);
        world.search(json!([]));
        // Nobody to ask: the draft, and how to file it by hand.
        let outcome = run(&bugfix(), &world.env(false)).unwrap();
        assert!(outcome.draft.is_some());
        assert_eq!(outcome.filed, None);
        // At a terminal it is offered; declined, the same draft. Then
        // the upstream link is asked for.
        let env = world.env(true);
        let answers = Answers::new(&["n", ""]);
        let outcome = run(&bugfix(), &env).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.draft.is_some());
        // Taken, `config` runs here and the run carries on with what it
        // saved; this server is no Atlassian site, so its login cannot
        // be used, and that is said.
        let answers = Answers::new(&["y", "me@example.com", "tok"]);
        let err = run(&bugfix(), &env).unwrap_err();
        assert_eq!(answers.left(), 0);
        assert!(err.contains("tenant id"), "{err}");
        // A dry run offers nothing.
        let answers = Answers::new(&[""]);
        let _cleared = EnvGuard::new(&[(
            "XDG_CONFIG_HOME",
            &world.home.path().join("fresh").display().to_string(),
        )]);
        let dry = RunArgs {
            dry_run: true,
            ..bugfix()
        };
        run(&dry, &env).unwrap();
        assert_eq!(answers.left(), 0);
    }

    /// `config` saves a login for the saved account, so it is not
    /// offered to a run in which `JIRA_EMAIL` names another: the login
    /// it saved would not be this run's.
    #[test]
    #[serial_test::serial]
    fn setting_a_login_up_is_not_offered_where_it_could_not_be_used() {
        let world = world(None);
        world.search(json!([]));
        let own = world.home.path().join("config").join(TOOL);
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(
            own.join("config.toml"),
            "[jira]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        let _named = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
        // The one question left is the upstream link's.
        let answers = Answers::new(&[""]);
        let outcome = run(&bugfix(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.draft.is_some());
        assert_eq!(outcome.filed, None);
        // Nor is it suggested to a run with nobody to ask.
        let file = RunArgs {
            file: true,
            yes: true,
            ..bugfix()
        };
        let err = run(&file, &world.env(false)).unwrap_err();
        assert_eq!(
            err,
            "--file needs a Jira login: no Jira token is found for ci@example.com, the \
             account JIRA_EMAIL names, and the saved login is for me@example.com: set \
             JIRA_TOKEN to ci@example.com's token, or unset JIRA_EMAIL"
        );
        // A variable of only spaces names no account.
        let _blank = EnvGuard::new(&[("JIRA_EMAIL", " ")]);
        let answers = Answers::new(&["n", ""]);
        run(&bugfix(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
    }

    /// With nothing saved, `config` is offered under any `JIRA_EMAIL`,
    /// and the login given there can be for another account: the run
    /// has none then, and says why.
    #[test]
    #[serial_test::serial]
    fn a_login_set_up_for_another_account_than_the_variables_is_not_used() {
        let world = world(None);
        world.search(json!([]));
        let _named = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
        assert!(jira::no_login().starts_with("no Jira login is set up"));
        // Set up, then the upstream link's question.
        let answers = Answers::new(&["y", "me@example.com", "tok", ""]);
        let outcome = run(&bugfix(), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.draft.is_some());
        assert_eq!(outcome.filed, None);
        assert_eq!(
            jira::no_login(),
            "no Jira token is found for ci@example.com, the account JIRA_EMAIL names, and \
             the saved login is for me@example.com: set JIRA_TOKEN to ci@example.com's \
             token, or unset JIRA_EMAIL"
        );
    }

    #[test]
    #[serial_test::serial]
    fn what_a_draft_needs_and_nobody_gave_names_its_flag() {
        let world = world(Some("tok"));
        world.search(json!([]));
        let env = world.env(false);
        let err = run(
            &RunArgs {
                summary: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.starts_with("say the issue's one-line summary with --summary"),
            "{err}"
        );
        let err = run(
            &RunArgs {
                description: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.starts_with("say what is wrong or wanted with --description"),
            "{err}"
        );
        let err = run(
            &RunArgs {
                description: Some(" ".to_string()),
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(err.starts_with("an issue needs a description"), "{err}");
        let err = run(
            &RunArgs {
                kind: Some(Kind::Security),
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.starts_with("say whether the security issue is public"),
            "{err}"
        );
    }

    /// An enhancement's summary is filed with `RFE: ` in front, and is
    /// measured so wherever it comes from, before anything is looked
    /// up.
    #[test]
    #[serial_test::serial]
    fn a_summary_is_measured_as_it_would_be_filed() {
        let world = world(Some("tok"));
        world.search(json!([]));
        let long = "s".repeat(252);
        let too_long =
            "--summary is 252 characters, 257 with \"RFE: \" in front; Jira takes at most 255";
        let enhancement = RunArgs {
            kind: Some(Kind::Enhancement),
            summary: Some(long.clone()),
            ..bugfix()
        };
        let err = run(&enhancement, &world.env(false)).unwrap_err();
        assert_eq!(err, too_long);
        // The same text is a bug fix's summary as it stands, and an
        // enhancement's that says RFE itself gains nothing.
        assert_eq!(fits(&long, Some(Kind::Bugfix), "--summary"), Ok(()));
        assert_eq!(fits(&long, None, "--summary"), Ok(()));
        let own = format!("RFE: {}", "s".repeat(250));
        assert_eq!(fits(&own, Some(Kind::Enhancement), "--summary"), Ok(()));
        assert_eq!(
            fits(&"s".repeat(256), Some(Kind::Bugfix), "That").unwrap_err(),
            "That is 256 characters; Jira takes at most 255"
        );
        // With the kind asked for, it is refused once that is known.
        let env = world.env(true);
        let answers = Answers::new(&["enhancement"]);
        let err = run(
            &RunArgs {
                kind: None,
                ..enhancement.clone()
            },
            &env,
        )
        .unwrap_err();
        assert_eq!(answers.left(), 0);
        assert_eq!(err, too_long);
        assert!(world.asked().is_empty(), "{:?}", world.asked());
        drop(answers);
        // Typed at the prompt, it is asked for again there.
        let answers = Answers::new(&[&long, "zlib: enable the option", "Faster.", ".", "", "n"]);
        let outcome = run(
            &RunArgs {
                summary: None,
                description: None,
                ..enhancement
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            outcome.draft.unwrap()["summary"],
            "RFE: zlib: enable the option"
        );
    }

    /// The path of an issue that is not public asks nothing of GitLab,
    /// Jira or the CVE sources, and writes nothing.
    #[test]
    #[serial_test::serial]
    fn an_embargoed_report_looks_nothing_up_and_writes_nothing() {
        let world = world(Some("tok"));
        let outcome = run(
            &RunArgs {
                package: Some("zlib".to_string()),
                kind: Some(Kind::Security),
                embargoed: true,
                branch: Some("c10s".to_string()),
                description: Some("inflate() overflows.".to_string()),
                report: ReportArgs {
                    impact: Some("code execution".to_string()),
                    ..Default::default()
                },
                ..Default::default()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", true)
        );
        assert!(outcome.issues.is_empty());
        let mail = outcome.mail.unwrap();
        assert_eq!(mail.to, "secalert@redhat.com");
        assert!(
            mail.body.contains("Impact:\ncode execution\n"),
            "{}",
            mail.body
        );
        assert!(world.asked().is_empty(), "{:?}", world.asked());
        let written: Vec<_> = std::fs::read_dir(world.home.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            // The fake tools' own scripts are the test's, not the run's.
            .filter(|n| !n.ends_with(".sh"))
            .collect();
        assert_eq!(written, ["work"], "{written:?}");
        // Asked at a terminal, a security fix that is embargoed leads
        // the same way.
        let typed = RunArgs {
            package: Some("zlib".to_string()),
            branch: Some("c10s".to_string()),
            description: Some("inflate() overflows.".to_string()),
            ..Default::default()
        };
        let answers = Answers::new(&["1", "yes", "", "", ".", ".", "", ""]);
        let outcome = run(&typed, &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", true)
        );
        // A flag only the report has says both, with nobody to ask.
        let outcome = run(
            &RunArgs {
                report: ReportArgs {
                    no_encrypt: true,
                    ..Default::default()
                },
                ..typed.clone()
            },
            &world.env(false),
        )
        .unwrap();
        assert_eq!(
            (outcome.kind.as_str(), outcome.embargoed),
            ("security", true)
        );
        // A flag about a public issue is refused once the answer is
        // that it is not.
        let answers = Answers::new(&["security", "y"]);
        let err = run(
            &RunArgs {
                summary: Some("zlib: an overflow".to_string()),
                ..typed
            },
            &world.env(true),
        )
        .unwrap_err();
        assert_eq!(answers.left(), 0);
        assert!(
            err.starts_with("--summary is about a Jira issue, and an embargoed report (as you"),
            "{err}"
        );
        assert!(world.asked().is_empty(), "{:?}", world.asked());
    }

    /// Where a run happens when `fedrq` is there to ask: the releases
    /// CentOS Stream has, the packages these tests end at, and the
    /// repositories answering from a table.
    fn resolving(world: &World, terminal: bool) -> (Env, Arc<Repositories>) {
        block_on(async {
            mount_package(&world.server, "centos-release", &["c8s", "c9s", "c10s"]).await;
            mount_package(&world.server, "zlib-ng", &["c10s", "c11s", "main"]).await;
            mount_package(&world.server, "python3.12", &["c9s", "c10s"]).await;
        });
        let repositories = Arc::new(Repositories::stream());
        let env = Env {
            lookup: Some(repositories.clone()),
            ..world.env(terminal)
        };
        (env, repositories)
    }

    /// Where `fedrq` says that CentOS Stream 10 builds `zlib` from the
    /// source package of that name, so an issue can be filed for it.
    fn confirming(world: &World) -> Env {
        let build = |name: &str, arch: &str, source: Option<&str>| {
            sandogasa_pkgref::resolve::Provider::new(name, arch, source, "1.el10", Some("CentOS"))
        };
        let zlib = vec![
            build("zlib", "src", None),
            build("zlib", "x86_64", Some("zlib")),
        ];
        Env {
            lookup: Some(Repositories::stream().with("c10s", "zlib", zlib).shared()),
            ..resolving(world, false).0
        }
    }

    /// The flags of a change to `package` whose issue is there
    /// already, so that nothing is drafted: the package is what is
    /// being settled.
    fn change_to(package: &str, branch: Option<&str>) -> RunArgs {
        RunArgs {
            package: Some(package.to_string()),
            branch: branch.map(str::to_string),
            issue: vec!["RHEL-1".to_string()],
            summary: None,
            description: None,
            ..bugfix()
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_binary_package_leads_to_its_source_package() {
        let world = world(None);
        let (env, repositories) = resolving(&world, false);
        let outcome = run(&change_to("zlib-devel", Some("c10s")), &env).unwrap();
        assert_eq!(outcome.package, "zlib-ng");
        assert_eq!(outcome.asked_for.as_deref(), Some("zlib-devel"));
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        // Only the release asked for is looked in, and the project
        // read is the source package's.
        assert_eq!(repositories.asked(), ["c10s: zlib-devel"]);
        let asked = world.asked();
        assert!(
            asked.iter().any(|r| r.ends_with("rpms%2Fzlib-ng")),
            "{asked:?}"
        );
        assert!(!asked.iter().any(|r| r.contains("zlib-devel")), "{asked:?}");
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["package"], "zlib-ng");
        assert_eq!(json["asked_for"], "zlib-devel");
        // The source package's own name is not said to have been asked
        // for.
        let outcome = run(&change_to("zlib-ng", Some("c10s")), &env).unwrap();
        assert_eq!(outcome.asked_for, None);
    }

    #[test]
    #[serial_test::serial]
    fn a_name_a_release_only_provides_is_not_taken_for_its_leftover_branch() {
        // `rpms/zlib` still has a c10s branch, and CentOS Stream 10
        // builds what provides `zlib` from `zlib-ng`.
        let world = world(None);
        let (env, _) = resolving(&world, false);
        let outcome = run(&change_to("zlib", Some("c10s")), &env).unwrap();
        assert_eq!(outcome.package, "zlib-ng");
        assert_eq!(outcome.asked_for.as_deref(), Some("zlib"));
        let outcome = run(&change_to("zlib", Some("c9s")), &env).unwrap();
        assert_eq!(outcome.package, "zlib");
        assert_eq!(outcome.branch.as_deref(), Some("c9s"));
        assert_eq!(outcome.asked_for, None);
    }

    #[test]
    #[serial_test::serial]
    fn releases_that_build_it_differently_settle_the_branch_with_the_package() {
        let world = world(None);
        let (env, _) = resolving(&world, true);
        // c10s: zlib-ng, c9s: zlib. The second is picked, and no
        // branch is asked for after it.
        let answers = Answers::new(&["2"]);
        let outcome = run(&change_to("zlib-devel", None), &env).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.package, "zlib");
        assert_eq!(outcome.branch.as_deref(), Some("c9s"));
        drop(answers);
        // With nobody to ask it is an error naming the flag.
        let (env, _) = resolving(&world, false);
        let err = run(&change_to("zlib-devel", None), &env).unwrap_err();
        assert!(err.ends_with("with --branch"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn the_one_release_that_builds_a_package_is_its_branch() {
        // `rpms/zlib-ng` has a c11s branch too, which is no release
        // yet: nobody is asked which.
        let world = world(None);
        let (env, repositories) = resolving(&world, false);
        let outcome = run(&change_to("zlib-ng", None), &env).unwrap();
        assert_eq!(outcome.package, "zlib-ng");
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        assert_eq!(repositories.asked(), ["c10s: zlib-ng", "c9s: zlib-ng"]);
    }

    #[test]
    #[serial_test::serial]
    fn a_branch_whose_release_does_not_build_the_package_is_not_offered() {
        let world = world(None);
        block_on(async {
            mount_package(&world.server, "centos-release", &["c9s", "c10s", "c11s"]).await;
            // A c9s branch left over from before the package was one.
            mount_package(&world.server, "zlib-ng", &["c9s", "c10s", "c11s"]).await;
        });
        let source = sandogasa_pkgref::resolve::Provider::new(
            "zlib-ng",
            "src",
            None,
            "1.el11",
            Some("CentOS"),
        );
        let repositories = Arc::new(Repositories::stream().with("c11s", "zlib-ng", vec![source]));
        let env = Env {
            lookup: Some(repositories),
            ..world.env(true)
        };
        let answers = Answers::new(&["1"]);
        let outcome = run(&change_to("zlib-ng", None), &env).unwrap();
        // Two branches to choose from, not three.
        assert_eq!(answers.asked(), ["Choice [1-2]: "]);
        assert_eq!(outcome.branch.as_deref(), Some("c11s"));
    }

    #[test]
    #[serial_test::serial]
    fn a_branch_that_is_no_release_yet_takes_the_name_as_given() {
        let world = world(None);
        let (env, repositories) = resolving(&world, false);
        let outcome = run(&change_to("zlib-ng", Some("c11s")), &env).unwrap();
        assert_eq!(outcome.package, "zlib-ng");
        assert_eq!(outcome.branch.as_deref(), Some("c11s"));
        assert!(repositories.asked().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn an_epel_package_ends_the_run_with_where_to_go() {
        let world = world(Some("tok"));
        let (env, _) = resolving(&world, false);
        let err = run(
            &RunArgs {
                package: Some("htop".to_string()),
                branch: None,
                ..bugfix()
            },
            &env,
        )
        .unwrap_err();
        assert!(err.starts_with("htop is an EPEL package"), "{err}");
        assert!(
            err.ends_with("https://docs.fedoraproject.org/en-US/epel/"),
            "{err}"
        );
        // Nothing was searched or drafted for it, and no project of
        // that name was looked for.
        let asked = world.asked();
        assert!(asked.iter().all(|r| !r.contains("/rest/api/")), "{asked:?}");
        assert!(asked.iter().all(|r| !r.contains("htop")), "{asked:?}");
    }

    #[test]
    #[serial_test::serial]
    fn a_sig_s_build_ends_the_run_before_anything_is_asked() {
        let world = world(Some("tok"));
        let (env, repositories) = resolving(&world, true);
        let before = world.asked().len();
        let answers = Answers::new(&[]);
        let err = run(
            &RunArgs {
                kind: None,
                ..change_to("systemd-258-1.hs.el10.x86_64", None)
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.contains("is a build of the CentOS Hyperscale SIG"),
            "{err}"
        );
        // Not even what kind of change it is.
        assert!(answers.asked().is_empty(), "{:?}", answers.asked());
        assert_eq!(world.asked().len(), before);
        assert!(repositories.asked().is_empty());
        // A report of a security issue that is not public is not
        // mailed to Red Hat for it either.
        let err = run(
            &RunArgs {
                package: Some("systemd-258-1.hs.el10.x86_64".to_string()),
                kind: Some(Kind::Security),
                embargoed: true,
                description: Some("It overflows.".to_string()),
                ..Default::default()
            },
            &env,
        )
        .unwrap_err();
        assert!(
            err.ends_with("https://sigs.centos.org/hyperscale/"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_file_a_stream_package_owns_here_needs_no_lookup() {
        let world = world(None);
        block_on(mount_package(&world.server, "python3.12", &["c9s", "c10s"]));
        let file = world.home.path().join("python3");
        std::fs::write(&file, "").unwrap();
        let path = file.display().to_string();
        let env = Env {
            rpm: Some(fake_rpm(
                world.home.path(),
                "python3\t(none)\t3.12.9\t2.el10\tx86_64\tCentOS\t\
                 python3.12-3.12.9-2.el10.src.rpm\t(none)\t(none)",
            )),
            // No fedrq: the header says it all.
            ..world.env(false)
        };
        let outcome = run(&change_to(&path, None), &env).unwrap();
        assert_eq!(outcome.package, "python3.12");
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        assert_eq!(outcome.asked_for.as_deref(), Some(path.as_str()));
        // A SIG's package owning it ends the run, whatever is asked.
        let env = Env {
            rpm: Some(fake_rpm(
                world.home.path(),
                "systemd\t(none)\t258\t1.hs.el10\tx86_64\tCentOS Hyperscale SIG\t\
                 systemd-258-1.hs.el10.src.rpm\t(none)\t(none)",
            )),
            ..world.env(false)
        };
        let err = run(&change_to(&path, None), &env).unwrap_err();
        assert!(
            err.contains("belongs to systemd-258-1.hs.el10.x86_64, which is a build of"),
            "{err}"
        );
        // Without rpm or fedrq a file names no package.
        let err = run(&change_to(&path, None), &world.env(false)).unwrap_err();
        assert!(err.starts_with("cannot tell which package ships"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn what_nothing_answers_to_is_asked_for_again() {
        let world = world(None);
        let (env, _) = resolving(&world, true);
        // Nothing by that name, then a SIG's build, then a package.
        let answers = Answers::new(&["nosuchpkg", "foo-1-1.hs.el10.noarch", "zlib-ng"]);
        let outcome = run(
            &RunArgs {
                package: None,
                ..change_to("", None)
            },
            &env,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.package, "zlib-ng");
        assert_eq!(outcome.branch.as_deref(), Some("c10s"));
        drop(answers);
        // Given by flag it is an error, saying where else to look.
        let err = run(&change_to("nosuchpkg", None), &env).unwrap_err();
        assert!(
            err.starts_with("CentOS Stream has no package nosuchpkg"),
            "{err}"
        );
        // With whose packages were looked among: one built for another
        // architecture alone is in none of this one's repositories.
        assert!(
            err.ends_with(
                "https://sigs.centos.org/. Only packages built for this machine's \
                 architecture were looked among: --arch names another"
            ),
            "{err}"
        );
        let other = RunArgs {
            arch: Some("testarch".to_string()),
            ..change_to("nosuchpkg", None)
        };
        let err = run(&other, &env).unwrap_err();
        assert!(
            err.ends_with("Only packages built for testarch were looked among (--arch)"),
            "{err}"
        );
    }

    /// The report of an issue that is not public takes the package as
    /// typed: neither `rpm` nor the repositories are asked what a file
    /// or a build belongs to.
    #[test]
    #[serial_test::serial]
    fn an_embargoed_report_resolves_nothing() {
        let world = world(Some("tok"));
        let ran = world.home.path().join("rpm-ran");
        let script = world.home.path().join("rpm.sh");
        std::fs::write(&script, format!("touch '{}'\nexit 1\n", ran.display())).unwrap();
        let repositories = Arc::new(Repositories::stream());
        let env = Env {
            rpm: Some(Rpm::new(vec![
                "sh".to_string(),
                script.display().to_string(),
            ])),
            lookup: Some(repositories.clone()),
            ..world.env(false)
        };
        // A path is a file's, and said to be. An RPM file is named by
        // the build its name spells, not by where it is on the person's
        // disk.
        let build = "zlib-devel-1.2.11-40.el9.x86_64";
        let rpm = "/home/someone/rpms/zlib-devel-1.2.11-40.el9.x86_64.rpm";
        for (typed, named) in [
            ("/usr/bin/python3", "File: /usr/bin/python3"),
            (build, "Package: zlib-devel-1.2.11-40.el9.x86_64"),
            (rpm, "Package: zlib-devel-1.2.11-40.el9.x86_64"),
        ] {
            let outcome = run(
                &RunArgs {
                    package: Some(typed.to_string()),
                    kind: Some(Kind::Security),
                    embargoed: true,
                    description: Some("It overflows.".to_string()),
                    ..Default::default()
                },
                &env,
            )
            .unwrap();
            assert!(named.ends_with(&outcome.package), "{}", outcome.package);
            let body = outcome.mail.unwrap().body;
            assert!(body.contains(&format!("\n{named}\n")), "{body}");
            assert!(!body.contains("/home/someone"), "{body}");
        }
        assert!(world.asked().is_empty(), "{:?}", world.asked());
        assert!(repositories.asked().is_empty());
        assert!(!ran.exists(), "rpm was run");
    }

    #[test]
    #[serial_test::serial]
    fn the_process_own_environment_is_detected() {
        let env = Env::detect(None).unwrap();
        assert_eq!(env.cwd, std::env::current_dir().unwrap());
        assert_eq!(env.prep.centpkg, ["centpkg"]);
        assert!(USER_AGENT.starts_with("centos-contribute/"));
        // The repositories asked are this machine's architecture's, or
        // --arch's: one no host has, so the test reads the same on all.
        assert_eq!(lookup_of(None).arch, None);
        assert_eq!(
            lookup_of(Some("testarch")).arch.as_deref(),
            Some("testarch")
        );
        assert!(Env::detect(Some("testarch")).is_ok());
    }
}
