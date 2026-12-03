// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `retire` subcommand.
//!
//! Closes a tracking issue classified as `retire-issue` by
//! `status` — i.e. one where JIRA has been resolved and the
//! package is no longer tagged in the proposed_updates
//! `-release` Koji tag, so the tracking issue is just leftover
//! bookkeeping.
//!
//! Safety-first flow: fetch the issue, verify both conditions,
//! prompt the user, leave an audit-trail comment, then close.
//! `--force` skips the condition checks, `--yes` skips the
//! prompt.
//!
//! A change retired as landed is also offered to each of its RHEL
//! issues still open, through `sandogasa_cbs::rhel_jira` (#303), and
//! the audit note records which were told, with the comment, and why
//! the others were not.

use std::process::ExitCode;

use sandogasa_koji::{list_tagged_nvrs, parse_nvr_name};

use sandogasa_cbs::rhel_jira;

use crate::dump_inventory::proposed_updates_tag;
use crate::gitlab;
use crate::status::{fetch_proposed_updates_nvrs, fetch_stream_nvrs, stream_newer_than_proposed};
use crate::utils::{Check, parse_jira_keys_from_body, report_check};

/// Why a Proposed Update is retired — the one question the operator
/// answers: is the problem fixed in stock, or is the SIG giving up?
/// How it got fixed is read from the evidence and becomes the label
/// (see [`Reason::label`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Reason {
    /// The problem is fixed in stock — by the SIG's MR merging, or
    /// another way (labeled `superseded`).
    Landed,
    /// The SIG gives up on the change for its own reasons (Bugzilla's
    /// CANTFIX).
    Abandoned,
    /// Red Hat said no: the RHEL issue was closed `Not a Bug`, `Won't
    /// Do`, `Obsolete` or the like.
    Declined,
    /// Red Hat never responded: the RHEL issue was closed with no sign
    /// of a fix, as for inactivity, and the change went nowhere.
    Unanswered,
}

impl Reason {
    /// The label put on the tracking issue: `landed` when the SIG's
    /// own MR merged, `superseded` when the fix reached stock another
    /// way — a stock commit naming it, the RHEL issue resolved, or the
    /// operator's own verification — and `abandoned`.
    pub fn label(self, mr_merged: bool) -> &'static str {
        match self {
            Reason::Landed if mr_merged => "landed",
            Reason::Landed => "superseded",
            Reason::Abandoned => "abandoned",
            Reason::Declined => "declined",
            Reason::Unanswered => "unanswered",
        }
    }

    /// The GitLab work-item status the issue closes with.
    pub fn work_item_status(self) -> &'static str {
        match self {
            Reason::Landed => "Done",
            Reason::Abandoned | Reason::Declined | Reason::Unanswered => "Won't do",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "landed" | "fixed" | "l" | "f" => Some(Reason::Landed),
            "abandoned" | "a" => Some(Reason::Abandoned),
            "declined" | "d" => Some(Reason::Declined),
            "unanswered" | "u" => Some(Reason::Unanswered),
            _ => None,
        }
    }
}

/// What is known about the change when it is retired, the material
/// the reason is inferred from and checked against.
#[derive(Debug, Default)]
pub struct RetireFacts {
    /// The upstream MR the tracking issue names, and its state as
    /// GitLab reports it (`None` when it could not be read).
    pub mr_url: Option<String>,
    pub mr_state: Option<String>,
    /// The MR's title, when it could be read.
    pub mr_title: Option<String>,
    /// The SIG's `-release` build and stock's build.
    pub release_nvr: Option<String>,
    pub stream_nvr: Option<String>,
    /// Why the problem counts as fixed in stock, when something says
    /// so: `MR merged`, a stock commit naming the change, the RHEL
    /// issue resolved as Done, or the operator's own verification.
    pub landed_by: Option<String>,
    /// Why it does not count as landed though something suggested it:
    /// stock lacks a patch the update adds, or has not built it yet.
    pub landed_doubt: Option<String>,
    /// When the evidence shows the change in stock, and that evidence
    /// in a few words (#92).
    pub fix_on: Option<chrono::NaiveDate>,
    pub fix_summary: Option<String>,
    /// The RHEL issue's resolution, when it is resolved.
    pub jira_resolution: Option<String>,
    /// Every RHEL issue the update resolves was declined (#88).
    pub jira_declined: bool,
    /// Every one was closed with no sign of a fix: no answer (#88).
    pub jira_unanswered: bool,
    /// The stock build a person named as carrying the fix, to record
    /// on the issue.
    pub recorded_fix: Option<String>,
}

impl RetireFacts {
    pub fn mr_merged(&self) -> bool {
        self.mr_state.as_deref() == Some("merged")
    }

    /// Stock is past the SIG's build with nothing saying the fix is
    /// in — the rebase case, never a reason to retire.
    pub fn stock_past_without_evidence(&self) -> bool {
        self.landed_by.is_none()
            && stream_newer_than_proposed(self.release_nvr.as_deref(), self.stream_nvr.as_deref())
    }
}

/// The reason the facts point at, if they point anywhere: landed on
/// evidence, abandoned when the RHEL issue was closed without a fix.
/// Stock being past the SIG's build points at a rebase, not here.
pub fn suggest_reason(f: &RetireFacts) -> Option<Reason> {
    if f.landed_by.is_some() {
        return Some(Reason::Landed);
    }
    if f.jira_declined {
        return Some(Reason::Declined);
    }
    if f.jira_unanswered {
        return Some(Reason::Unanswered);
    }
    f.jira_resolution.as_deref().map(|_| Reason::Abandoned)
}

/// What was found about the change, for a person to read before
/// answering why it is retired: its MR, the SIG's and stock's builds,
/// and what says the change is in stock, or why it does not count.
pub fn facts_summary(f: &RetireFacts) -> String {
    let mut out = String::from("\nFound:\n");
    if let Some(url) = &f.mr_url {
        let title = match f.mr_title.as_deref().filter(|t| !t.is_empty()) {
            Some(t) => format!("\"{t}\", "),
            None => String::new(),
        };
        let state = match (f.mr_state.as_deref(), f.fix_on) {
            (Some("merged"), Some(on)) => format!("merged on {on}"),
            (Some(state), _) => state.to_string(),
            (None, _) => "state unknown".to_string(),
        };
        out.push_str(&format!("  MR:       {title}{state}\n            {url}\n"));
    }
    out.push_str(&format!(
        "  SIG:      {}\n  stock:    {}\n",
        f.release_nvr.as_deref().unwrap_or("no build tagged"),
        f.stream_nvr.as_deref().unwrap_or("unknown")
    ));
    let in_stock = match (&f.landed_by, &f.landed_doubt) {
        (Some(by), _) => format!("yes: {by}"),
        (None, Some(doubt)) => format!("not counted: {doubt}"),
        (None, None) => "nothing on record says so".to_string(),
    };
    out.push_str(&format!("  in stock: {in_stock}\n\n"));
    out
}

/// What has to hold for the reason, beyond the build being untagged:
/// landed wants the evidence (or the operator's word, recorded as
/// such), abandoned nothing more.
pub fn reason_check(reason: Reason, f: &RetireFacts) -> Check {
    match reason {
        Reason::Landed => match (&f.landed_by, &f.landed_doubt) {
            (Some(why), _) => Check::Pass(why.clone()),
            (None, Some(doubt)) => Check::Fail(format!(
                "{doubt}; verify it yourself at the prompt, or --force"
            )),
            (None, None) => Check::Fail(
                "nothing says the fix is in stock: the MR is not merged and no stock commit \
                 names the change (its RHEL key, CVE or title); verify it yourself at the \
                 prompt, or --force"
                    .to_string(),
            ),
        },
        Reason::Abandoned => Check::Pass("the SIG's call; nothing to verify".to_string()),
        // Said of Red Hat, so Jira has to say it too.
        Reason::Declined if f.jira_declined => Check::Pass(format!(
            "Red Hat declined it (RHEL issue closed {})",
            f.jira_resolution.as_deref().unwrap_or("without a fix")
        )),
        Reason::Declined => Check::Fail(
            "nothing on record says Red Hat declined it: no RHEL issue was closed Not a Bug, \
             Won't Do or the like; retire it as abandoned or unanswered, or --force"
                .to_string(),
        ),
        Reason::Unanswered if f.jira_unanswered => Check::Pass(
            "the RHEL issue was closed with no sign of a fix, as for inactivity".to_string(),
        ),
        // An issue left open with nobody answering is the SIG's
        // judgment, as for abandoned.
        Reason::Unanswered => Check::Pass("the SIG's judgment: no response".to_string()),
    }
}

/// The note left on the upstream MR when the SIG retires the change
/// it carries, so its reviewers hear it from the SIG rather than from
/// a closed tracking issue nobody follows.
pub fn mr_note_body(reason: Reason, f: &RetireFacts, issue_url: &str) -> String {
    let what = match reason {
        Reason::Landed => format!(
            "the problem this change addresses is fixed in CentOS Stream now ({}), so the \
             CentOS Proposed Updates SIG has retired its Proposed Update carrying it. This \
             merge request can be closed if it is not already.",
            f.landed_by.as_deref().unwrap_or("fixed in stock")
        ),
        Reason::Abandoned => "the CentOS Proposed Updates SIG is withdrawing this change and \
             closing this merge request with it; the Proposed Update that carried it is \
             retired."
            .to_string(),
        Reason::Declined => format!(
            "Red Hat declined this change (its RHEL issue was closed {}), so the CentOS \
             Proposed Updates SIG is withdrawing it and closing this merge request; the \
             Proposed Update that carried it is retired.",
            f.jira_resolution.as_deref().unwrap_or("without a fix")
        ),
        Reason::Unanswered => "this change got no response, and its RHEL issue was closed \
             without a fix, so the CentOS Proposed Updates SIG is withdrawing it and closing \
             this merge request; the Proposed Update that carried it is retired. It can be \
             proposed again."
            .to_string(),
    };
    format!(
        "Note from the SIG: {what}\n\nTracking issue: {issue_url}\n\n<!-- cpu-sig-tracker: retired {} -->\n",
        reason.label(f.mr_merged())
    )
}

