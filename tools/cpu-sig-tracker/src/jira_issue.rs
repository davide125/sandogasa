// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `jira` subcommand: find or file the RHEL Jira issue a Proposed
//! Update's merge request names, one per branch.
//!
//! CentOS Stream's merge request template asks for an approved Jira
//! ticket, named in the description, and Red Hat wants one issue per
//! branch, so the issue comes before the MR: the usual target is a
//! package and branch, and an MR URL serves one already open. This
//! finds the open RHEL issues for the package, per CVE when there are
//! any, sorts out those for the branch's RHEL major, and, for the CVEs
//! with none, says what that can mean (Product Security's trackers are
//! restricted, so Red Hat's security data is asked whether one is
//! likely) and drafts one issue covering them: the affected version Red
//! Hat expects for the branch, a priority from the most severe CVE, and
//! a description. Red Hat's Jira cannot be edited once an issue is
//! filed, only commented on, so the draft is shown exactly as it would
//! be filed, and filing needs `--file` and a confirmation.
//!
//! The search, the CVE lookups and the draft are
//! [`sandogasa_rhel_jira::issue`]'s; what is here is the subcommand:
//! its flags, the merge request it may read its target from, the report
//! and the filing.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use sandogasa_cve::severity::Rating;
use sandogasa_jira::{Issue, NewIssue};
use sandogasa_rhel_jira::issue::{
    Confirm, CveBlock, CveFacts, CveLookup, Lookup, PROJECT, RhelState, SUMMARY_MAX, Search,
    SummaryParts, affected_version, check_against_metadata, compose_description, cve_summary,
    cves_facts, empty_search_notes, filing_failure, found_keys, render_draft, render_search,
    rhel_state, search, settle_priority, strongest, summary_for, with_not_counted, with_upstream,
};
// What `triage`, `file-issue` and `status` use of the drafting.
pub(crate) use sandogasa_rhel_jira::issue::{Nvd, priority_for};

use crate::file_issue::IssueType;

/// The command that sets up Jira credentials, as the notes name it.
const SET_UP: &str = "cpu-sig-tracker config";

#[derive(clap::Args)]
pub struct JiraArgs {
    /// A package name, with --branch; or the URL of a CentOS Stream
    /// merge request already open (package, branch, CVE read from it)
    pub target: String,

    /// CentOS Stream branch: c8s, c9s or c10s (default: the MR's
    /// target branch)
    #[arg(long, value_name = "BRANCH", help_heading = "Selection")]
    pub branch: Option<String>,

    /// CVEs the update fixes, repeated or comma-separated (default:
    /// those the MR fixes)
    #[arg(
        long,
        value_name = "CVE-ID",
        value_delimiter = ',',
        value_parser = cve_id,
        help_heading = "Issue"
    )]
    pub cve: Vec<String>,

    /// Text for the description, before the CVE details and links
    #[arg(long, value_name = "TEXT", help_heading = "Issue")]
    pub description: Option<String>,

    /// Read the description text from a file
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "description",
        help_heading = "Issue"
    )]
    pub description_file: Option<PathBuf>,

    /// Priority (default: from the CVE's severity)
    #[arg(
        long,
        value_name = "LEVEL",
        value_parser = ["Critical", "Major", "Normal", "Minor"],
        help_heading = "Issue"
    )]
    pub priority: Option<String>,

    /// Issue summary (default: the MR's title, else the CVE's)
    #[arg(long, value_name = "TEXT", help_heading = "Issue")]
    pub summary: Option<String>,

    /// Kind of update; an enhancement's summary starts "RFE: "
    #[arg(long = "type", value_name = "TYPE", value_enum, help_heading = "Issue")]
    pub issue_type: Option<IssueType>,

    /// Upstream commit, issue or merge request the fix comes from, for
    /// the description (repeatable)
    #[arg(long, value_name = "URL", help_heading = "Issue")]
    pub upstream: Vec<String>,

    /// File the drafted issue (asked first at a terminal; with --yes,
    /// without asking)
    #[arg(long, help_heading = "Writing")]
    pub file: bool,

    /// Don't ask: keep explicit values, file only with --file
    #[arg(short = 'y', long, help_heading = "Writing")]
    pub yes: bool,

    /// Print what was found, drafted and filed as JSON
    #[arg(long, help_heading = "Output")]
    pub json: bool,

    /// Name each request on stderr
    #[arg(short, long, help_heading = "Output")]
    pub verbose: bool,
}

/// One `--cve` value: a single CVE id, upper-cased. Anything else is
/// refused, naming it: a mistyped id dropped quietly ran the search as
/// if no CVE had been given.
fn cve_id(value: &str) -> Result<String, String> {
    let wanted = value.trim().to_ascii_uppercase();
    match crate::sync_updates::cve_ids(&wanted).as_slice() {
        [id] if *id == wanted => Ok(wanted),
        _ => Err(format!(
            "'{value}' is not a CVE id (CVE-YYYY-NNNN, 4 or more digits)"
        )),
    }
}