/// How the change reached stock, for the RHEL issue comment, in Jira's
/// wiki markup: the merged MR, linked by its title, and the day it
/// merged; else what says it is in stock, with stock's build when that
/// does not name it.
pub fn jira_evidence(f: &RetireFacts) -> String {
    if f.mr_merged()
        && let Some(url) = &f.mr_url
    {
        let link = match f
            .mr_title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            Some(t) => format!("the merge request [{}|{url}]", wiki_text(t)),
            None => format!("[the merge request|{url}]"),
        };
        return match f.fix_on {
            Some(on) => format!("{link} was merged on {on}"),
            None => format!("{link} was merged"),
        };
    }
    let by = f.landed_by.as_deref().unwrap_or("it is fixed in stock");
    match &f.stream_nvr {
        Some(nvr) if !by.contains(nvr.as_str()) => format!("{by}; stock's build is {nvr}"),
        _ => by.to_string(),
    }
}

/// Asks a yes-or-no question with the answer Enter gives, and returns
/// the answer, or `None` when the prompt could not be read.
pub type Ask<'a> = &'a mut dyn FnMut(&str, bool) -> Option<bool>;

/// What became of the comment planned for one RHEL issue, for the note
/// on the tracking issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JiraOutcome {
    /// Posted, with this body.
    Posted { key: String, body: String },
    /// The person answered no.
    Declined { key: String },
    /// Not asked, so not posted, for this reason: `--yes`, no terminal,
    /// or a prompt that could not be read.
    NotAsked { key: String, why: String },
    /// No comment was planned, for this reason.
    Skipped { key: String, reason: String },
    /// Posting failed with this error.
    Failed { key: String, error: String },
}

/// One RHEL issue once asked about: a comment to post, or settled
/// without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JiraStep {
    Post(rhel_jira::Plan),
    Settled(JiraOutcome),
}

/// Ask about each planned comment, before anything is written:
/// `ask(question, default)` with the plan's suggestion as the default,
/// or, with `ask` `None`, nobody is asked and nothing is posted, for
/// the reason `unasked`, as a comment in Jira cannot be edited
/// afterwards.
pub fn ask_jira(
    plans: Vec<rhel_jira::Plan>,
    mut ask: Option<Ask<'_>>,
    unasked: &str,
) -> Vec<JiraStep> {
    plans
        .into_iter()
        .map(|plan| {
            let key = plan.key().to_string();
            if let Some(reason) = plan.reason() {
                return JiraStep::Settled(JiraOutcome::Skipped { key, reason });
            }
            let Some(ask) = ask.as_deref_mut() else {
                return JiraStep::Settled(JiraOutcome::NotAsked {
                    key,
                    why: unasked.to_string(),
                });
            };
            match ask(&format!("Comment on {key}?"), plan.suggested()) {
                Some(true) => JiraStep::Post(plan),
                Some(false) => JiraStep::Settled(JiraOutcome::Declined { key }),
                None => JiraStep::Settled(JiraOutcome::NotAsked {
                    key,
                    why: "the prompt could not be read".to_string(),
                }),
            }
        })
        .collect()
}

/// Post the comments [`ask_jira`] was told to, with `post`.
pub fn post_asked(
    steps: Vec<JiraStep>,
    mut post: impl FnMut(&rhel_jira::Plan) -> Result<(), String>,
) -> Vec<JiraOutcome> {
    steps
        .into_iter()
        .map(|step| match step {
            JiraStep::Settled(o) => o,
            JiraStep::Post(plan) => {
                let key = plan.key().to_string();
                match (post(&plan), plan) {
                    (Ok(()), rhel_jira::Plan::Post { body, .. }) => {
                        JiraOutcome::Posted { key, body }
                    }
                    (Ok(()), _) => JiraOutcome::Skipped {
                        key,
                        reason: "nothing to post".to_string(),
                    },
                    (Err(error), _) => JiraOutcome::Failed { key, error },
                }
            }
        })
        .collect()
}

/// The note on the tracking issue saying what each RHEL issue was told,
/// quoted, or why it was not, so the issue keeps that context; empty
/// when there were none.
pub fn jira_audit(outcomes: &[JiraOutcome]) -> String {
    if outcomes.is_empty() {
        return String::new();
    }
    let issues = if outcomes.len() == 1 {
        "issue"
    } else {
        "issues"
    };
    let mut out = format!("Comments on the RHEL Jira {issues}:\n\n");
    for o in outcomes {
        let line = match o {
            JiraOutcome::Posted { key, body } => {
                let quoted: Vec<String> = body
                    .trim_end()
                    .lines()
                    .map(|l| format!("  > {l}").trim_end().to_string())
                    .collect();
                format!(
                    "- {key}: commented ({}):\n\n{}\n",
                    rhel_jira::browse_url(key),
                    quoted.join("\n")
                )
            }
            JiraOutcome::Declined { key } => format!("- {key}: no comment, declined at the prompt"),
            JiraOutcome::NotAsked { key, why } => format!("- {key}: no comment, {why}"),
            JiraOutcome::Skipped { key, reason } => format!("- {key}: no comment, {reason}"),
            JiraOutcome::Failed { key, error } => format!("- {key}: the comment failed: {error}"),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out.trim_end().to_string()
}

const KOJI_PROFILE: &str = "cbs";

#[derive(clap::Args)]
// The shared notes flags, worded for where the notes go here.
#[command(
    mut_arg("notes", |a| a.help("Notes to add to the RHEL issue comment, inline")),
    mut_arg("notes_file", |a| a
        .help("Read the notes to add to the RHEL issue comment from a file"))
)]
pub struct RetireArgs {
    /// Tracking issue URL (`/-/issues/<n>` or `/-/work_items/<n>`),
    /// or a package name, resolved through the SIG's open tracking
    /// issues (`list-issues`).
    pub issue: String,

    /// With a package name: the release to retire it in (e.g.
    /// `c10s`), when it is tracked in several.
    #[arg(long, help_heading = "Selection")]
    pub release: Option<String>,

    /// Why: landed (fixed in stock; `superseded` when not by the SIG's
    /// own MR), declined (Red Hat said no), unanswered (Red Hat never
    /// responded) or abandoned (the SIG's own call). Inferred from the
    /// MR, stock and the RHEL issues when omitted, and asked at a
    /// terminal.
    #[arg(long, value_enum, help_heading = "Reason")]
    pub reason: Option<Reason>,

    /// With `--reason landed` and nothing on record: the stock build
    /// that carries the fix, as you verified it. Recorded on the issue
    /// for `timeline`; asked for at a terminal otherwise.
    #[arg(long, value_name = "NVR", requires = "reason", help_heading = "Reason")]
    pub stock_fix: Option<String>,

    /// Also assign the issue to you as it is closed.
    ///
    /// Without this you are asked, unless -y is given: a
    /// non-interactive run must not reassign work nobody asked
    /// it to.
    #[arg(long, help_heading = "Writing")]
    pub claim: bool,

    /// Skip the precondition checks (build untagged, and what the
    /// reason needs). Use when the tool can't reach Koji/GitLab or
    /// when you're sure the conditions hold.
    #[arg(long, help_heading = "Writing")]
    pub force: bool,

    #[command(flatten, next_help_heading = "Writing")]
    pub notes: sandogasa_cli::NotesArgs,

    /// Skip the interactive confirmation prompt.
    #[arg(short, long, help_heading = "Writing")]
    pub yes: bool,

    /// Print progress to stderr.
    #[arg(short, long, help_heading = "Output")]
    pub verbose: bool,
}

pub fn run(args: &RetireArgs) -> ExitCode {
    match run_inner(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn run_inner(args: &RetireArgs) -> Result<(), Box<dyn std::error::Error>> {
    // A mistyped notes file fails before anything is read, and notes
    // that would go nowhere are refused as early.
    let notes = args.notes.read()?;
    if notes.is_some() && args.yes {
        return Err("--notes go into a RHEL issue comment, which --yes never posts".into());
    }
    if notes.is_some() && args.reason.is_some_and(|r| r != Reason::Landed) {
        return Err(
            "--notes go into the RHEL issue comment, which only --reason landed gets".into(),
        );
    }
    let issue_url = resolve_issue(args)?;
    let (_parsed_base, project_path, iid) = gitlab::parse_issue_url(&issue_url)?;
    // parse_issue_url extracts the host from the user-supplied
    // URL, but we route API calls through `gitlab_base()` so
    // tests can override via `CPU_SIG_TRACKER_GITLAB_BASE`.
    // In production both are gitlab.com so there's no
    // visible change.
    if args.verbose {
        eprintln!("[cpu-sig-tracker] fetching issue {project_path}!{iid}");
    }
    let client = gitlab::client(&crate::utils::gitlab_base(), &project_path)?;
    let issue = client.issue(iid)?;

    if issue.state == "closed" {
        eprintln!("issue already closed: {}", issue.web_url);
        return Ok(());
    }

    let body = issue.description.as_deref().unwrap_or("");
    // The tool's own issues say the release on a body line; a
    // hand-filed one says it with its label, or the operator does.
    let release = parse_release_from_body(body)
        .or_else(|| args.release.clone())
        .or_else(|| release_from_labels(&issue.labels))
        .ok_or(
            "no release: the issue body has no `- **Release**:` line and no `c<N>s` label; \
             pass --release",
        )?;
    let package = gitlab::package_from_issue_url(&issue.web_url)
        .ok_or("could not derive package name from issue URL")?;
    let jira_keys = parse_jira_keys_from_body(body);

    // The RHEL issues: informational, and one source of the reason.
    // Every one the update resolves counts.
    let jira_check = crate::jira::check_all_resolved(&jira_keys, args.verbose);
    // Context, not a check: stock's evidence decides (#89), worded as
    // untag words it (crate::landed).
    println!("{}", crate::landed::jira_note(jira_check.check.detail()));

    // Precondition: no pu build tagged (retire follows untag).
    let build_check = check_package_untagged(&release, package, args.verbose);
    report_check("no pu build tagged", &build_check);

    // What the reason is judged against: the MR, stock and its
    // history, the RHEL resolution.
    let mut facts = gather_facts(&issue, package, &release, &jira_check, args.verbose);
    if facts.stock_past_without_evidence() {
        eprintln!(
            "note: stock {} is past the SIG's {} but nothing says the fix is in it — that is \
             the rebase case (`ping` says rebase-build), not a reason to retire",
            facts.stream_nvr.as_deref().unwrap_or("?"),
            facts.release_nvr.as_deref().unwrap_or("?")
        );
    }
    // What the reason is judged on, before it is asked for.
    print!("{}", facts_summary(&facts));
    let reason = resolve_reason(args, &facts)?;
    // The fix in stock with nothing on record saying so: the operator
    // can say so — naming the stock build that carries it, which goes
    // on the issue for `timeline` — and the audit note says who did.
    if reason == Reason::Landed && facts.landed_by.is_none() {
        use std::io::IsTerminal;
        let named = match &args.stock_fix {
            Some(nvr) => Some(nvr.clone()),
            None if !args.yes && std::io::stdin().is_terminal() => {
                if sandogasa_cli::confirm(
                    &format!(
                        "Nothing on record says the fix is in stock ({}). Have you verified it is?",
                        facts.stream_nvr.as_deref().unwrap_or("stock build unknown")
                    ),
                    false,
                )? {
                    ask_stock_fix(facts.stream_nvr.as_deref())
                } else {
                    None
                }
            }
            None => None,
        };
        if let Some(nvr) = named {
            facts.landed_by = Some(verified_by_operator(&nvr));
            facts.recorded_fix = Some(nvr);
        }
    }
    if notes.is_some() && (reason != Reason::Landed || jira_keys.is_empty()) {
        return Err(
            "--notes go into the RHEL issue comment, which only a change retired as landed, with \
             a RHEL issue, gets"
                .into(),
        );
    }
    let label = reason.label(facts.mr_merged());
    let reason_check = reason_check(reason, &facts);
    report_check(&format!("reason {label}"), &reason_check);

    let preconditions_ok =
        matches!(&build_check, Check::Pass(_)) && matches!(&reason_check, Check::Pass(_));
    if !preconditions_ok && !args.force {
        // Untagging is run by a person (it changes CBS), so the command
        // is printed for them rather than run from here.
        if !matches!(&build_check, Check::Pass(_)) {
            eprintln!(
                "\nThe build is still tagged. Untag it, then retire again:\n  {}",
                untag_command(package, &release)
            );
        }
        return Err(
            "retire preconditions not met; re-run with --force to override or fix the \
             underlying state"
                .into(),
        );
    }

    // The MR, when it is still open, is told; a change retired without
    // a fix has its MR, the SIG's own, closed with it.
    let mr_open = facts.mr_state.as_deref() == Some("opened");
    let close_mr = mr_open && reason != Reason::Landed;

    println!();
    println!("Will close {}", issue.web_url);
    println!("  title:   {}", issue.title);
    println!("  package: {package}");
    println!("  release: {release}");
    println!("  reason:  {label} (status {})", reason.work_item_status());
    if let Some(url) = &facts.mr_url {
        println!(
            "  MR:      {url} — {}{}",
            facts.mr_state.as_deref().unwrap_or("state unknown"),
            if close_mr {
                "; a note, then closed"
            } else if mr_open {
                "; a note"
            } else {
                ""
            }
        );
    }
    let start_date = derive_start_date(package, &release, &issue, args.verbose);
    if let Some((date, source)) = &start_date {
        println!("  start_date: {date} (from {source})");
    }
    // Landed: the day the evidence shows it in stock, not Jira's, which
    // can be months later (#92); otherwise the day Jira settled it.
    let due = match (reason, facts.fix_on) {
        (Reason::Landed, Some(on)) => Some((
            on,
            facts
                .fix_summary
                .clone()
                .unwrap_or_else(|| "the evidence".to_string()),
        )),
        _ => jira_check
            .resolution_date
            .map(|d| (d, "JIRA resolutiondate".to_string())),
    };
    if let Some((date, source)) = &due {
        println!("  due_date: {date} (from {source})");
    }
    // The evidence goes on the issue, so it is there after the build is
    // gone; with Jira's record beside it when that says otherwise.
    let evidence_line = match (reason, &facts.recorded_fix, facts.fix_on, &facts.stream_nvr) {
        (Reason::Landed, None, Some(on), Some(stock)) => Some(crate::landed::stock_fix_line(
            stock,
            on,
            facts.fix_summary.as_deref().unwrap_or("the evidence"),
            crate::landed::jira_disagreement(
                &jira_keys,
                jira_check.fixed,
                jira_check.resolution_name.as_deref(),
                jira_check.resolution_date,
                Some(on),
            )
            .as_deref(),
        )),
        _ => None,
    };
    if let Some(line) = &evidence_line {
        println!("  records: {line}");
    }
    // A change that landed, on evidence or the operator's word, is
    // offered to its RHEL issues still open; one forced through without
    // either is not, as a Jira comment cannot be taken back.
    let jira_plans = if reason == Reason::Landed && facts.landed_by.is_some() {
        plan_jira(
            &jira_keys,
            &facts,
            package,
            &release,
            &issue.web_url,
            notes.as_deref(),
            args.verbose,
        )
    } else {
        if reason == Reason::Landed && !jira_keys.is_empty() {
            println!("  RHEL issues: no comment, as nothing on record says the change is in stock");
        }
        Vec::new()
    };
    if notes.is_some() && !jira_plans.iter().any(|p| p.reason().is_none()) {
        eprintln!("warning: no RHEL issue gets a comment, so the notes are not posted");
    }
    for plan in &jira_plans {
        print!("\n{}", plan.describe(crate::ping::JIRA_SET_UP));
    }
    if !jira_plans.is_empty() {
        println!();
    }
    if !args.yes && !sandogasa_cli::confirm("Proceed?", false)? {
        eprintln!("aborted.");
        return Ok(());
    }

    // Each comment asked about on its own, as `cbspkg promote` does,
    // before anything is written; posted only once the issue is closed.
    let jira_steps = {
        use std::io::IsTerminal;
        let mut confirm = |q: &str, default: bool| sandogasa_cli::confirm(q, default).ok();
        let (ask, unasked): (Option<Ask<'_>>, _) = if args.yes {
            (None, "--yes posts nothing to Jira")
        } else if !std::io::stdin().is_terminal() {
            (None, "no terminal to confirm the comment at")
        } else {
            (Some(&mut confirm), "")
        };
        ask_jira(jira_plans, ask, unasked)
    };
    let note = compose_audit_note(
        &jira_keys,
        &jira_check.check,
        &build_check,
        args.force,
        Some((label, &reason_check)),
    );
    if args.verbose {
        eprintln!("[cpu-sig-tracker] posting audit note");
    }
    client.add_note(iid, &note)?;

    // What a person established, or the evidence showed, goes on the
    // issue, where timeline reads it ahead of any inference.
    let fix_line = match &facts.recorded_fix {
        Some(nvr) => {
            let who = whoami().unwrap_or_else(|| "the operator".to_string());
            Some(crate::utils::format_stock_fix_line(
                nvr,
                &who,
                chrono::Utc::now().date_naive(),
            ))
        }
        None => evidence_line.clone(),
    };
    if let Some(line) = &fix_line
        && let Err(e) = client.edit_issue(
            iid,
            &gitlab::IssueUpdate {
                description: Some(crate::utils::with_stock_fix_line(body, line)),
                ..Default::default()
            },
        )
    {
        eprintln!("warning: could not record the stock fix on the issue: {e}");
    }

    // Flip the work-item status so browsers of the GitLab UI see a
    // terminal state, not just a closed issue: "Done" for a change
    // that made it (landed or superseded), "Won't do" for one given up.
    let terminal_status = reason.work_item_status();
    if args.verbose {
        eprintln!("[cpu-sig-tracker] setting work-item status to {terminal_status}");
    }
    if let Err(e) = client.set_work_item_status(iid, terminal_status) {
        eprintln!("warning: could not set work-item status to {terminal_status}: {e}");
    }

    // Stamp start_date / due_date via GraphQL — REST
    // PUT /issues ignores these for work items.
    let formatted_start = start_date
        .as_ref()
        .map(|(d, _)| d.format("%Y-%m-%d").to_string());
    let formatted_due = due.as_ref().map(|(d, _)| d.format("%Y-%m-%d").to_string());
    if formatted_start.is_some() || formatted_due.is_some() {
        if args.verbose {
            eprintln!("[cpu-sig-tracker] setting start_date/due_date via GraphQL");
        }
        if let Err(e) =
            client.set_work_item_dates(iid, formatted_start.as_deref(), formatted_due.as_deref())
        {
            eprintln!("warning: could not set start/due dates: {e}");
        }
    }

    // Whether to take the issue as well as close it. Asked after the
    // preconditions and the audit note, so the question only arises for an
    // issue actually being retired.
    let claim = resolve_issue_claim(args)?;
    if args.verbose {
        eprintln!("[cpu-sig-tracker] closing issue");
    }
    let update = gitlab::IssueUpdate {
        state_event: Some("close".to_string()),
        // The reason, as a label a search can find.
        add_labels: Some(label.to_string()),
        // Replaces the assignee set rather than adding to it, which is
        // what claiming means here: a retired issue's owner is whoever
        // retired it.
        assignee_ids: claim.as_ref().map(|(id, _)| vec![*id]),
        ..Default::default()
    };
    client.edit_issue(iid, &update)?;

    match &claim {
        Some((_, who)) => eprintln!("closed {} (assigned to {who})", issue.web_url),
        None => eprintln!("closed {}", issue.web_url),
    }

    // Tell the MR, and close it when the SIG withdraws the change.
    if mr_open && let Some(url) = &facts.mr_url {
        tell_mr(url, reason, &facts, &issue.web_url, close_mr, args.verbose);
    }

    // The RHEL issues last, once the update is retired, and what each
    // was told goes on the tracking issue.
    let mut jira = None;
    let outcomes = post_asked(jira_steps, |plan| post_jira(&mut jira, plan));
    let told = jira_audit(&outcomes);
    if !told.is_empty()
        && let Err(e) = client.add_note(iid, &told)
    {
        eprintln!("warning: could not record on the issue what the RHEL issues were told: {e}");
    }
    Ok(())
}

/// Read what the reason is inferred from and checked against. Every
/// lookup is best-effort: a MR or a stock history that cannot be read
/// leaves its fact unknown, and the reason then has to come from the
/// operator (or --force).
fn gather_facts(
    issue: &gitlab::Issue,
    package: &str,
    release: &str,
    jira: &crate::jira::JiraCheck,
    verbose: bool,
) -> RetireFacts {
    let release_nvr = fetch_proposed_updates_nvrs(release, verbose).remove(package);
    let stream_nvr = fetch_stream_nvrs(release, &[package.to_string()], verbose).remove(package);
    // Whether it landed is the answer untag acts on too: one function
    // gives it to both (see crate::landed).
    let landed = crate::landed::landed(
        issue,
        package,
        release,
        release_nvr.as_deref(),
        stream_nvr.as_deref(),
        crate::landed::JiraFacts {
            fixed: jira.fixed.then(|| jira.check.detail()),
            on: jira.resolution_date,
        },
        verbose,
    );
    RetireFacts {
        jira_resolution: jira.resolution_name.clone(),
        jira_declined: jira.declined,
        jira_unanswered: jira.unanswered,
        mr_url: landed.mr_url,
        mr_state: landed.mr_state,
        mr_title: landed.mr_title,
        landed_by: landed.by,
        landed_doubt: landed.doubt,
        fix_on: landed.on,
        fix_summary: landed.summary,
        release_nvr,
        stream_nvr,
        ..Default::default()
    }
}

/// The reason: `--reason`, else the facts' suggestion — taken as is
/// with `-y`, offered as the default at a terminal — else an error
/// naming the choices, since a run nobody watches must not guess why
/// a change is being dropped.
fn resolve_reason(
    args: &RetireArgs,
    f: &RetireFacts,
) -> Result<Reason, Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    if let Some(r) = args.reason {
        return Ok(r);
    }
    let suggested = suggest_reason(f);
    if args.yes || !std::io::stdin().is_terminal() {
        return suggested.ok_or_else(|| {
            "no reason could be inferred (MR not merged, no stock commit names the change, RHEL \
             issue open); pass --reason landed|abandoned"
                .into()
        });
    }
    ask_reason(suggested, |q| {
        use std::io::{BufRead, Write};
        eprint!("{q}");
        std::io::stderr().flush().ok()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).ok()?;
        Some(line)
    })
}