pub fn run(args: &JiraArgs) -> ExitCode {
    match run_inner(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Where the update is: the package, the branch, the CVEs, and the MR
/// when one was given.
struct Target {
    package: String,
    branch: String,
    cves: Vec<String>,
    mr_url: Option<String>,
    mr_title: Option<String>,
}

/// The CVEs a merge request fixes: those its title names, and those
/// only its description names that `ask` takes, as file-issue asks
/// (`ask_at_terminal`). Without `interactive`, or when the question
/// could not be answered, such a CVE is an error rather than left out:
/// leaving it out would search, and file, as if the update fixed no CVE,
/// and a filed issue cannot be edited.
fn mr_cves(
    title: &str,
    description: &str,
    interactive: bool,
    ask: impl FnOnce(&str, &[String]) -> Option<Vec<usize>>,
) -> Result<Vec<String>, String> {
    let settled = crate::triage::settle_cves(
        crate::triage::update_cves([title], description, []),
        &[],
        interactive,
        ask,
    );
    if settled.left_out.is_empty() {
        return Ok(settled.cves);
    }
    Err(format!(
        "the merge request's description names {}, and its title does not; \
         say which CVEs the update fixes with --cve, or run at a terminal \
         without --yes or --json to be asked",
        settled.left_out.join(", ")
    ))
}

/// What to work on: from a package name and the flags, or from a merge
/// request. `ask` says whether there is a terminal to ask at.
fn resolve_target(args: &JiraArgs, ask: bool) -> Result<Target, Box<dyn std::error::Error>> {
    let given: Vec<&str> = args.cve.iter().map(String::as_str).collect();
    if !args.target.contains("://") {
        let branch = args
            .branch
            .clone()
            .ok_or("a package name needs --branch (c8s, c9s, c10s)")?;
        return Ok(Target {
            package: args.target.clone(),
            branch,
            cves: crate::triage::cves_in(given.iter().copied()),
            mr_url: None,
            mr_title: None,
        });
    }
    let (_, project, iid) = crate::gitlab::parse_mr_url(&args.target)?;
    let package = crate::file_issue::package_from_project(&project)
        .ok_or_else(|| format!("could not read a package name from '{project}'"))?
        .to_string();
    if args.verbose {
        eprintln!("[cpu-sig-tracker] reading MR {iid} from {project}");
    }
    let mr = crate::gitlab::reader(&crate::utils::gitlab_base(), &project)?.merge_request(iid)?;
    let cves = if given.is_empty() {
        mr_cves(
            &mr.title,
            mr.description.as_deref().unwrap_or(""),
            ask,
            crate::triage::ask_at_terminal(None),
        )?
    } else {
        crate::triage::cves_in(given.iter().copied())
    };
    Ok(Target {
        package,
        branch: args.branch.clone().unwrap_or(mr.target_branch),
        cves,
        mr_url: Some(mr.web_url),
        mr_title: Some(mr.title),
    })
}

fn run_inner(args: &JiraArgs) -> Result<(), Box<dyn std::error::Error>> {
    // Before anything is asked: Jira would refuse it only at filing.
    if let Some(s) = &args.summary
        && s.chars().count() > SUMMARY_MAX
    {
        return Err(format!(
            "--summary is {} characters; Jira takes at most {SUMMARY_MAX}",
            s.chars().count()
        )
        .into());
    }
    let ask = !args.yes && !args.json && std::io::stdin().is_terminal();
    let target = resolve_target(args, ask)?;
    let runtime = sandogasa_cli::runtime::runtime()?;
    let client = runtime.block_on(crate::jira::client())?;

    // An issue may exist already: Product Security files its own for
    // many CVEs, one per CVE and release, and a duplicate is closed as
    // one. So each CVE is searched on its own.
    // A release's own branch: the issue is for the release, and a branch
    // that only starts from one (`c10s-hs`) is somebody's work on it.
    let major = sandogasa_cbs::stream_major(&target.branch)
        .filter(|major| target.branch == format!("c{major}s"))
        .ok_or_else(|| {
            format!(
                "not a CentOS Stream branch: {} (expected c8s, c9s, c10s)",
                target.branch
            )
        })?;
    let logged_in = crate::jira::logged_in();
    let who = if logged_in {
        "logged in"
    } else {
        "anonymously"
    };
    let site = crate::utils::jira_base();
    let mut what = Search::new(&target.package, major);
    what.logged_in = logged_in;
    what.set_up = Some(SET_UP);
    what.site = &site;
    let lookups = runtime.block_on(search(&client, &what, &target.cves, |jql| {
        if args.verbose {
            eprintln!("[cpu-sig-tracker] searching {PROJECT} {who}: {jql}");
        }
    }))?;
    let resolves = found_keys(&lookups);

    // What no issue covers on this release: those CVEs, or the update
    // itself when it names none.
    let uncovered: Vec<&str> = lookups
        .iter()
        .filter(|l| l.here.is_empty())
        .filter_map(|l| l.cve.as_deref())
        .collect();
    // Without a CVE the open issues are only possibly related, so the
    // update always gets its draft.
    let needs_draft = !uncovered.is_empty() || target.cves.is_empty();
    if !needs_draft {
        return report_found(args, &target, &lookups, &what, &resolves);
    }

    let facts: Vec<(&str, CveFacts)> = uncovered
        .iter()
        .copied()
        .zip(runtime.block_on(cves_facts(
            &uncovered,
            &mut nvd_cache(args.verbose),
            &cve_lookup(args.verbose),
        )))
        .collect();
    let states: Vec<Option<RhelState>> = facts
        .iter()
        .map(|(_, f)| {
            f.redhat
                .as_deref()
                .and_then(|j| rhel_state(j, &target.package, major))
        })
        .collect();
    let text = match &args.description_file {
        Some(p) => Some(
            std::fs::read_to_string(p)
                .map_err(|e| format!("cannot read --description-file {}: {e}", p.display()))?,
        ),
        None => args.description.clone(),
    };
    // The CVEs Red Hat assesses as not applicable to this release: still
    // fixed and described, but not what the priority is set by.
    let not_applicable: Vec<&str> = facts
        .iter()
        .zip(&states)
        .filter(|(_, s)| s.as_ref().is_some_and(RhelState::not_applicable))
        .map(|((cve, _), _)| *cve)
        .collect();
    let mut notes = {
        let pairs: Vec<(&str, Option<&RhelState>)> = facts
            .iter()
            .zip(&states)
            .map(|((cve, _), s)| (*cve, s.as_ref()))
            .collect();
        empty_search_notes(&what, &pairs)
    };
    let rejected: Vec<&str> = facts
        .iter()
        .filter(|(_, f)| f.rejected)
        .map(|(cve, _)| *cve)
        .collect();
    if !rejected.is_empty() {
        let why = rejected_why(&rejected);
        if args.file {
            return Err(format!("not filing: {why}").into());
        }
        notes.push(why);
    }
    if target.cves.is_empty() && lookups.iter().any(|l| !l.here.is_empty()) {
        notes.push(
            "without a CVE there is nothing to match an issue on: the open issues \
             above are only possibly related, so check them before filing"
                .to_string(),
        );
    }
    if !not_applicable.is_empty() && text.is_none() {
        notes.push(format!(
            "say in --description why {} applies here: it is what Red Hat's \
             maintainer reads first, and the issue cannot be edited once filed",
            not_applicable.join(", ")
        ));
    }
    // A single CVE can name the issue; several need a person to.
    let (cve_title, title_note) = match facts.as_slice() {
        [(cve, f)] => cve_summary(&target.package, cve, f),
        _ => (None, None),
    };
    // Said only when that title is what the summary is made from.
    if let Some(note) = title_note
        && args.summary.is_none()
        && target.mr_title.is_none()
    {
        notes.push(note);
    }
    let search_report = render_search(&what, &target.branch, &lookups, &notes);
    let redhat_states: Vec<serde_json::Value> = facts
        .iter()
        .zip(&states)
        .map(|((cve, _), s)| {
            // Red Hat's word for the state.
            serde_json::json!({"cve": cve, "state": s.as_ref().map(RhelState::to_string)})
        })
        .collect();

    let rfe = matches!(args.issue_type, Some(IssueType::Enhancement));
    let mut parts = SummaryParts::new(&target.package);
    parts.explicit = args.summary.as_deref();
    parts.rfe = rfe;
    parts.title = target.mr_title.as_deref();
    parts.cves = &uncovered;
    parts.cve_title = cve_title.as_deref();
    let Some(summary) = summary_for(&parts) else {
        let why = match (uncovered.as_slice(), facts.as_slice()) {
            ([cve], _) if rejected.contains(cve) => {
                format!("no draft: {}", rejected_why(&rejected))
            }
            ([cve], [(_, f)]) if !f.answered => format!(
                "no draft: none of Red Hat, NVD, cve.org or GitHub answered about {cve}; \
                 try again later, or pass --summary to draft an issue"
            ),
            _ => no_draft_why(&uncovered, &target.branch),
        };
        if args.file {
            return Err(why.into());
        }
        if args.json {
            let out = serde_json::json!({
                "package": target.package,
                "branch": target.branch,
                "cves": target.cves,
                "logged_in": logged_in,
                "by_cve": lookups_json(&lookups),
                "redhat_states": redhat_states,
                "notes": notes,
                "draft": null,
                "draft_cves": uncovered,
                "filed": null,
                "resolves": resolves,
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        } else {
            print!("{search_report}");
            println!("{}{}.", why[..1].to_uppercase(), &why[1..]);
            print_resolves(&resolves, None);
        }
        return Ok(());
    };

    let rated: Vec<(&str, &[Rating])> = facts
        .iter()
        .filter(|(cve, _)| !not_applicable.contains(cve))
        .map(|(cve, f)| (*cve, f.ratings.as_slice()))
        .collect();
    let confirm = |question: &str| sandogasa_cli::confirm(question, false);
    let (priority, priority_note) = settle_priority(
        args.priority.as_deref(),
        strongest(&rated),
        ask.then_some(&confirm as Confirm),
    )?;
    let priority_note = with_not_counted(priority_note, &not_applicable, major);

    // The CVEs that apply first, as the ones the case rests on.
    let mut blocks: Vec<CveBlock> = facts
        .iter()
        .map(|(cve, f)| {
            let mut block = CveBlock::new(cve, &f.ratings);
            block.description = f.description.as_deref();
            block.not_applicable_in = not_applicable.contains(cve).then_some(major);
            block
        })
        .collect();
    blocks.sort_by_key(|b| b.not_applicable_in.is_some());

    let mut issue = NewIssue::new(PROJECT, "Bug", &summary);
    issue.components = vec![target.package.clone()];
    issue.versions = vec![affected_version(major)];
    issue.priority = priority;
    let text = with_upstream(text.as_deref(), &args.upstream);
    issue.description = compose_description(text.as_deref(), &blocks, target.mr_url.as_deref());

    if args.verbose {
        eprintln!("[cpu-sig-tracker] reading {PROJECT}'s create metadata for Bug");
    }
    let checks = runtime.block_on(check_against_metadata(&client, &issue, SET_UP));
    let draft_heading = if uncovered.is_empty() {
        "Draft:\n".to_string()
    } else {
        format!("Draft, for {}:\n", uncovered.join(", "))
    };

    if !args.json {
        print!("{search_report}");
    }
    let filed = if args.file {
        if !args.json {
            println!("{draft_heading}");
            print!("{}", render_draft(&issue, priority_note.as_deref()));
            for c in &checks {
                println!("  ! {c}");
            }
        }
        let go = if args.yes {
            true
        } else if ask {
            sandogasa_cli::confirm(
                "\nFile this issue? It cannot be edited afterwards, only commented on",
                false,
            )?
        } else {
            return Err("filing needs a terminal to confirm at, or --yes with --file".into());
        };
        if go {
            // Sent once: a filing that failed may have filed the issue.
            let created = runtime
                .block_on(client.try_create_issue(&issue))
                .map_err(|e| filing_failure(&e).trim_end().to_string())?;
            Some(created.key)
        } else {
            None
        }
    } else {
        None
    };

    if args.json {
        let mut all = resolves.clone();
        all.extend(filed.clone());
        let out = serde_json::json!({
            "package": target.package,
            "branch": target.branch,
            "cves": target.cves,
            "logged_in": logged_in,
            "by_cve": lookups_json(&lookups),
            "redhat_states": redhat_states,
            "notes": notes,
            "draft": issue.to_json()["fields"],
            "draft_cves": uncovered,
            "priority_from": priority_note,
            "checks": checks,
            "filed": filed,
            "resolves": all,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    match &filed {
        Some(key) => println!("\nFiled {}", issue_url(key)),
        None if args.file => println!("\nNot filed."),
        None => {
            println!("{draft_heading}");
            print!("{}", render_draft(&issue, priority_note.as_deref()));
            for c in &checks {
                println!("  ! {c}");
            }
            println!("\nNot filed: pass --file to file it.");
        }
    }
    print_resolves(&resolves, filed.as_deref());
    Ok(())
}

/// What to say about CVEs cve.org lists as rejected: there is nothing
/// to file an issue for.
fn rejected_why(rejected: &[&str]) -> String {
    format!(
        "cve.org lists {} as rejected: its CNA withdrew the id, so there is no \
         vulnerability to file an issue for; check the id, or leave it out of --cve",
        rejected.join(", ")
    )
}

/// Why there is no draft, for the report and for a `--file` that is
/// refused: nothing names the issue. Of the CVEs with no issue yet
/// (`uncovered`), one that came this far has neither a title nor a
/// description in any source, which a mistyped id would look like.
fn no_draft_why(uncovered: &[&str], branch: &str) -> String {
    match uncovered {
        [] => "no draft: pass --summary (or --cve) to draft an issue".to_string(),
        [cve] => format!(
            "no draft: no source titles or describes {cve} (check the id); pass --summary \
             to draft an issue"
        ),
        _ => format!(
            "no draft: {} CVEs have no issue on {branch}; pass --summary to name one \
             issue covering them all",
            uncovered.len()
        ),
    }
}

/// Every severity rating of each of `cves`, Red Hat's first: what a
/// tracking issue's CVE lines give (`triage`).
pub(crate) async fn cves_ratings(cves: &[&str], nvd: &mut Nvd, verbose: bool) -> Vec<Vec<Rating>> {
    cves_facts(cves, nvd, &cve_lookup(verbose))
        .await
        .into_iter()
        .map(|f| f.ratings)
        .collect()
}

/// Where the CVE sources are asked: the `CPU_SIG_TRACKER_*_BASE`
/// variables that point the disclosure check at a test's local server
/// point these lookups there too, so no test reaches the network.
pub(crate) fn cve_endpoints() -> sandogasa_cve::sources::Endpoints {
    let var = |name: &str| std::env::var(name).ok();
    let mut e = sandogasa_cve::sources::Endpoints::default();
    if let Some(b) = var("CPU_SIG_TRACKER_REDHAT_BASE") {
        e = e.with_redhat(b);
    }
    if let Some(b) = var("CPU_SIG_TRACKER_CVEORG_BASE") {
        e = e.with_cveorg(b);
    }
    if let Some(b) = var("CPU_SIG_TRACKER_GITHUB_BASE") {
        e = e.with_github(b);
    }
    if let Some(b) = var("CPU_SIG_TRACKER_NVD_BASE") {
        e = e.with_nvd(b);
    }
    e
}

/// How the CVE sources are asked for this tool: under its name, at the
/// addresses [`cve_endpoints`] gives, and with `GITHUB_TOKEN` when it is
/// set, which lifts the rate limit of GitHub's advisory API.
fn cve_lookup(verbose: bool) -> CveLookup {
    CveLookup::new(
        "cpu-sig-tracker",
        concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION")),
    )
    .with_endpoints(cve_endpoints())
    .with_github_token(std::env::var("GITHUB_TOKEN").ok())
    .verbose(verbose)
}

/// The pace of a test's NVD (`CPU_SIG_TRACKER_NVD_BASE`).
const TEST_NVD_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// NVD's client, with the API key `config` keeps, if any, for NVD's
/// faster pace; at `CPU_SIG_TRACKER_NVD_BASE` for a test.
pub(crate) fn nvd_cache(verbose: bool) -> Nvd {
    match std::env::var("CPU_SIG_TRACKER_NVD_BASE") {
        Ok(base) => sandogasa_cve::NvdCache::with(
            {
                let url = format!("{}/rest/json/cves/2.0", base.trim_end_matches('/'));
                // The saved key goes to a test's NVD too, so a test can
                // see it sent; one the URL refuses is left out.
                sandogasa_nvd::NvdClient::with_base_url(&url)
                    .with_api_key(crate::secrets::nvd_api_key())
                    .unwrap_or_else(|_| sandogasa_nvd::NvdClient::with_base_url(&url))
            },
            // A test's NVD: its answers stay out of the user's cache.
            sandogasa_cli::cache::DiskCache::at(None, false, None),
            sandogasa_cve::cache::NVD_BACKOFF,
            verbose,
        )
        // A test's server has no rate limit to keep: a short pace, so a
        // test can see it kept without waiting NVD's 6 s.
        .with_interval(TEST_NVD_INTERVAL),
        Err(_) => sandogasa_cve::NvdCache::new(
            "cpu-sig-tracker",
            crate::secrets::nvd_api_key(),
            verbose,
            false,
        ),
    }
}

/// Where a found or filed issue is browsed.
fn issue_url(key: &str) -> String {
    sandogasa_jira::browse_url(&crate::utils::jira_base(), key)
}

/// One found issue, for `--json`.
fn issue_json(issue: &Issue) -> serde_json::Value {
    serde_json::json!({
        "key": issue.key,
        "status": issue.status(),
        "summary": issue.summary(),
        "versions": issue.fields.versions.iter().map(|v| &v.name).collect::<Vec<_>>(),
        "url": issue_url(&issue.key),
    })
}

/// What each search found, for `--json`.
fn lookups_json(lookups: &[Lookup]) -> Vec<serde_json::Value> {
    lookups
        .iter()
        .map(|l| {
            serde_json::json!({
                "cve": l.cve,
                "found": l.here.iter().map(issue_json).collect::<Vec<_>>(),
                "other_releases": l.elsewhere.iter().map(issue_json).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// The lines the merge request's description needs: one per issue
/// found, and the one filed.
fn print_resolves(found: &[String], filed: Option<&str>) {
    let keys: Vec<&str> = found.iter().map(String::as_str).chain(filed).collect();
    if keys.is_empty() {
        return;
    }
    println!("For the merge request's description:");
    for k in keys {
        println!("  Resolves: {k}");
    }
}

/// Report what the searches found when every CVE (or the update) has an
/// issue on the branch's release, and the lines its MR needs.
fn report_found(
    args: &JiraArgs,
    target: &Target,
    lookups: &[Lookup],
    what: &Search<'_>,
    resolves: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    if args.json {
        let out = serde_json::json!({
            "package": target.package,
            "branch": target.branch,
            "cves": target.cves,
            "logged_in": what.logged_in,
            "by_cve": lookups_json(lookups),
            "draft": null,
            "filed": null,
            "resolves": resolves,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    print!("{}", render_search(what, &target.branch, lookups, &[]));
    println!("Nothing filed.");
    print_resolves(resolves, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn an_mrs_cves_are_its_titles_and_those_of_its_description_taken() {
        let title = "Rebase for cve-2026-114583";
        let description = "Fixes CVE-2026-114583.\nA regression of the fix for CVE-2025-27363.";
        // Nothing to ask about: the title's.
        assert_eq!(
            mr_cves(title, "Fixes CVE-2026-114583.", false, |_, _| panic!(
                "asked"
            )),
            Ok(vec!["CVE-2026-114583".to_string()])
        );
        // Taken, or declined.
        assert_eq!(
            mr_cves(title, description, true, |_, _| Some(vec![0])),
            Ok(vec![
                "CVE-2025-27363".to_string(),
                "CVE-2026-114583".to_string()
            ])
        );
        assert_eq!(
            mr_cves(title, description, true, |_, _| Some(vec![])),
            Ok(vec!["CVE-2026-114583".to_string()])
        );
        // Without an answer it refuses, naming the CVE and --cve.
        for err in [
            mr_cves(title, description, false, |_, _| panic!("asked")),
            mr_cves(title, description, true, |_, _| None),
        ] {
            let err = err.unwrap_err();
            assert!(err.contains("names CVE-2025-27363"), "{err}");
            assert!(err.contains("--cve"), "{err}");
        }
    }

    #[test]
    fn a_cve_flag_takes_one_well_formed_id_or_refuses_it() {
        assert_eq!(cve_id("cve-2026-119741").as_deref(), Ok("CVE-2026-119741"));
        assert_eq!(cve_id(" CVE-2025-27363 ").as_deref(), Ok("CVE-2025-27363"));
        // #110: too few digits used to be dropped without a word.
        let err = cve_id("CVE-2026-1").unwrap_err();
        assert!(err.contains("'CVE-2026-1' is not a CVE id"), "{err}");
        assert!(cve_id("2026-119741").is_err());
        assert!(cve_id("CVE-2026-119741 CVE-2026-119742").is_err());
        assert!(cve_id("RHEL-12345").is_err());
    }

    #[test]
    fn no_draft_says_what_is_missing() {
        assert_eq!(
            no_draft_why(&[], "c9s"),
            "no draft: pass --summary (or --cve) to draft an issue"
        );
        // A CVE was given: asking for one again would not help.
        assert_eq!(
            no_draft_why(&["CVE-2026-1"], "c9s"),
            "no draft: no source titles or describes CVE-2026-1 (check the id); pass \
             --summary to draft an issue"
        );
        assert_eq!(
            no_draft_why(&["CVE-1", "CVE-2"], "c9s"),
            "no draft: 2 CVEs have no issue on c9s; pass --summary to name one issue \
             covering them all"
        );
    }

    #[test]
    fn a_rejected_cve_is_said_to_be_withdrawn() {
        let why = rejected_why(&["CVE-2024-35918", "CVE-2024-35919"]);
        assert!(
            why.starts_with("cve.org lists CVE-2024-35918, CVE-2024-35919 as rejected"),
            "{why}"
        );
        assert!(why.contains("leave it out of --cve"), "{why}");
    }

    #[test]
    #[serial_test::serial]
    fn a_summary_jira_would_refuse_stops_before_anything_is_asked() {
        // No server: the check comes first.
        let mut a = args("rsync");
        a.branch = Some("c9s".into());
        a.summary = Some("s".repeat(SUMMARY_MAX + 1));
        let err = run_inner(&a).unwrap_err().to_string();
        assert!(err.contains("Jira takes at most 255"), "{err}");
    }

    #[test]
    fn cve_takes_a_list() {
        #[derive(clap::Parser)]
        struct P {
            #[command(flatten)]
            a: JiraArgs,
        }
        // Comma-separated and repeated, each value checked on its own
        // after the split, and upper-cased.
        let p = <P as clap::Parser>::parse_from([
            "jira",
            "rsync",
            "--cve",
            "CVE-2026-1111,cve-2026-2222",
            "--cve",
            "CVE-2026-3333",
        ]);
        assert_eq!(p.a.cve, ["CVE-2026-1111", "CVE-2026-2222", "CVE-2026-3333"]);
        // One malformed id in a list refuses the run, naming it.
        let err = match <P as clap::Parser>::try_parse_from([
            "jira",
            "rsync",
            "--cve",
            "CVE-2026-1111,CVE-2026-1",
        ]) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("a malformed id in the list was accepted"),
        };
        assert!(err.contains("'CVE-2026-1' is not a CVE id"), "{err}");
    }

    // ---- run_inner against a mock Jira (and GitLab) ----

    use crate::test_support::EnvGuard;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// The arguments for `target` with every option at its default.
    fn args(target: &str) -> JiraArgs {
        JiraArgs {
            target: target.to_string(),
            branch: None,
            cve: vec![],
            description: None,
            description_file: None,
            priority: None,
            summary: None,
            issue_type: None,
            upstream: vec![],
            file: false,
            yes: false,
            json: false,
            verbose: false,
        }
    }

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

    /// Answer every search with `issues`.
    async fn mount_search(server: &MockServer, issues: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search/jql"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"issues": issues, "isLast": true})),
            )
            .mount(server)
            .await;
    }

    /// Fail the test if anything is filed.
    async fn mount_no_filing(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(server)
            .await;
    }

    /// Point the tool at `server`, with no developer config or
    /// credentials leaking in: anonymous unless `token` is given.
    fn guard(server: &MockServer, home: &std::path::Path, token: Option<&str>) -> EnvGuard {
        let home = home.to_string_lossy().to_string();
        let mut vars = vec![
            ("CPU_SIG_TRACKER_JIRA_BASE", server.uri()),
            ("CPU_SIG_TRACKER_GITLAB_BASE", server.uri()),
            ("CPU_SIG_TRACKER_REDHAT_BASE", server.uri()),
            ("CPU_SIG_TRACKER_CVEORG_BASE", server.uri()),
            ("CPU_SIG_TRACKER_NVD_BASE", server.uri()),
            ("CPU_SIG_TRACKER_GITHUB_BASE", server.uri()),
            ("XDG_CONFIG_HOME", home.clone()),
            ("XDG_CACHE_HOME", home),
            ("GITLAB_TOKEN", "test-token".to_string()),
        ];
        let mut unset = vec!["JIRA_EMAIL"];
        match token {
            Some(t) => vars.push(("JIRA_TOKEN", t.to_string())),
            None => unset.push("JIRA_TOKEN"),
        }
        let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
        EnvGuard::new(&refs).unset(&unset)
    }

    /// CVE-2024-35918, as cve.org answers for it: withdrawn by its CNA.
    const REJECTED_RECORD: &str = r#"{"cveMetadata": {"cveId": "CVE-2024-35918",
            "state": "REJECTED", "assignerShortName": "Linux"},
        "containers": {"cna": {"providerMetadata": {"shortName": "Linux"},
            "rejectedReasons": [{"lang": "en", "value":
                "This CVE ID has been rejected or withdrawn by its CVE Numbering Authority."}]}}}"#;

    /// NVD's answer for a CVE it has no record of, as the real service
    /// gives it: an empty list, not a 404.
    async fn mount_nvd_unknown(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/rest/json/cves/2.0"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"totalResults": 0, "vulnerabilities": []})),
            )
            .mount(server)
            .await;
    }

    /// #257: the NVD API key `config` keeps is sent with every NVD
    /// lookup.
    #[test]
    #[serial_test::serial]
    fn nvd_lookups_send_the_saved_api_key() {
        use wiremock::matchers::header;
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(
            Mock::given(method("GET"))
                .and(path("/rest/json/cves/2.0"))
                .and(header("apiKey", "nvd-key"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"totalResults": 0, "vulnerabilities": []})),
                )
                .expect(1)
                .mount(&server),
        );
        let home = tempfile::tempdir().unwrap();
        let _env = guard(&server, home.path(), None);
        let keyring = crate::secrets::keyring();
        keyring.store(&crate::secrets::nvd(), "nvd-key").unwrap();
        let mut nvd = nvd_cache(false);
        runtime.block_on(nvd.get("CVE-2026-25701", |r| r));
        runtime.block_on(server.verify());
        keyring.clear(&crate::secrets::nvd()).unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_no_source_answers_about_gets_no_draft() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path("/rest/api/2/search/jql"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"issues": [], "isLast": true})),
                )
                .mount(&server)
                .await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);
        let mut a = args("zstd");
        a.branch = Some("c9s".into());
        a.cve = vec!["CVE-2026-70007".into()];
        run_inner(&a).expect("reports that there is nothing to draft");
        a.file = true;
        a.yes = true;
        let err = run_inner(&a).unwrap_err().to_string();
        assert!(
            err.contains("none of Red Hat, NVD, cve.org or GitHub answered"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_rejected_cve_gets_no_draft_and_is_not_filed() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path("/rest/api/2/search/jql"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"issues": [], "isLast": true})),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/cve/CVE-2024-35918"))
                .respond_with(ResponseTemplate::new(200).set_body_string(REJECTED_RECORD))
                .mount(&server)
                .await;
            mount_nvd_unknown(&server).await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a = args("kernel");
        a.branch = Some("c9s".into());
        a.cve = vec!["CVE-2024-35918".into()];
        run_inner(&a).expect("reports that there is nothing to draft");
        a.json = true;
        run_inner(&a).expect("and says so as JSON");
        // Even with a summary to name it by, a rejected id is not filed.
        a.json = false;
        a.summary = Some("kernel: something".into());
        a.file = true;
        a.yes = true;
        let err = run_inner(&a).unwrap_err().to_string();
        assert!(
            err.contains("not filing") && err.contains("rejected"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_package_without_a_cve_gets_a_draft_checked_against_jira_s_metadata() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_search(
                &server,
                vec![
                    found("RHEL-1", "CentOS Stream 9"),
                    found("RHEL-2", "rhel-10.1"),
                ],
            )
            .await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "issueTypes": [{"id": "2", "name": "Bug"}], "total": 1,
                })))
                .expect(2)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes/2"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "fields": [
                        {"fieldId": "summary", "name": "Summary", "required": true},
                        {"fieldId": "customfield_1", "name": "Team", "required": true},
                        {"fieldId": "versions", "name": "Affects Versions", "required": true,
                         "allowedValues": [{"name": "rhel-9.8"}]},
                    ],
                    "total": 3,
                })))
                .expect(2)
                .mount(&server)
                .await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), Some("test-token"));

        let mut a = args("rsync");
        a.branch = Some("c9s".into());
        a.summary = Some("rsync: fix a crash".into());
        a.priority = Some("Major".into());
        a.description = Some("Backport of the upstream fix.".into());
        a.upstream = vec!["https://github.com/RsyncProject/rsync/commit/abc".into()];
        a.verbose = true;
        run_inner(&a).expect("drafts without filing");
        // And the same draft as JSON.
        a.json = true;
        run_inner(&a).expect("drafts as JSON");
    }

    #[test]
    #[serial_test::serial]
    fn filing_with_yes_posts_the_draft_as_shown() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_search(&server, vec![]).await;
            // Anonymously the create metadata is not readable.
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/rest/api/2/issue"))
                .and(body_partial_json(json!({"fields": {
                    "project": {"key": "RHEL"},
                    "issuetype": {"name": "Bug"},
                    "summary": "rsync: fix a crash",
                    "components": [{"name": "rsync"}],
                    "versions": [{"name": "rhel-8.10"}],
                    "priority": {"name": "Minor"},
                    "description": "From a file.",
                }})))
                .respond_with(
                    ResponseTemplate::new(201)
                        .set_body_json(json!({"id": "1", "key": "RHEL-300001"})),
                )
                .expect(2)
                .mount(&server)
                .await;
        });
        let home = tempfile::tempdir().unwrap();
        let text = home.path().join("description.txt");
        std::fs::write(&text, "From a file.").unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a = args("rsync");
        a.branch = Some("c8s".into());
        a.summary = Some("rsync: fix a crash".into());
        a.priority = Some("Minor".into());
        a.description_file = Some(text);
        a.file = true;
        a.yes = true;
        run_inner(&a).expect("files and prints the issue");
        a.json = true;
        run_inner(&a).expect("files and answers JSON");
    }

    /// An issue in Red Hat's Jira cannot be taken back, so a filing that
    /// got no clear answer must not read as one that filed nothing: a
    /// second run would file a duplicate. The message is the same when
    /// the run answers in JSON, which prints no draft.
    #[test]
    #[serial_test::serial]
    fn a_filing_that_fails_says_whether_the_issue_may_exist() {
        let recent = sandogasa_rhel_jira::issue::recent_link();
        for (status, json) in [(502, false), (502, true), (400, false), (400, true)] {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let server = runtime.block_on(MockServer::start());
            runtime.block_on(async {
                mount_search(&server, vec![]).await;
                Mock::given(method("GET"))
                    .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
                    .respond_with(ResponseTemplate::new(404))
                    .mount(&server)
                    .await;
                // Sent once, whatever comes back.
                Mock::given(method("POST"))
                    .and(path("/rest/api/2/issue"))
                    .respond_with(ResponseTemplate::new(status).set_body_string("no"))
                    .expect(1)
                    .mount(&server)
                    .await;
            });
            let home = tempfile::tempdir().unwrap();
            let _g = guard(&server, home.path(), None);
            let mut a = args("rsync");
            a.branch = Some("c8s".into());
            a.summary = Some("rsync: fix a crash".into());
            a.description = Some("It crashes.".into());
            a.file = true;
            a.yes = true;
            a.json = json;
            let err = run_inner(&a).unwrap_err().to_string();
            assert!(err.contains(&status.to_string()), "{err}");
            assert!(!err.ends_with('\n'), "{err:?}");
            let may_exist =
                err.contains("whether the issue was filed is not known: it may have been");
            let look = err.contains("Look for it before filing it again") && err.ends_with(&recent);
            let not_filed = err.ends_with("\nThe draft was not filed.");
            match status {
                // A gateway can answer so while Jira is still at work.
                502 => assert!(may_exist && look && !not_filed, "{err}"),
                // Jira said no: nothing was filed, and nothing to look for.
                _ => assert!(not_filed && !may_exist && !look, "{err}"),
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_missing_description_file_stops_before_anything_is_filed() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_search(&server, vec![]).await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a = args("rsync");
        a.branch = Some("c9s".into());
        a.summary = Some("s".into());
        a.description_file = Some(home.path().join("missing.txt"));
        a.file = true;
        a.yes = true;
        let err = run_inner(&a).unwrap_err().to_string();
        assert!(err.contains("cannot read --description-file"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_with_an_issue_on_the_branch_is_reported_not_drafted() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path("/rest/api/2/search/jql"))
                .and(query_param(
                    "jql",
                    "project = RHEL AND component = \"rsync\" AND statusCategory != Done \
                     AND text ~ \"CVE-2026-12345\" ORDER BY created DESC",
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "issues": [found("RHEL-5", "rhel-9.8"), found("RHEL-6", "rhel-10.2")],
                    "isLast": true,
                })))
                .expect(2)
                .mount(&server)
                .await;
            // Nothing is drafted, so the metadata is not read either.
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
                .respond_with(ResponseTemplate::new(500))
                .expect(0)
                .mount(&server)
                .await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a = args("rsync");
        a.branch = Some("c9s".into());
        a.cve = vec!["CVE-2026-12345".into()];
        a.file = true;
        a.verbose = true;
        run_inner(&a).expect("reports the issue found");
        a.json = true;
        run_inner(&a).expect("reports it as JSON");
    }

    #[test]
    #[serial_test::serial]
    fn a_merge_request_names_the_package_branch_and_summary() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path(
                    "/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2Frsync/merge_requests/7",
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "iid": 7,
                    "title": "Speed up the delta transfer",
                    "description": "Backports upstream's change.",
                    "state": "opened",
                    "web_url": "https://gitlab.example/redhat/centos-stream/rpms/rsync/-/merge_requests/7",
                    "source_branch": "speed",
                    "target_branch": "c10s",
                })))
                .mount(&server)
                .await;
            mount_search(&server, vec![found("RHEL-9", "CentOS Stream 10")]).await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "issueTypes": [{"id": "1", "name": "Story"}], "total": 1,
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/rest/api/2/issue"))
                .and(body_partial_json(json!({"fields": {
                    "summary": "RFE: Speed up the delta transfer",
                    "components": [{"name": "rsync"}],
                    "versions": [{"name": "CentOS Stream 10"}],
                }})))
                .respond_with(
                    ResponseTemplate::new(201)
                        .set_body_json(json!({"id": "1", "key": "RHEL-300002"})),
                )
                .expect(1)
                .mount(&server)
                .await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a =
            args("https://gitlab.example/redhat/centos-stream/rpms/rsync/-/merge_requests/7");
        a.issue_type = Some(IssueType::Enhancement);
        a.verbose = true;
        // Not filed without --file.
        run_inner(&a).expect("drafts from the MR");
        a.file = true;
        a.yes = true;
        run_inner(&a).expect("files from the MR");
    }

    #[test]
    #[serial_test::serial]
    fn without_a_summary_there_is_no_draft_and_filing_is_refused() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_search(&server, vec![found("RHEL-1", "CentOS Stream 9")]).await;
            mount_no_filing(&server).await;
        });
        let home = tempfile::tempdir().unwrap();
        let _g = guard(&server, home.path(), None);

        let mut a = args("rsync");
        a.branch = Some("c9s".into());
        run_inner(&a).expect("says why there is no draft");
        a.json = true;
        run_inner(&a).expect("says it as JSON");
        a.json = false;
        a.file = true;
        let err = run_inner(&a).unwrap_err().to_string();
        assert!(err.contains("no draft: pass --summary"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn a_package_needs_a_stream_branch() {
        let home = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        let _g = guard(&server, home.path(), None);
        let err = run_inner(&args("rsync")).unwrap_err().to_string();
        assert!(err.contains("needs --branch"), "{err}");
        assert_eq!(run(&args("rsync")), ExitCode::FAILURE);
        // Nor does a branch that only starts from a release: another
        // SIG's, or the one a Proposed Update is carried on.
        for branch in ["f45", "c10s-hs", "c10s-proposed-RHEL-1"] {
            let mut a = args("rsync");
            a.branch = Some(branch.into());
            let err = run_inner(&a).unwrap_err().to_string();
            assert!(
                err.contains(&format!(
                    "not a CentOS Stream branch: {branch} (expected c8s, c9s, c10s)"
                )),
                "{err}"
            );
        }
    }

    /// Serial, as it reads the Jira address twice, and other tests set it.
    #[test]
    #[serial_test::serial]
    fn found_issues_are_shown_and_keyed_once() {
        let looked =
            |cve: Option<&str>, issues: Vec<Issue>| Lookup::new(cve.map(str::to_string), issues, 9);
        let lookups = [
            looked(Some("CVE-1"), vec![issue("RHEL-1", &["rhel-9.8"])]),
            looked(Some("CVE-2"), vec![issue("RHEL-1", &["rhel-9.8"])]),
            looked(None, vec![issue("RHEL-3", &[])]),
        ];
        assert_eq!(found_keys(&lookups), ["RHEL-1"]);
        let j = lookups_json(&lookups);
        assert_eq!(j[0]["found"][0]["key"], "RHEL-1");
        assert_eq!(
            j[0]["found"][0]["url"],
            format!("{}/browse/RHEL-1", crate::utils::jira_base())
        );
        // An issue naming no version is not this release's.
        assert_eq!(j[2]["other_releases"][0]["versions"], json!([]));
        print_resolves(&[], None);
        print_resolves(&["RHEL-1".into()], Some("RHEL-2"));
    }
}