/// Ask for the reason with `suggested` as the default, through `read`
/// (given the prompt, answering the line or `None` on EOF).
fn ask_reason(
    suggested: Option<Reason>,
    read: impl FnOnce(&str) -> Option<String>,
) -> Result<Reason, Box<dyn std::error::Error>> {
    let default = suggested
        .map(|r| format!(", default {}", r.label(true)))
        .unwrap_or_default();
    let q = format!(
        "Why retire it? [landed (fixed in stock)/declined (Red Hat said no)/unanswered (no \
         response)/abandoned (our call){default}]: "
    );
    let line = read(&q).unwrap_or_default();
    match (Reason::parse(&line), line.trim().is_empty(), suggested) {
        (Some(r), _, _) => Ok(r),
        (None, true, Some(r)) => Ok(r),
        _ => Err("no reason chosen".into()),
    }
}

/// What the audit note says when the operator, not the record,
/// vouches for the fix being in stock.
fn verified_by_operator(nvr: &str) -> String {
    format!(
        "verified by {}: stock {nvr} carries the fix (no commit on record names it)",
        whoami().unwrap_or_else(|| "the operator".to_string())
    )
}

/// The token's GitLab username, when it can be learned.
fn whoami() -> Option<String> {
    let token = gitlab::load_token().ok()?;
    sandogasa_gitlab::current_user(&crate::utils::gitlab_base(), &token)
        .ok()
        .map(|u| u.username)
}

/// Ask which stock build carries the fix, `default` (stock's current
/// build) on Enter; `None` when nothing is given.
fn ask_stock_fix(default: Option<&str>) -> Option<String> {
    use std::io::{BufRead, Write};
    eprint!(
        "Which stock build carries the fix?{}: ",
        default.map(|d| format!(" [{d}]")).unwrap_or_default()
    );
    std::io::stderr().flush().ok()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    let line = line.trim();
    if line.is_empty() {
        default.map(str::to_string)
    } else {
        Some(line.to_string())
    }
}

/// Leave the reason's note on the open MR and, for an abandoned
/// change, close it — the SIG's own MR, withdrawn with the change.
/// Failures warn: the tracking issue is closed already, and the note
/// can be written by hand.
fn tell_mr(
    url: &str,
    reason: Reason,
    f: &RetireFacts,
    issue_url: &str,
    close: bool,
    verbose: bool,
) {
    let Ok((_, project, iid)) = gitlab::parse_mr_url(url) else {
        eprintln!("warning: unrecognized MR URL {url}; nothing posted there");
        return;
    };
    let client = match gitlab::client(&crate::utils::gitlab_base(), &project) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("warning: cannot reach {project}: {e}; nothing posted on the MR");
            return;
        }
    };
    if verbose {
        eprintln!("[cpu-sig-tracker] noting the retirement on {project}!{iid}");
    }
    match client.add_merge_request_note(iid, &mr_note_body(reason, f, issue_url)) {
        Ok(()) => eprintln!("noted on {url}"),
        Err(e) => eprintln!("warning: could not note on {url}: {e}"),
    }
    if close {
        match client.edit_merge_request(
            iid,
            &sandogasa_gitlab::MergeRequestUpdate {
                state_event: Some("close".to_string()),
            },
        ) {
            Ok(_) => eprintln!("closed {url}"),
            Err(e) => eprintln!("warning: could not close {url}: {e}"),
        }
    }
}

/// Whether to assign the issue to the person retiring it, and to whom.
///
/// The decision matrix is [`sandogasa_cli::claim::resolve_claim`], shared
/// with the Bugzilla-side tools so the two cannot drift: `--claim` claims
/// without asking, `-y` alone declines, and otherwise the user is asked.
/// The identity comes from the token rather than from configuration —
/// GitLab assigns by numeric id, which nobody knows offhand, and the token
/// already says who it belongs to.
/// The tracking issue to retire: the URL given, or the one open
/// tracking issue for the package named — in `--release`, or across
/// releases when one match settles it. Several matches are put to
/// the operator at a terminal; unattended, they are an error naming
/// each, since a run nobody watches must not guess which change to
/// close.
fn resolve_issue(args: &RetireArgs) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::IsTerminal;
    if args.issue.contains("://") {
        return Ok(args.issue.clone());
    }
    let rows =
        crate::list_issues::tracking_issues(args.release.as_deref(), &args.issue, args.verbose)?;
    let interactive = !args.yes && std::io::stdin().is_terminal();
    pick(&rows, &args.issue, interactive, |n| {
        use std::io::{BufRead, Write};
        eprint!("Which one? [1-{n}, empty to abort]: ");
        std::io::stderr().flush().ok()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).ok()?;
        line.trim().parse::<usize>().ok()
    })
}

/// One row is the answer; none is an error; several are listed and,
/// when `interactive`, chosen by number through `ask` (given the
/// count, answering the 1-based pick or `None` to abort).
fn pick(
    rows: &[crate::list_issues::Row],
    package: &str,
    interactive: bool,
    ask: impl FnOnce(usize) -> Option<usize>,
) -> Result<String, Box<dyn std::error::Error>> {
    let url = |r: &crate::list_issues::Row| r.issue_url.clone().unwrap_or_default();
    match rows {
        [] => Err(format!(
            "no open tracking issue for {package}; `list-issues` shows what is tracked"
        )
        .into()),
        [one] => Ok(url(one)),
        many => {
            let listed: Vec<String> = many
                .iter()
                .enumerate()
                .map(|(i, r)| format!("  {}. {} {}  {}", i + 1, r.package, r.release, url(r)))
                .collect();
            if !interactive {
                return Err(format!(
                    "{package} is tracked in {} releases; pass --release, or the issue URL:\n{}",
                    many.len(),
                    listed.join("\n")
                )
                .into());
            }
            eprintln!("{package} is tracked in {} releases:", many.len());
            for l in &listed {
                eprintln!("{l}");
            }
            match ask(many.len()) {
                Some(n) if (1..=many.len()).contains(&n) => Ok(url(&many[n - 1])),
                _ => Err("no tracking issue chosen".into()),
            }
        }
    }
}

fn resolve_issue_claim(
    args: &RetireArgs,
) -> Result<Option<(u64, String)>, Box<dyn std::error::Error>> {
    // Nothing to ask about, so nothing to look up.
    if !args.claim && args.yes {
        return Ok(None);
    }
    let token = gitlab::load_token()?;
    let me = match sandogasa_gitlab::current_user(&crate::utils::gitlab_base(), &token) {
        Ok(me) => me,
        Err(e) => {
            // Not fatal: the issue is still worth closing, and a claim
            // nobody could resolve is better skipped than guessed at.
            eprintln!("warning: could not learn who you are on GitLab, not claiming: {e}");
            return Ok(None);
        }
    };
    let prompt = format!("Also take this issue (assign it to {})?", me.username);
    let claimed = sandogasa_cli::claim::resolve_claim(
        args.claim,
        args.yes,
        Some(&me.username),
        &prompt,
        |p| sandogasa_cli::confirm(p, false).map_err(|e| e.to_string()),
    )?;
    Ok(claimed.map(|username| (me.id, username)))
}

fn check_package_untagged(release: &str, package: &str, verbose: bool) -> Check {
    let tag = match proposed_updates_tag(release) {
        Ok(t) => t,
        Err(e) => return Check::Skipped(e),
    };
    if verbose {
        eprintln!("[cpu-sig-tracker] listing tagged NVRs in {tag}");
    }
    let nvrs = match list_tagged_nvrs(&tag, Some(KOJI_PROFILE)) {
        Ok(v) => v,
        Err(e) => return Check::Skipped(format!("koji list-tagged {tag} failed: {e}")),
    };
    match nvrs.iter().find(|nvr| parse_nvr_name(nvr) == Some(package)) {
        Some(nvr) => Check::Fail(format!(
            "package still tagged as {nvr}; untag it first: {}",
            untag_command(package, release)
        )),
        None => Check::Pass(format!("no {package} build tagged in {tag}")),
    }
}

/// The command that removes the update's build, for the person to run.
fn untag_command(package: &str, release: &str) -> String {
    format!("cpu-sig-tracker untag {package} --release {release}")
}

/// `text` made safe inside a Jira wiki link: what would end the link or
/// open a macro taken out, what would format escaped, and whitespace
/// runs made one space.
fn wiki_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '[' | ']' | '|' | '{' | '}' => out.push(' '),
            '*' | '_' | '+' | '^' | '~' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The comment each RHEL issue would get on the change retired as
/// landed, read a few at a time; without a Jira token nothing is read,
/// and every issue is planned no comment, for that reason.
fn plan_jira(
    keys: &[String],
    facts: &RetireFacts,
    package: &str,
    release: &str,
    tracking_url: &str,
    notes: Option<&str>,
    verbose: bool,
) -> Vec<rhel_jira::Plan> {
    if keys.is_empty() {
        return Vec::new();
    }
    let body =
        rhel_jira::retired_comment(package, release, &jira_evidence(facts), tracking_url, notes);
    let can_post = crate::jira::logged_in();
    let found: Vec<_> = if can_post {
        if verbose {
            eprintln!(
                "[cpu-sig-tracker] reading {} and their comments in Jira",
                keys.join(", ")
            );
        }
        sandogasa_cli::block_on(crate::ping::read_jira(keys.to_vec()))
            .unwrap_or_else(|e| keys.iter().map(|_| Err(e.clone())).collect())
    } else {
        keys.iter().map(|_| Ok(None)).collect()
    };
    keys.iter()
        .zip(found)
        .map(|(key, found)| {
            rhel_jira::plan_retired(key, tracking_url, body.clone(), found, can_post)
        })
        .collect()
}

/// Post one planned comment on the client in `jira`, logging in on the
/// first, and say how it went.
fn post_jira(
    jira: &mut Option<Result<sandogasa_jira::JiraClient, String>>,
    plan: &rhel_jira::Plan,
) -> Result<(), String> {
    let client =
        jira.get_or_insert_with(|| sandogasa_cli::block_on(crate::jira::client()).and_then(|r| r));
    let posted = match client {
        Ok(c) => sandogasa_cli::block_on(rhel_jira::post(c, plan)).and_then(|r| r),
        Err(e) => Err(e.clone()),
    };
    match &posted {
        Ok(()) => println!(
            "Commented on {}: {}",
            plan.key(),
            rhel_jira::browse_url(plan.key())
        ),
        Err(e) => eprintln!("warning: could not comment on {}: {e}", plan.key()),
    }
    posted
}

fn compose_audit_note(
    jira_keys: &[String],
    jira_check: &Check,
    build_check: &Check,
    forced: bool,
    reason: Option<(&str, &Check)>,
) -> String {
    let reason_part = match reason {
        Some((label, c)) => format!(" Reason: {label} — {}.", c.detail()),
        None => String::new(),
    };
    let jira_part = if jira_keys.is_empty() {
        String::new()
    } else {
        format!(" JIRA {}: {}", jira_keys.join(", "), jira_check.detail())
    };
    let build_part = format!(" Build: {}", build_check.detail());
    let forced_part = if forced { " (--force)" } else { "" };
    format!(
        "Closing via `cpu-sig-tracker retire`{forced_part}.{reason_part}{jira_part}{build_part}"
    )
}

/// Best-effort start_date for the tracking issue we're about
/// to close.
///
/// Tries Koji's `-release` / `-testing` tags first (matching
/// `file-issue`'s logic). When the build is no longer tagged
/// — the common case at retire-time, since retirement usually
/// follows untagging — falls back to the issue's own
/// `created_at` timestamp, which is a reasonable approximation
/// of when the SIG started tracking the package.
fn derive_start_date(
    package: &str,
    release: &str,
    issue: &gitlab::Issue,
    verbose: bool,
) -> Option<(chrono::NaiveDate, &'static str)> {
    if let Some(date) = crate::file_issue::find_build_start_date(package, release, verbose) {
        return Some((date, "Koji build creation time"));
    }
    issue
        .created_at
        .as_deref()
        .and_then(crate::utils::parse_iso_date)
        .map(|d| (d, "GitLab issue created_at"))
}

/// The `c<N>s` label among an issue's labels, the release a hand-filed
/// tracking issue names that way.
fn release_from_labels(labels: &[String]) -> Option<String> {
    labels
        .iter()
        .find(|l| {
            l.strip_prefix('c')
                .and_then(|r| r.strip_suffix('s'))
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .cloned()
}

/// Find the `c<N>s` release label in `- **Release**: c10s`.
fn parse_release_from_body(body: &str) -> Option<String> {
    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("- **Release**:") {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracked(package: &str, release: &str, url: &str) -> crate::list_issues::Row {
        crate::list_issues::Row {
            release: release.into(),
            package: package.into(),
            status: crate::list_issues::TrackingStatus::Active,
            issue_url: Some(url.into()),
            issue_iid: Some(1),
            mr_url: None,
        }
    }

    #[test]
    fn a_package_name_resolves_to_its_one_issue_or_asks_which() {
        let c9 = tracked(
            "blktrace",
            "c9s",
            "https://gitlab.example/rpms/blktrace/-/issues/1",
        );
        let c10 = tracked(
            "blktrace",
            "c10s",
            "https://gitlab.example/rpms/blktrace/-/issues/2",
        );
        // One match: no question asked.
        let url = pick(std::slice::from_ref(&c9), "blktrace", true, |_| {
            panic!("not asked")
        })
        .unwrap();
        assert_eq!(url, "https://gitlab.example/rpms/blktrace/-/issues/1");
        // None: an error pointing at list-issues.
        let err = pick(&[], "nothing", true, |_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no open tracking issue for nothing") && err.contains("list-issues"));
        // Several, at a terminal: the pick by number.
        let both = [c9, c10];
        let url = pick(&both, "blktrace", true, |n| {
            assert_eq!(n, 2);
            Some(2)
        })
        .unwrap();
        assert_eq!(url, "https://gitlab.example/rpms/blktrace/-/issues/2");
        assert!(pick(&both, "blktrace", true, |_| None).is_err());
        assert!(pick(&both, "blktrace", true, |_| Some(7)).is_err());
        // Several, unattended: an error that lists them and names --release.
        let err = pick(&both, "blktrace", false, |_| panic!("not asked"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("--release") && err.contains("issues/1") && err.contains("issues/2"),
            "{err}"
        );
    }

    fn facts(mr_state: Option<&str>, release: Option<&str>, stream: Option<&str>) -> RetireFacts {
        RetireFacts {
            mr_url: Some("https://gitlab.example/rpms/x/-/merge_requests/1".into()),
            mr_state: mr_state.map(str::to_string),
            mr_title: None,
            release_nvr: release.map(str::to_string),
            stream_nvr: stream.map(str::to_string),
            landed_by: None,
            jira_resolution: None,
            jira_declined: false,
            jira_unanswered: false,
            landed_doubt: None,
            fix_on: None,
            fix_summary: None,
            recorded_fix: None,
        }
    }

    #[test]
    fn the_reason_is_read_off_the_facts_and_the_label_says_how_it_got_fixed() {
        // Evidence from stock's history, MR not merged: landed, labeled
        // superseded — upstream got there another way.
        let mut f = facts(
            Some("opened"),
            Some("x-1-13~proposed.el10"),
            Some("x-1-13.el10"),
        );
        f.landed_by = Some("stock commit 99e0f170 (Fix CVE) names CVE-2026-1".into());
        assert_eq!(suggest_reason(&f), Some(Reason::Landed));
        assert!(matches!(reason_check(Reason::Landed, &f), Check::Pass(_)));
        assert_eq!(Reason::Landed.label(f.mr_merged()), "superseded");
        // The SIG's own MR merged: landed proper.
        let mut f = facts(
            Some("merged"),
            Some("x-1-13~proposed.el10"),
            Some("x-1-14.el10"),
        );
        f.landed_by = Some("MR merged".into());
        assert_eq!(Reason::Landed.label(f.mr_merged()), "landed");
        // Stock past the SIG's build and no evidence: the rebase case —
        // no suggestion, and landed fails its check.
        let f = facts(
            Some("closed"),
            Some("x-1-13~proposed.el10"),
            Some("x-1-14.el10"),
        );
        assert!(f.stock_past_without_evidence());
        assert_eq!(suggest_reason(&f), None);
        assert!(matches!(reason_check(Reason::Landed, &f), Check::Fail(_)));
        // Nothing moved, RHEL issue closed as Won't Do: abandoned.
        let mut f = facts(
            Some("opened"),
            Some("x-1-13~proposed.el10"),
            Some("x-1-12.el10"),
        );
        f.jira_resolution = Some("Won't Do".into());
        assert_eq!(suggest_reason(&f), Some(Reason::Abandoned));
        assert!(matches!(
            reason_check(Reason::Abandoned, &f),
            Check::Pass(_)
        ));
        assert_eq!(Reason::Abandoned.label(false), "abandoned");
        // Nothing at all: no suggestion.
        assert_eq!(suggest_reason(&facts(Some("opened"), None, None)), None);
    }

    #[test]
    fn the_reason_prompt_takes_a_word_a_letter_or_the_default() {
        assert_eq!(
            ask_reason(Some(Reason::Landed), |_| Some("\n".into())).unwrap(),
            Reason::Landed
        );
        assert_eq!(
            ask_reason(None, |_| Some("a\n".into())).unwrap(),
            Reason::Abandoned
        );
        assert_eq!(
            ask_reason(None, |_| Some("Fixed\n".into())).unwrap(),
            Reason::Landed
        );
        assert!(ask_reason(None, |_| Some("\n".into())).is_err());
        assert!(ask_reason(Some(Reason::Landed), |_| Some("maybe\n".into())).is_err());
        assert!(ask_reason(None, |_| None).is_err());
    }

    #[test]
    fn the_mr_is_told_in_the_reasons_words() {
        let mut f = facts(
            Some("opened"),
            Some("x-1-13~proposed.el10"),
            Some("x-1-14.el10"),
        );
        let issue = "https://gitlab.example/CentOS/proposed_updates/rpms/x/-/issues/1";
        let abandoned = mr_note_body(Reason::Abandoned, &f, issue);
        assert!(abandoned.contains("withdrawing this change") && abandoned.contains(issue));
        assert!(abandoned.contains("<!-- cpu-sig-tracker: retired abandoned -->"));
        f.landed_by = Some("verified by salimma: the fix is in stock".into());
        let landed = mr_note_body(Reason::Landed, &f, issue);
        assert!(landed.contains("fixed in CentOS Stream now (verified by salimma"));
        assert!(landed.contains("<!-- cpu-sig-tracker: retired superseded -->"));
        assert_eq!(Reason::Abandoned.work_item_status(), "Won't do");
        assert_eq!(Reason::Landed.work_item_status(), "Done");
    }

    fn args(claim: bool, yes: bool) -> RetireArgs {
        RetireArgs {
            issue: "https://gitlab.example/g/p/-/issues/1".to_string(),
            release: None,
            reason: None,
            stock_fix: None,
            yes,
            force: false,
            claim,
            notes: Default::default(),
            verbose: false,
        }
    }

    #[test]
    fn a_non_interactive_run_does_not_claim_or_even_ask_who_you_are() {
        // -y without --claim declines, per the shared matrix. Asserted
        // here because it returns before any network call or token load:
        // if this regressed, an unattended run would quietly reassign
        // every issue it retired.
        let decided = resolve_issue_claim(&args(false, true)).unwrap();
        assert_eq!(decided, None);
    }

    #[test]
    fn parse_release_from_standard_body() {
        let body = "- **Release**: c10s\n- **Other**: x\n";
        assert_eq!(parse_release_from_body(body).as_deref(), Some("c10s"));
    }

    #[test]
    fn parse_release_returns_none_when_missing() {
        assert_eq!(parse_release_from_body("no release line"), None);
    }

    #[test]
    fn a_hand_filed_issue_names_its_release_with_a_label() {
        let labels: Vec<String> = ["bugfix", "c10s"].map(str::to_string).into();
        assert_eq!(release_from_labels(&labels).as_deref(), Some("c10s"));
        let none: Vec<String> = ["bugfix", "cs", "c1x0s"].map(str::to_string).into();
        assert_eq!(release_from_labels(&none), None);
    }

    #[test]
    fn the_rhel_issue_hears_how_the_change_reached_stock() {
        let merged = RetireFacts {
            mr_url: Some("https://gitlab.com/x/-/merge_requests/970".into()),
            mr_state: Some("merged".into()),
            mr_title: Some("Add [mesa]-vulkan-drivers | all".into()),
            fix_on: chrono::NaiveDate::from_ymd_opt(2025, 9, 26),
            landed_by: Some("MR merged".into()),
            ..Default::default()
        };
        assert_eq!(
            jira_evidence(&merged),
            "the merge request [Add mesa -vulkan-drivers all|https://gitlab.com/x/-/\
             merge_requests/970] was merged on 2025-09-26"
        );
        let untitled = RetireFacts {
            mr_title: None,
            fix_on: None,
            ..merged
        };
        assert_eq!(
            jira_evidence(&untitled),
            "[the merge request|https://gitlab.com/x/-/merge_requests/970] was merged"
        );
        let commit = RetireFacts {
            landed_by: Some("stock commit 1ed60cec (CVE fix) names CVE-2026-1".into()),
            stream_nvr: Some("ghostscript-10.0-2.el10".into()),
            ..Default::default()
        };
        assert_eq!(
            jira_evidence(&commit),
            "stock commit 1ed60cec (CVE fix) names CVE-2026-1; stock's build is \
             ghostscript-10.0-2.el10"
        );
        let verified = RetireFacts {
            landed_by: Some("verified by me: stock x-1.el10 carries the fix".into()),
            stream_nvr: Some("x-1.el10".into()),
            ..Default::default()
        };
        assert_eq!(
            jira_evidence(&verified),
            "verified by me: stock x-1.el10 carries the fix"
        );
        assert_eq!(
            jira_evidence(&RetireFacts::default()),
            "it is fixed in stock"
        );
    }

    #[test]
    fn the_evidence_is_shown_before_the_reason_is_asked() {
        let merged = RetireFacts {
            mr_url: Some("https://gitlab.com/x/-/merge_requests/970".into()),
            mr_state: Some("merged".into()),
            mr_title: Some("Add mesa-vulkan-drivers to all architectures".into()),
            fix_on: chrono::NaiveDate::from_ymd_opt(2025, 9, 26),
            stream_nvr: Some("mesa-26.1.1-2.el10".into()),
            landed_by: Some("MR merged".into()),
            ..Default::default()
        };
        assert_eq!(
            facts_summary(&merged),
            "\nFound:\n\
             \x20 MR:       \"Add mesa-vulkan-drivers to all architectures\", merged on 2025-09-26\n\
             \x20           https://gitlab.com/x/-/merge_requests/970\n\
             \x20 SIG:      no build tagged\n\
             \x20 stock:    mesa-26.1.1-2.el10\n\
             \x20 in stock: yes: MR merged\n\n"
        );
        let doubted = RetireFacts {
            mr_url: Some("u".into()),
            mr_state: Some("opened".into()),
            landed_doubt: Some("stock does not carry a.patch".into()),
            ..Default::default()
        };
        let text = facts_summary(&doubted);
        assert!(text.contains("  MR:       opened\n"), "{text}");
        assert!(text.contains("  stock:    unknown\n"), "{text}");
        assert!(
            text.contains("not counted: stock does not carry a.patch"),
            "{text}"
        );
        let none = facts_summary(&RetireFacts::default());
        assert!(!none.contains("MR:"), "{none}");
        assert!(
            none.contains("in stock: nothing on record says so"),
            "{none}"
        );
    }

    #[test]
    fn notes_that_would_go_nowhere_are_refused_before_anything_is_read() {
        let with = |yes: bool, reason: Option<Reason>| RetireArgs {
            reason,
            notes: {
                let mut n = sandogasa_cli::NotesArgs::default();
                n.notes = Some("n".into());
                n
            },
            ..args(false, yes)
        };
        let err = run_inner(&with(true, None)).unwrap_err().to_string();
        assert!(err.contains("--yes never posts"), "{err}");
        let err = run_inner(&with(false, Some(Reason::Abandoned)))
            .unwrap_err()
            .to_string();
        assert!(err.contains("only --reason landed"), "{err}");
    }

    #[test]
    fn an_mr_title_cannot_break_out_of_its_jira_link() {
        assert_eq!(
            wiki_text("Add {mesa}  for *all* arches_x ^1 +u+ ~p"),
            "Add mesa for \\*all\\* arches\\_x \\^1 \\+u\\+ \\~p"
        );
    }

    fn post_plan(key: &str) -> rhel_jira::Plan {
        let issue: sandogasa_jira::Issue = serde_json::from_value(json!({
            "key": key,
            "fields": {
                "summary": "s",
                "status": {"name": "New"},
            }
        }))
        .unwrap();
        rhel_jira::plan(
            key,
            "n",
            format!("BODY {key}\nline two"),
            Ok(Some((issue, vec![]))),
            true,
        )
    }

    #[test]
    fn each_rhel_comment_is_asked_about_first_and_posted_after() {
        let skipped = rhel_jira::plan_retired("RHEL-5", "u", "B".into(), Ok(None), false);
        let plans = || {
            vec![
                post_plan("RHEL-1"),
                post_plan("RHEL-2"),
                post_plan("RHEL-3"),
                post_plan("RHEL-4"),
                skipped.clone(),
            ]
        };
        let mut asked = Vec::new();
        let mut ask = |q: &str, default: bool| {
            asked.push((q.to_string(), default));
            match q {
                "Comment on RHEL-2?" => Some(false),
                // The prompt could not be read, as on a closed terminal.
                "Comment on RHEL-4?" => None,
                _ => Some(true),
            }
        };
        let steps = ask_jira(plans(), Some(&mut ask), "");
        assert_eq!(asked.len(), 4, "the skip is not asked about");
        assert!(
            asked.iter().all(|(_, d)| *d),
            "an open issue defaults to yes"
        );
        let mut posted = Vec::new();
        let outcomes = post_asked(steps, |p| {
            posted.push(p.key().to_string());
            if p.key() == "RHEL-3" {
                Err("HTTP 500".to_string())
            } else {
                Ok(())
            }
        });
        assert_eq!(posted, ["RHEL-1", "RHEL-3"]);
        assert_eq!(
            outcomes,
            [
                JiraOutcome::Posted {
                    key: "RHEL-1".into(),
                    body: "BODY RHEL-1\nline two".into()
                },
                JiraOutcome::Declined {
                    key: "RHEL-2".into()
                },
                JiraOutcome::Failed {
                    key: "RHEL-3".into(),
                    error: "HTTP 500".into()
                },
                JiraOutcome::NotAsked {
                    key: "RHEL-4".into(),
                    why: "the prompt could not be read".into()
                },
                JiraOutcome::Skipped {
                    key: "RHEL-5".into(),
                    reason: "no Jira token".into()
                },
            ]
        );
        assert_eq!(
            jira_audit(&outcomes),
            "Comments on the RHEL Jira issues:\n\n\
             - RHEL-1: commented (https://redhat.atlassian.net/browse/RHEL-1):\n\n\
             \x20 > BODY RHEL-1\n\
             \x20 > line two\n\n\
             - RHEL-2: no comment, declined at the prompt\n\
             - RHEL-3: the comment failed: HTTP 500\n\
             - RHEL-4: no comment, the prompt could not be read\n\
             - RHEL-5: no comment, no Jira token"
        );
        // Nobody to ask: nothing is posted, as a Jira comment cannot be
        // edited afterwards.
        let unasked = post_asked(
            ask_jira(plans(), None, "--yes posts nothing to Jira"),
            |_| panic!("posted unasked"),
        );
        assert_eq!(
            unasked[0],
            JiraOutcome::NotAsked {
                key: "RHEL-1".into(),
                why: "--yes posts nothing to Jira".into()
            }
        );
        assert!(
            jira_audit(&unasked[..1])
                .starts_with("Comments on the RHEL Jira issue:\n\n- RHEL-1: no comment, --yes")
        );
        assert_eq!(jira_audit(&[]), "");
    }

    #[test]
    #[serial_test::serial]
    fn each_rhel_issue_is_read_and_planned_a_comment_or_none() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let tracking = "https://gitlab.com/CentOS/proposed_updates/rpms/mesa/-/work_items/1";
        rt.block_on(async {
            for (key, fields) in [
                ("RHEL-1", json!({"summary": "s", "status": {"name": "New"}})),
                (
                    "RHEL-2",
                    json!({"summary": "s", "status": {"name": "Closed"},
                           "resolution": {"name": "Done"}}),
                ),
            ] {
                Mock::given(method("GET"))
                    .and(wiremock_path(format!("/rest/api/2/issue/{key}")))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"key": key, "fields": fields})),
                    )
                    .mount(&server)
                    .await;
                Mock::given(method("GET"))
                    .and(wiremock_path(format!("/rest/api/2/issue/{key}/comment")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "startAt": 0, "maxResults": 50, "total": 0, "comments": [],
                    })))
                    .mount(&server)
                    .await;
            }
        });
        let dir = tempdir().unwrap();
        let _guard = EnvGuard::new(&[
            ("JIRA_TOKEN", "pat"),
            ("JIRA_EMAIL", ""),
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
        ]);
        let facts = RetireFacts {
            mr_url: Some("https://gitlab.com/x/-/merge_requests/970".into()),
            mr_state: Some("merged".into()),
            ..Default::default()
        };
        let keys = ["RHEL-1".to_string(), "RHEL-2".to_string()];
        let plans = plan_jira(
            &keys,
            &facts,
            "mesa",
            "c10s",
            tracking,
            Some("By the compose."),
            true,
        );
        assert!(
            matches!(&plans[0], rhel_jira::Plan::Post { key, body, closed: None, .. }
                if key == "RHEL-1" && body.contains("By the compose.")
                    && body.contains("[the merge request|https://gitlab.com/x/-/merge_requests/970]")),
            "{plans:?}"
        );
        assert_eq!(plans[1].reason().as_deref(), Some("already Closed (Done)"));
        rt.block_on(
            Mock::given(method("POST"))
                .and(wiremock_path("/rest/api/2/issue/RHEL-1/comment"))
                .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": "1"})))
                .expect(1)
                .mount(&server),
        );
        let mut jira = None;
        assert_eq!(post_jira(&mut jira, &plans[0]), Ok(()));
        // A failure is returned, and the client is kept for the next.
        let missing = rhel_jira::plan(
            "RHEL-9",
            "n",
            "B".into(),
            Ok(Some((
                serde_json::from_value(
                    json!({"key": "RHEL-9", "fields": {"summary": "s", "status": {"name": "New"}}}),
                )
                .unwrap(),
                vec![],
            ))),
            true,
        );
        assert!(post_jira(&mut jira, &missing).is_err());
        assert!(matches!(jira, Some(Ok(_))));
        rt.block_on(server.verify());
        // Without a token nothing is read.
        let _anonymous = EnvGuard::new(&[("JIRA_TOKEN", "")]);
        let plans = plan_jira(&keys, &facts, "mesa", "c10s", tracking, None, false);
        assert!(
            plans
                .iter()
                .all(|p| p.reason().as_deref() == Some("no Jira token"))
        );
        assert!(plan_jira(&[], &facts, "mesa", "c10s", tracking, None, false).is_empty());
    }

    #[test]
    fn audit_note_includes_jira_and_build() {
        let note = compose_audit_note(
            &["RHEL-12345".to_string()],
            &Check::Pass("RHEL-12345 — Closed (Done)".to_string()),
            &Check::Pass("no xz build tagged in proposed_updates10s-…".to_string()),
            false,
            Some(("landed", &Check::Pass("MR merged".to_string()))),
        );
        assert!(note.contains("cpu-sig-tracker retire"));
        assert!(note.contains("Reason: landed — MR merged"));
        assert!(note.contains("JIRA RHEL-12345"));
        assert!(note.contains("no xz build"));
        assert!(!note.contains("--force"));
    }

    #[test]
    fn audit_note_marks_force() {
        let note = compose_audit_note(
            &[],
            &Check::Skipped("no JIRA key found".to_string()),
            &Check::Fail("still tagged".to_string()),
            true,
            None,
        );
        assert!(note.contains("--force"));
        assert!(note.contains("still tagged"));
    }

    // ---- end-to-end wiremock + fake-binary test ----

    use crate::test_support::{EnvGuard, install_fake_bin};
    use serde_json::json;
    use tempfile::tempdir;
    use wiremock::matchers::{
        body_partial_json, body_string_contains, method, path as wiremock_path,
    };
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const RETIRE_ISSUE_BODY: &str = "\
- **MR**: [Fix](https://gitlab.example/foo/bar/-/merge_requests/10) — merged\n\
- **JIRA**: [RHEL-1](https://jira.example/browse/RHEL-1) — Closed (Done)\n\
- **Release**: c10s\n";

    fn koji_empty_list_tagged() -> String {
        "Build  Tag  Built by\n-------  -----  --------\n".to_string()
    }

    #[test]
    #[serial_test::serial]
    fn retire_closes_issue_with_preconditions_passing() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            // Fetch the tracking issue.
            Mock::given(method("GET"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1",
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "iid": 1,
                    "title": "xz retire test",
                    "description": RETIRE_ISSUE_BODY,
                    "state": "opened",
                    "web_url": "https://gitlab.example/CentOS/proposed_updates/rpms/xz/-/issues/1",
                    "assignees": [],
                })))
                .mount(&server)
                .await;

            // JIRA lookup — resolved as Done, with a fix version, so the
            // change counts as landed.
            Mock::given(method("GET"))
                .and(wiremock_path("/rest/api/2/issue/RHEL-1"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "key": "RHEL-1",
                    "fields": {
                        "summary": "s",
                        "status": { "name": "Closed" },
                        "resolution": { "name": "Done" },
                        "fixVersions": [{ "name": "rhel-10.1" }],
                        "resolutiondate": "2026-04-20T12:00:00.000+0000"
                    }
                })))
                .mount(&server)
                .await;

            // Audit note POST, then the note on what the RHEL issues
            // were told, once the issue is closed.
            Mock::given(method("POST"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1/notes",
                ))
                .and(body_string_contains("Closing via"))
                .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 1})))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1/notes",
                ))
                .and(body_string_contains(
                    "Comments on the RHEL Jira issue:\\n\\n- RHEL-1: no comment, no Jira token",
                ))
                .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 2})))
                .expect(1)
                .mount(&server)
                .await;

            // GraphQL endpoint handles both workItemUpdate
            // mutations (status + dates) and the get_work_item_id /
            // resolve_status_id queries that set_work_item_status
            // performs. One catch-all responder covers them all.
            Mock::given(method("POST"))
                .and(wiremock_path("/api/graphql"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {
                        "project": {
                            "workItems": {
                                "nodes": [{
                                    "id": "gid://gitlab/WorkItem/99",
                                    "widgets": [
                                        { "type": "STATUS", "status": { "name": "Done" } }
                                    ],
                                    "namespace": {
                                        "workItemTypes": {
                                            "nodes": [{
                                                "name": "Issue",
                                                "widgetDefinitions": [{
                                                    "type": "STATUS",
                                                    "allowedStatuses": [{
                                                        "id": "gid://gitlab/status/1",
                                                        "name": "Done"
                                                    }]
                                                }]
                                            }]
                                        }
                                    }
                                }]
                            }
                        },
                        "workItemUpdate": { "errors": [] }
                    }
                })))
                .mount(&server)
                .await;

            // Final PUT that closes the issue.
            Mock::given(method("PUT"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1",
                ))
                .and(body_partial_json(json!({ "state_event": "close" })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "iid": 1, "title": "t", "state": "closed",
                    "web_url": "https://gitlab.example/…", "assignees": []
                })))
                .expect(1)
                .mount(&server)
                .await;
        });

        let dir = tempdir().unwrap();
        // Stream's own xz, as fedrq answers it, so the run never asks the
        // real fedrq, which would fetch CentOS Stream's repositories.
        install_fake_bin(
            dir.path(),
            "fedrq",
            &[("pkgs --src", "xz : 5.6.2 : 5.el10")],
        );
        install_fake_bin(
            dir.path(),
            "koji",
            &[
                // list_tagged_nvrs for the precondition check:
                // no xz build currently tagged → passes.
                (
                    "list-tagged --quiet -- proposed_updates10s-packages-main-release",
                    &koji_empty_list_tagged(),
                ),
            ],
        );
        let existing_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!("{}:{existing_path}", dir.path().display());
        let _guard = EnvGuard::new(&[
            ("GITLAB_TOKEN", "test-token"),
            // The developer's own config must not leak into a test.
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri()),
            ("JIRA_TOKEN", ""),
            ("JIRA_EMAIL", ""),
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
            ("PATH", &new_path),
        ]);

        let args = RetireArgs {
            issue: "https://gitlab.example/CentOS/proposed_updates/rpms/xz/-/issues/1".to_string(),
            release: None,
            reason: None,
            stock_fix: None,
            yes: true,
            force: false,
            claim: false,
            notes: Default::default(),
            verbose: false,
        };
        run_inner(&args).expect("retire succeeds");
    }

    /// The same flow with `--claim`: the close must carry the assignee.
    ///
    /// Worth the duplicated mocks. The claim is one field on the last
    /// request of a long sequence, and the failure mode is silent — an
    /// issue that closes without being taken looks exactly like a
    /// successful retire.
    #[test]
    #[serial_test::serial]
    fn retire_with_claim_assigns_the_issue_to_the_caller() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1",
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "iid": 1,
                    "title": "xz retire test",
                    "description": RETIRE_ISSUE_BODY,
                    "state": "opened",
                    "web_url": "https://gitlab.example/CentOS/proposed_updates/rpms/xz/-/issues/1",
                    "assignees": []
                })))
                .mount(&server)
                .await;
            // Who the token belongs to — GitLab assigns by id.
            Mock::given(method("GET"))
                .and(wiremock_path("/api/v4/user"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": 4242, "username": "michel"
                })))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(wiremock_path("/rest/api/2/issue/RHEL-1"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "key": "RHEL-1",
                    "fields": {
                        "summary": "s",
                        "status": { "name": "Closed" },
                        "resolution": { "name": "Done" },
                        "resolutiondate": "2026-06-01T10:00:00.000+0000"
                    }
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1/notes",
                ))
                .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(wiremock_path("/api/graphql"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "workItemUpdate": { "errors": [] } }
                })))
                .mount(&server)
                .await;
            // The point of the test: closing carries assignee_ids.
            Mock::given(method("PUT"))
                .and(wiremock_path(
                    "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fxz/issues/1",
                ))
                .and(body_partial_json(json!({
                    "state_event": "close",
                    "assignee_ids": [4242]
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "iid": 1, "title": "t", "state": "closed",
                    "web_url": "https://gitlab.example/…", "assignees": []
                })))
                .expect(1)
                .mount(&server)
                .await;
        });

        let dir = tempdir().unwrap();
        // Stream's own xz, as fedrq answers it, so the run never asks the
        // real fedrq, which would fetch CentOS Stream's repositories.
        install_fake_bin(
            dir.path(),
            "fedrq",
            &[("pkgs --src", "xz : 5.6.2 : 5.el10")],
        );
        install_fake_bin(
            dir.path(),
            "koji",
            &[(
                "list-tagged --quiet -- proposed_updates10s-packages-main-release",
                &koji_empty_list_tagged(),
            )],
        );
        let existing_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!("{}:{existing_path}", dir.path().display());
        let _guard = EnvGuard::new(&[
            ("GITLAB_TOKEN", "test-token"),
            // The developer's own config must not leak into a test.
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri()),
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
            ("PATH", &new_path),
        ]);

        // --claim with -y: the flag claims without prompting, which is
        // what makes this testable without a terminal.
        let args = RetireArgs {
            issue: "https://gitlab.example/CentOS/proposed_updates/rpms/xz/-/issues/1".to_string(),
            release: None,
            reason: None,
            stock_fix: None,
            yes: true,
            force: false,
            claim: true,
            notes: Default::default(),
            verbose: false,
        };
        run_inner(&args).expect("retire succeeds");
    }

    #[test]
    fn a_reason_is_parsed_from_a_word_or_its_initial() {
        for (word, want) in [
            ("landed", Some(Reason::Landed)),
            (" Fixed ", Some(Reason::Landed)),
            ("f", Some(Reason::Landed)),
            ("abandoned", Some(Reason::Abandoned)),
            ("A", Some(Reason::Abandoned)),
            ("superseded", None),
            ("", None),
        ] {
            assert_eq!(Reason::parse(word), want, "{word:?}");
        }
        assert_eq!(Reason::Abandoned.label(true), "abandoned");
        assert_eq!(Reason::Landed.label(true), "landed");
        assert_eq!(Reason::Declined.label(true), "declined");
        assert_eq!(Reason::Unanswered.label(false), "unanswered");
        assert_eq!(Reason::parse("D"), Some(Reason::Declined));
        assert_eq!(Reason::parse("unanswered"), Some(Reason::Unanswered));
    }

    #[test]
    fn red_hat_saying_no_and_never_answering_are_told_apart() {
        // PackageKit c10s: RHEL-170526 closed Not a Bug.
        let declined = RetireFacts {
            jira_resolution: Some("Not a Bug".into()),
            jira_declined: true,
            ..Default::default()
        };
        assert_eq!(suggest_reason(&declined), Some(Reason::Declined));
        assert!(matches!(
            reason_check(Reason::Declined, &declined),
            Check::Pass(d) if d.contains("Not a Bug")
        ));
        // blktrace: closed Done for inactivity, no fix version.
        let unanswered = RetireFacts {
            jira_resolution: Some("Done".into()),
            jira_unanswered: true,
            ..Default::default()
        };
        assert_eq!(suggest_reason(&unanswered), Some(Reason::Unanswered));
        assert!(matches!(
            reason_check(Reason::Unanswered, &unanswered),
            Check::Pass(_)
        ));
        // Saying Red Hat declined needs Jira to say so.
        assert!(matches!(
            reason_check(Reason::Declined, &unanswered),
            Check::Fail(_)
        ));
        // Neither, and nothing landed: the SIG's own call, if anything.
        let other = RetireFacts {
            jira_resolution: Some("Done".into()),
            ..Default::default()
        };
        assert_eq!(suggest_reason(&other), Some(Reason::Abandoned));
        for r in [Reason::Declined, Reason::Unanswered, Reason::Abandoned] {
            assert_eq!(r.work_item_status(), "Won't do");
        }
        let note = mr_note_body(Reason::Declined, &declined, "https://example/issue");
        assert!(note.contains("Red Hat declined this change") && note.contains("Not a Bug"));
        assert!(note.contains("<!-- cpu-sig-tracker: retired declined -->"));
        assert!(mr_note_body(Reason::Unanswered, &unanswered, "u").contains("got no response"));
    }

    #[test]
    #[serial_test::serial]
    fn the_mr_is_noted_and_closed_and_the_operator_named() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let mr = "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fglib2/merge_requests/7";
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path(format!("{mr}/notes")))
                .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"id": 1})))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("PUT"))
                .and(path(mr))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "iid": 7, "title": "Fix", "state": "closed",
                    "web_url": "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/merge_requests/7",
                    "source_branch": "c10s-fix", "target_branch": "c10s"
                })))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/user"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"id": 1, "username": "alice"})),
                )
                .mount(&server)
                .await;
        });
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvGuard::new(&[
            ("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri()),
            ("GITLAB_TOKEN", "test-token"),
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
        ]);
        let url = "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/merge_requests/7";
        let issue = "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/issues/5";
        let facts = RetireFacts::default();
        tell_mr(url, Reason::Abandoned, &facts, issue, true, true);
        // Another MR, which GitLab does not know: warned about.
        let gone = "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/merge_requests/8";
        tell_mr(gone, Reason::Abandoned, &facts, issue, true, false);
        tell_mr(
            "not a merge request",
            Reason::Abandoned,
            &facts,
            issue,
            false,
            false,
        );
        assert_eq!(
            verified_by_operator("glib2-2.80-3.el10"),
            "verified by alice: stock glib2-2.80-3.el10 carries the fix (no commit on record \
             names it)"
        );
    }

    #[test]
    fn a_package_still_tagged_is_named_with_the_command_that_untags_it() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("koji.sh");
        std::fs::write(
            &script,
            r#"case "$*" in
*proposed_updates10s-packages-main-release*) echo "glib2-2.80-2~proposed.el10 proposed_updates10s-packages-main-release me" ;;
*proposed_updates9s-packages-main-release*) ;;
*) exit 1 ;;
esac
"#,
        )
        .unwrap();
        sandogasa_koji::set_stand_in(Some(script));
        let tagged = check_package_untagged("c10s", "glib2", true);
        let clear = check_package_untagged("c9s", "glib2", false);
        let failed = check_package_untagged("c8s", "glib2", false);
        let unknown = check_package_untagged("rawhide", "glib2", false);
        sandogasa_koji::set_stand_in(None);
        assert!(
            matches!(&tagged, Check::Fail(m) if m.ends_with("cpu-sig-tracker untag glib2 --release c10s"))
        );
        assert!(matches!(clear, Check::Pass(_)));
        assert!(matches!(failed, Check::Skipped(_)));
        assert!(matches!(unknown, Check::Skipped(_)));
    }
}
