// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `propose-update`: ask the CentOS Proposed Updates SIG to carry a
//! change proposed to CentOS Stream, by filing a request for its merge
//! request in the SIG's tracker.
//!
//! The merge request is the one given, or the one the checkout in the
//! current directory was pushed as: the open one from a branch of the
//! checkout's name, at its head commit. One at another commit, which
//! only the branch's name ties to the checkout, may be someone else's:
//! `--yes` does not file a request for it. The request has the title and
//! body of the SIG's own tracking issues
//! ([`sandogasa_cbs::tracking_body`]), so what reads one reads the
//! other, and it is filed without labels, which someone outside the SIG
//! cannot set.
//!
//! Everything the request says is read anonymously, so nothing that is
//! not public reaches a public tracker. The GitLab token is looked for,
//! and checked with GitLab, only by a run that files, and before
//! anything is read; a dry run reads no credential at all.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use sandogasa_cbs::remotes::{Remotes, Role, STREAM_GROUP, role_of};
use sandogasa_cbs::tracking::tracked_mr_url;
use sandogasa_cbs::tracking_body::{
    BodyFields, cve_line, extract_jira_keys, format_body, format_title, update_cves,
};
use sandogasa_cbs::{Sig, stream_major, stream_project};
use sandogasa_cli::credential::KeyVerdict;
use sandogasa_gitlab::{Client, CreateError, Issue, MergeRequest, without_draft_prefix};
use sandogasa_rhel_jira::issue::cves_facts;

use crate::ask;
use crate::flow::{cve_lookup, nvd_cache};
use crate::gitlab;
use crate::jira::{self, TOOL};
use crate::stream::{OLDEST_MAJOR, gitlab_base, project_url};

/// The project requests are filed in: the SIG's own tracker, whatever
/// the package, so a request never depends on the package having a
/// repository in the SIG.
pub const TRACKER: &str = "CentOS/proposed_updates/sig";

/// The arguments of `propose-update`.
#[derive(clap::Args, Debug, Default, Clone)]
pub struct ProposeArgs {
    /// Merge request to propose, by its URL [default: the one the
    /// checkout in the current directory was pushed as]
    #[arg(value_name = "MR_URL")]
    pub merge_request: Option<String>,

    /// Show the request without filing it
    #[arg(long)]
    pub dry_run: bool,

    /// Print the outcome as JSON, and ask nothing
    #[arg(long)]
    pub json: bool,

    /// Why the update is needed, as the request's first paragraph
    #[arg(long, value_name = "TEXT")]
    pub note: Option<String>,

    /// Name each request on stderr
    #[arg(short, long)]
    pub verbose: bool,

    /// File the request without asking
    #[arg(short, long)]
    pub yes: bool,
}

/// Where a run happens, which a test replaces: whether somebody can be
/// asked, the directory whose checkout is read, and `git`.
#[derive(Debug, Clone)]
pub struct Env {
    /// Whether standard input is a terminal.
    pub terminal: bool,
    pub cwd: PathBuf,
    /// `git`, as the words the command starts with.
    pub git: Vec<String>,
    /// The longest one `git` command may take.
    pub git_limit: Duration,
}

/// What a run did, for `--json`.
#[derive(Debug, Default, serde::Serialize)]
pub struct Outcome {
    /// The merge request proposed, by its URL.
    pub merge_request: String,
    pub package: String,
    /// The CentOS Stream branch the merge request is into.
    pub release: String,
    /// The RHEL issues the merge request resolves.
    pub issues: Vec<String>,
    /// The CVEs the request says the change fixes.
    pub cves: Vec<String>,
    pub notes: Vec<String>,
    /// The project the request is filed in.
    pub project: String,
    /// The request as filed, or as it would be.
    pub title: Option<String>,
    pub body: Option<String>,
    /// The issue the SIG has for the merge request already, when it has
    /// one: nothing is filed then.
    pub existing: Option<String>,
    /// The request filed.
    pub filed: Option<String>,
}

impl Env {
    /// The process's own: its terminal and directory, and `git`.
    pub fn detect() -> Result<Self, String> {
        Ok(Self {
            terminal: std::io::IsTerminal::is_terminal(&std::io::stdin()),
            cwd: std::env::current_dir()
                .map_err(|e| format!("cannot tell the current directory: {e}"))?,
            git: vec!["git".to_string()],
            git_limit: GIT_LIMIT,
        })
    }
}

/// Propose the merge request `args` names, or the one of the checkout
/// in `env`: show the request, and file it unless it is a dry run.
pub fn run(args: &ProposeArgs, env: &Env) -> Result<Outcome, String> {
    let interactive = env.terminal && !args.json;
    // What a run that files needs comes before anything is read:
    // someone to confirm it, or `--yes`, and a token GitLab takes. A
    // dry run looks for neither.
    let filer = match args.dry_run {
        true => None,
        false => Some(filer(args, interactive)?),
    };
    let mut outcome = Outcome {
        project: TRACKER.to_string(),
        ..Default::default()
    };
    let (package, mr) = match &args.merge_request {
        Some(url) => given(args, url)?,
        None => from_checkout(args, env, interactive, &mut outcome)?,
    };
    let release = release_of(&mr)?.to_string();
    outcome.merge_request = mr.web_url.clone();
    outcome.package = package.clone();
    outcome.release = release.clone();
    say(
        args,
        &format!(
            "Merge request: {} ({}, into {release})\n  {}\n\n",
            mr.title, mr.state, mr.web_url
        ),
    );

    progress(args, "Looking for a request the SIG already has");
    if let Some(known) = already(args, &package, &mr.web_url)? {
        let (what, issue) = match &known {
            Known::Tracked(issue) => ("The SIG tracks this merge request already", issue),
            Known::Requested(issue) => ("This merge request was requested already", issue),
        };
        say(
            args,
            &format!(
                "{what} ({}): {}\nNothing was filed.\n",
                issue.state, issue.web_url
            ),
        );
        outcome.existing = Some(issue.web_url.clone());
        return Ok(outcome);
    }
    if mr.state == "merged" {
        note(
            args,
            &mut outcome,
            "The merge request is merged already. The request says so, for the SIG to judge \
             whether the update is still worth carrying until CentOS Stream ships it."
                .to_string(),
        );
    }
    // The title says so where GitLab does not.
    let plain_title = without_draft_prefix(&mr.title);
    if mr.draft || plain_title != mr.title.trim_start() {
        note(
            args,
            &mut outcome,
            "The merge request is a draft, which its author does not hold ready to merge. \
             The request's MR line keeps its title, which says so, for the SIG to judge \
             whether to carry the change as it is."
                .to_string(),
        );
    }

    let description = mr.description.as_deref().unwrap_or("");
    let keys = extract_jira_keys(&mr.title, mr.description.as_deref());
    outcome.issues = keys.clone();
    if keys.is_empty() {
        note(
            args,
            &mut outcome,
            format!(
                "The merge request names no RHEL issue. CentOS Stream merges nothing without \
                 one: `{TOOL} contribute` finds or files it, and the merge request's \
                 description then names it on a line `Resolves: RHEL-<number>`."
            ),
        );
    } else {
        progress(args, &format!("Reading {}", keys.join(", ")));
    }
    // What could not be read, which may leave the request incomplete:
    // it is said, and `--yes` does not file such a request.
    let mut unread: Vec<String> = Vec::new();
    let seen = match rhel_issues(args, &keys) {
        Ok(seen) => seen,
        Err(e) => {
            let (it, names) = match keys.len() {
                1 => ("it", "that issue names"),
                _ => ("them", "those issues name"),
            };
            note(
                args,
                &mut outcome,
                format!(
                    "Red Hat's Jira could not be asked about {} ({e}): the request names {it} \
                     without a status, and lacks any CVE that only {names}. Check its CVEs \
                     before filing it.",
                    keys.join(", ")
                ),
            );
            unread.push(format!("Red Hat's Jira, about {}", keys.join(", ")));
            None
        }
    };
    let jira_read = unread.is_empty();
    let lines: Vec<(String, Option<String>, Option<String>)> = keys
        .iter()
        .map(|key| {
            let issue = seen.iter().flatten().find(|issue| issue.key == *key);
            (
                key.clone(),
                issue.map(|i| i.status().to_string()),
                issue.and_then(|i| i.resolution().map(str::to_string)),
            )
        })
        .collect();
    let hidden: Vec<&str> = match &seen {
        Some(_) => lines
            .iter()
            .filter(|(_, status, _)| status.is_none())
            .map(|(key, _, _)| key.as_str())
            .collect(),
        None => Vec::new(),
    };
    if !hidden.is_empty() {
        note(
            args,
            &mut outcome,
            format!(
                "{} {} not public, or {} not exist: the request names {} without a status.",
                hidden.join(", "),
                if hidden.len() == 1 { "is" } else { "are" },
                if hidden.len() == 1 { "does" } else { "do" },
                if hidden.len() == 1 { "it" } else { "them" }
            ),
        );
    }
    let seen = seen.unwrap_or_default();

    let found = update_cves(
        std::iter::once(mr.title.as_str()).chain(seen.iter().map(|i| i.summary())),
        description,
        seen.iter().filter_map(|i| i.fields.description.as_deref()),
    );
    if !found.unsure.is_empty() {
        let named: Vec<&str> = found.unsure.iter().map(|(cve, _)| cve.as_str()).collect();
        // No RHEL issue was read: none can be said not to name it.
        let unsaid = match jira_read {
            true => "which neither its title nor a public RHEL issue says it fixes",
            false => "which its title does not say it fixes, and no RHEL issue was read to say so",
        };
        note(
            args,
            &mut outcome,
            format!(
                "The merge request's description names {}, {unsaid}, so the request leaves {} \
                 out. Say what it fixes with --note.",
                named.join(", "),
                if named.len() == 1 { "it" } else { "them" }
            ),
        );
    }
    let (cve_lines, unanswered) = rated(args, &found.certain)?;
    if !unanswered.is_empty() {
        let (line, it) = match unanswered.len() {
            1 => ("its line says", "it"),
            _ => ("their lines say", "them"),
        };
        note(
            args,
            &mut outcome,
            format!(
                "None of Red Hat, NVD, cve.org or GitHub answered about {}, so {line} \
                 \"not rated yet\" in the request, whatever its severity is. Check {it} \
                 before filing it.",
                unanswered.join(", ")
            ),
        );
        unread.push(format!("the CVE sources, about {}", unanswered.join(", ")));
    }
    outcome.cves = found.certain;

    let reason = match &args.note {
        Some(text) => Some(text.clone()),
        None if interactive && !args.yes => {
            let typed = ask::line(
                "Why is the update needed before CentOS Stream ships it? (a line for the SIG; \
                 Enter leaves it out): ",
            )
            .map_err(|e| e.to_string())?;
            (!typed.is_empty()).then_some(typed)
        }
        None => None,
    };
    let title = format_title(&package, plain_title);
    let body = format_body(&BodyFields {
        release: &release,
        mr_url: &mr.web_url,
        mr_title: &mr.title,
        mr_state: Some(&mr.state),
        jira_site: sandogasa_cbs::rhel_jira::SITE,
        jira: &lines,
        cve_lines: &cve_lines,
        note: reason.as_deref(),
        ..Default::default()
    });
    let lead = match args.dry_run {
        true => "Would file in",
        false => "The request, to file in",
    };
    say(
        args,
        &format!(
            "{lead} {TRACKER} ({}):\n{}",
            project_url(TRACKER),
            preview(&title, &body)
        ),
    );
    outcome.title = Some(title.clone());
    outcome.body = Some(body.clone());
    let Some(filer) = filer else {
        return Ok(outcome);
    };
    if !unread.is_empty() {
        let list: String = unread.iter().map(|what| format!("\n  {what}")).collect();
        // Nobody read the notes: a request filed now would stay as it
        // is, as the next run finds it and files nothing.
        if args.yes {
            return Err(format!(
                "the request may be incomplete, so --yes did not file it. Not read:{list}\n\
                 A request that is filed is not replaced by a later run: run this again when \
                 they answer, or without --yes to file the request as shown"
            ));
        }
        say(
            args,
            &format!("The request may be incomplete. Not read:{list}\n"),
        );
    }
    // Enter does not file: one typed before the request was shown
    // would answer the question unread.
    if !args.yes && !ask::yes_no("File this request?", false).map_err(|e| e.to_string())? {
        say(args, "Nothing was filed.\n");
        return Ok(outcome);
    }

    let docs = sandogasa_cbs::origin::sig_docs("Proposed Updates");
    request(args, &format!("filing the request in {TRACKER}"));
    // Sent once: a filing that failed may have filed the request.
    let filed = filer
        .try_create_issue(&title, Some(&body), None)
        .map_err(|e| filing_failure(&e))?;
    say(
        args,
        &format!(
            "Filed: {}\n\n{}\n",
            filed.web_url,
            sandogasa_cli::wrap_prefixed(
                &format!(
                    "A member of the Proposed Updates SIG takes it from here. How to reach \
                     the SIG is at {docs}"
                ),
                "",
                78
            )
        ),
    );
    outcome.filed = Some(filed.web_url);
    Ok(outcome)
}

/// Where the SIG has a merge request already.
enum Known {
    /// The tracking issue in the package's own repository in the SIG.
    Tracked(Issue),
    /// A request in the SIG's tracker.
    Requested(Issue),
}

/// What the checkout a run starts in is of.
#[derive(Debug, PartialEq, Eq)]
struct Checkout {
    package: String,
    branch: String,
    /// The commit checked out; `None` for a branch with none yet.
    head: Option<String>,
}

/// Which of a branch's open merge requests a checkout is.
#[derive(Debug, PartialEq, Eq)]
enum Choice {
    /// No open merge request comes from the branch.
    None,
    /// The one at this position.
    One(usize),
    /// One of those at these positions, which nothing tells apart.
    Several(Vec<usize>),
}

/// Print `text` unless the run prints JSON.
fn say(args: &ProposeArgs, text: &str) {
    if !args.json {
        print!("{text}");
    }
}

/// Say what a slow step is doing: a line on stderr, unless the run
/// prints JSON or names each request anyway.
fn progress(args: &ProposeArgs, what: &str) {
    if !args.json && !args.verbose {
        eprintln!("{what}...");
    }
}

/// Name a request on stderr, under `--verbose`.
fn request(args: &ProposeArgs, what: &str) {
    if args.verbose {
        eprintln!("[{TOOL}] {what}");
    }
}

/// Say `text`, wrapped, and keep it for the outcome.
fn note(args: &ProposeArgs, outcome: &mut Outcome, text: String) {
    say(
        args,
        &format!("{}\n\n", sandogasa_cli::wrap_prefixed(&text, "", 78)),
    );
    outcome.notes.push(text);
}

/// The client a run files with, made and checked before anything is
/// read or asked: an error when nobody could confirm the request and
/// `--yes` does not, when there is no token, and when GitLab does not
/// take the one there is.
///
/// A GitLab that cannot be asked says nothing about the token, so the
/// run goes on: what it reads next fails as well, or the filing says
/// what GitLab makes of the token.
fn filer(args: &ProposeArgs, interactive: bool) -> Result<Client, String> {
    if !args.yes && !interactive {
        return Err(
            "without a terminal, or with --json, nothing is asked, so nothing would be filed: \
             pass --yes to file the request, or --dry-run to see it"
                .to_string(),
        );
    }
    let token = gitlab::token().ok_or_else(|| {
        format!(
            "filing the request needs a GitLab token: run `{}`, or set GITLAB_TOKEN \
             (--dry-run shows the request without one)",
            gitlab::set_up()
        )
    })?;
    let base = gitlab_base();
    let without = "--dry-run shows the request without a token";
    let client = Client::new(&base, TRACKER, &token).map_err(|e| {
        format!(
            "{} cannot be sent to {base} ({e}). {} ({without})",
            gitlab::named(),
            gitlab::replace()
        )
    })?;
    request(args, &format!("checking the GitLab token with {base}"));
    match sandogasa_gitlab::token_verdict(&base, &token) {
        KeyVerdict::Refused(why) => Err(format!(
            "{} is {why} Nothing was read. {} ({without})",
            gitlab::named(),
            gitlab::replace()
        )),
        KeyVerdict::Accepted(_) | KeyVerdict::Unknown(_) => Ok(client),
    }
}

/// What to say of a request whose filing failed with `error`: whether
/// it was not filed, may have been, or was, and what to do then. Only
/// one that was not filed is to be filed by hand at once: the SIG would
/// get another twice.
fn filing_failure(error: &CreateError) -> String {
    let tracker = project_url(TRACKER);
    let by_hand = format!(
        "file the request by hand at {tracker}/-/issues/new (--dry-run shows it again), or \
         ask the SIG: {}",
        sandogasa_cbs::origin::sig_docs("Proposed Updates")
    );
    let state = match error {
        CreateError::Denied(_) => {
            return format!(
                "{error}\nThe request was not filed: GitLab does not let {} file in \
                 {TRACKER}, which takes the `api` scope. {} and run this again, or {by_hand}",
                gitlab::named(),
                gitlab::replace()
            );
        }
        CreateError::Filed(_) => {
            "The request was filed, and GitLab's answer naming it was not read."
        }
        error if error.may_have_filed() => {
            "The request was sent, and whether it was filed is not known: it may have been."
        }
        _ => return format!("{error}\nThe request was not filed: {by_hand}"),
    };
    format!(
        "{error}\n{state}\nLook for it before filing it again:\n    {tracker}/-/issues\n\
         Running this again looks as well, and files nothing when the request is there. \
         Only when it is not there, {by_hand}"
    )
}

/// A client that reads `project` anonymously.
fn anonymous(project: &str) -> Result<Client, String> {
    Client::new(&gitlab_base(), project, "").map_err(|e| e.to_string())
}

/// The package a merge request of `project`, on the GitLab at `at`, is
/// for: `None` unless it is a CentOS Stream package's, on the GitLab at
/// `base`.
fn stream_package(at: &str, project: &str, base: &str) -> Option<String> {
    if !at.eq_ignore_ascii_case(base.trim_end_matches('/')) {
        return None;
    }
    match role_of(project)? {
        (Role::Stream, package) => Some(package),
        _ => None,
    }
}

/// The merge request at `url` and the package it is for; an error for
/// one that is not a CentOS Stream package's, or that is not public.
fn given(args: &ProposeArgs, url: &str) -> Result<(String, MergeRequest), String> {
    let (at, project, iid) = sandogasa_gitlab::parse_mr_url(url)?;
    let package = stream_package(&at, &project, &gitlab_base()).ok_or_else(|| {
        format!(
            "{url} is not a merge request of a CentOS Stream package \
             ({}/<package>): Proposed Updates carries changes proposed to CentOS Stream",
            project_url(STREAM_GROUP)
        )
    })?;
    request(args, &format!("reading merge request {iid} of {project}"));
    let mr = anonymous(&project)?
        .merge_request_if_visible(iid)
        .map_err(|e| format!("cannot read {url}: {e}"))?
        .ok_or_else(|| {
            format!(
                "{url} is not there, or is not public: the request is filed in a public \
                 tracker, so only a public merge request is proposed"
            )
        })?;
    Ok((package, mr))
}

/// The longest a `git` command of [`Env::detect`] may take: each one
/// reads the checkout alone, in no time unless something is stuck.
const GIT_LIMIT: Duration = Duration::from_secs(30);

/// Read all of `pipe` on a thread of its own, and send it to `to` as
/// the text `which`: a pipe nobody reads fills, and its writer waits.
fn drain<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
    which: usize,
    to: &std::sync::mpsc::Sender<(usize, String)>,
) {
    let to = to.clone();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = to.send((which, String::from_utf8_lossy(&bytes).trim().to_string()));
    });
}

/// What `git <words>` prints in the directory of `env`, trimmed. When
/// git fails, as it does outside a checkout and in one it does not
/// trust, the inner error is what it printed instead. The outer error
/// is for a git that cannot be run, or that has not ended within
/// `env.git_limit`, when it is stopped.
fn git(env: &Env, words: &[&str]) -> Result<Result<String, String>, String> {
    use std::process::Stdio;
    let name = &env.git[0];
    let mut child = std::process::Command::new(name)
        .args(&env.git[1..])
        .args(words)
        .current_dir(&env.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            format!("cannot run {name} ({e}): install git, or give the merge request's URL")
        })?;
    let (to, texts) = std::sync::mpsc::channel();
    drain(child.stdout.take(), 0, &to);
    drain(child.stderr.take(), 1, &to);
    let deadline = Instant::now() + env.git_limit;
    let stopped = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
        format!(
            "`git {}` has not ended after {:?} in {}, and was stopped: give the merge \
             request's URL instead",
            words.join(" "),
            env.git_limit,
            env.cwd.display()
        )
    };
    // Both texts end when git does, or when it closes them.
    let mut said = [String::new(), String::new()];
    for _ in 0..said.len() {
        match texts.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((which, text)) => said[which] = text,
            Err(_) => return Err(stopped(&mut child)),
        }
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => return Err(stopped(&mut child)),
            Err(e) => return Err(format!("cannot wait for {name} ({e})")),
        }
    };
    let [printed, complaint] = said;
    Ok(match status.success() {
        true => Ok(printed),
        false if complaint.is_empty() => Err(format!("it ended with {status}, saying nothing")),
        false => Err(complaint),
    })
}

/// What git said when it failed, under the line that says what it was
/// asked: its lines, without the empty ones.
fn git_said(said: &str) -> String {
    said.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| format!("\n  {line}"))
        .collect()
}

/// The checkout in the directory of `env`: the package its remotes are
/// of, the branch checked out, and its commit. Each thing that cannot
/// be told is an error saying what to do, with what git said when it
/// was git that failed.
fn checkout(env: &Env) -> Result<Checkout, String> {
    let dir = env.cwd.display();
    let elsewhere = "Run this in the package's checkout, or give the merge request's URL";
    let branch = git(env, &["branch", "--show-current"])?.map_err(|said| {
        format!(
            "git does not tell the branch checked out in {dir}:{}\n{elsewhere}",
            git_said(&said)
        )
    })?;
    if branch.is_empty() {
        return Err(format!(
            "the checkout in {dir} is on no branch (a detached commit), so there is no branch \
             to find its merge request by: switch to the branch, or give the merge request's URL"
        ));
    }
    let remotes = git(env, &["remote", "-v"])?.map_err(|said| {
        format!(
            "git does not list the remotes of the checkout in {dir}:{}\n{elsewhere}",
            git_said(&said)
        )
    })?;
    let remotes = Remotes::parse(&remotes);
    let package = remotes.package().ok_or_else(|| {
        format!(
            "no remote of the checkout in {dir} says which package it is of (CentOS Stream's \
             {STREAM_GROUP}/<package>, the SIG's repository for it, or a fork made by \
             `centpkg fork`): give the merge request's URL"
        )
    })?;
    Ok(Checkout {
        package: package.to_string(),
        branch,
        // A branch nothing is committed to yet has no commit.
        head: git(env, &["rev-parse", "HEAD"])?
            .ok()
            .filter(|h| !h.is_empty()),
    })
}

/// Which of the open merge requests from a branch, by the head commit
/// of each (`heads`), the checkout at `head` is: the one at that
/// commit; with none there, the only one there is.
fn choose(heads: &[Option<&str>], head: Option<&str>) -> Choice {
    let same: Vec<usize> = (0..heads.len())
        .filter(|&at| head.is_some() && heads[at] == head)
        .collect();
    match (same.as_slice(), heads.len()) {
        ([at], _) => Choice::One(*at),
        ([], 0) => Choice::None,
        ([], 1) => Choice::One(0),
        ([], n) => Choice::Several((0..n).collect()),
        _ => Choice::Several(same),
    }
}

/// A commit as a line names it: its first twelve characters.
fn short(commit: Option<&str>) -> String {
    match commit {
        Some(c) => c.chars().take(12).collect(),
        None => "no commit".to_string(),
    }
}

/// What to say when the checkout's commit (`head`) is not the merge
/// request's (`sha`): the request is for what GitLab has.
fn differs_note(head: Option<&str>, sha: Option<&str>) -> Option<String> {
    if head.is_some() && head == sha {
        return None;
    }
    Some(format!(
        "The checkout is at {} and the merge request at {}: the request is for the merge \
         request as GitLab has it, so push first if the checkout is ahead.",
        short(head),
        short(sha)
    ))
}

/// Why the only open merge request from a branch of the checkout's
/// name, at another commit than the checkout's, may not be its own.
const BY_NAME_ALONE: &str = "Only the name of its branch says that the merge request is this \
     checkout's, and another fork can have a branch of that name";

/// A merge request in a line, for a choice among several: its title,
/// who opened it, and the branch it is into.
fn described(mr: &MergeRequest) -> String {
    let by = match &mr.author {
        Some(author) => format!(", by {}", author.username),
        None => String::new(),
    };
    format!("{}{by}, into {}", mr.title, mr.target_branch)
}

/// The merge request the checkout in `env` was pushed as, and its
/// package: the open one from a branch of the checkout's name. Several
/// are chosen from at a terminal, and listed in an error otherwise.
///
/// The only one there is, at another commit than the checkout's, is
/// taken with a note, and is an error for a run that files with
/// `--yes`: nothing but the name of its branch says it is the
/// checkout's, forks share those names (`c10s`, most of all), and a
/// request asks the SIG to act. Only a person who is asked answers for
/// it, as for the package `contribute` could not confirm.
fn from_checkout(
    args: &ProposeArgs,
    env: &Env,
    interactive: bool,
    outcome: &mut Outcome,
) -> Result<(String, MergeRequest), String> {
    let at = checkout(env)?;
    let project = stream_project(&at.package);
    progress(
        args,
        &format!(
            "Looking for the open merge request of {} from the branch {}",
            at.package, at.branch
        ),
    );
    request(
        args,
        &format!(
            "listing the open merge requests of {project} from a branch named {}",
            at.branch
        ),
    );
    let mut open = anonymous(&project)?
        .open_merge_requests_from(&at.branch)
        .map_err(|e| format!("cannot list the merge requests of {project}: {e}"))?;
    let heads: Vec<Option<&str>> = open.iter().map(|mr| mr.sha.as_deref()).collect();
    let (picked, chosen) = match choose(&heads, at.head.as_deref()) {
        Choice::None => {
            return Err(format!(
                "no open merge request of {} comes from a branch named {}: push the branch \
                 and open one, or give the merge request's URL",
                project_url(&project),
                at.branch
            ));
        }
        Choice::One(picked) => (picked, false),
        Choice::Several(among) if interactive => {
            let names: Vec<String> = among.iter().map(|&i| format!("!{}", open[i].iid)).collect();
            let whats: Vec<String> = among.iter().map(|&i| described(&open[i])).collect();
            let options: Vec<(&str, &str)> = names
                .iter()
                .map(String::as_str)
                .zip(whats.iter().map(String::as_str))
                .collect();
            let question = format!(
                "Several open merge requests of {} come from a branch named {}. Which one is it?",
                at.package, at.branch
            );
            let picked = ask::pick(&question, &options).map_err(|e| e.to_string())?;
            (among[picked], true)
        }
        Choice::Several(among) => {
            let list: String = among
                .iter()
                .map(|&i| format!("\n  {}  ({})", open[i].web_url, described(&open[i])))
                .collect();
            return Err(format!(
                "several open merge requests of {project} come from a branch named {}, and \
                 the checkout's commit is none of theirs alone; give the URL of the one to \
                 propose:{list}",
                at.branch
            ));
        }
    };
    let mr = open.swap_remove(picked);
    let (head, sha) = (at.head.as_deref(), mr.sha.as_deref());
    match differs_note(head, sha) {
        None => {}
        // A person said which one it is.
        Some(differs) if chosen => note(args, outcome, differs),
        Some(_) if args.yes && !args.dry_run => {
            return Err(format!(
                "{} is the only open merge request from a branch named {}, and the checkout \
                 is not at its commit ({} here, {} there). {BY_NAME_ALONE}, so --yes did not \
                 file a request for it. Give the merge request's URL to propose it, push \
                 first if the checkout is ahead, or run without --yes to be asked",
                mr.web_url,
                at.branch,
                short(head),
                short(sha)
            ));
        }
        Some(differs) => note(
            args,
            outcome,
            format!(
                "{differs} {BY_NAME_ALONE}: check that before filing. --yes does not file \
                 a request for it."
            ),
        ),
    }
    Ok((at.package, mr))
}

/// The CentOS Stream release a merge request is for, as the branch it
/// is into names it; an error for a closed merge request, and for one
/// into a branch that is no release's, or a release's that has reached
/// its end of life.
fn release_of(mr: &MergeRequest) -> Result<&str, String> {
    if mr.state == "closed" {
        return Err(format!(
            "{} is closed, so there is no change to propose: reopen it, or open another",
            mr.web_url
        ));
    }
    let target = mr.target_branch.as_str();
    match stream_major(target) {
        Some(major) if target == format!("c{major}s") && major >= OLDEST_MAJOR => Ok(target),
        Some(major) if target == format!("c{major}s") => Err(format!(
            "{} is into {target}, a release that has reached its end of life: Proposed \
             Updates carries changes for the releases CentOS Stream still ships",
            mr.web_url
        )),
        _ => Err(format!(
            "{} is into the branch {target}, which is not a CentOS Stream release's (c9s, \
             c10s): Proposed Updates carries changes proposed to a release",
            mr.web_url
        )),
    }
}

/// The issues of `project` that are for the merge request at `url`,
/// found in one search: those whose `- **MR**:` line names it. An issue
/// that mentions the URL elsewhere is for something else, as one for
/// another package that waits for this merge request is.
fn naming(args: &ProposeArgs, project: &str, url: &str) -> Result<Vec<Issue>, String> {
    request(
        args,
        &format!("searching the issues of {project} for {url}"),
    );
    let same = |named: &str| named.trim_end_matches('/') == url.trim_end_matches('/');
    Ok(anonymous(project)?
        .list_issues_where(&[("search", url), ("in", "description")])
        .map_err(|e| format!("cannot search the issues of {project}: {e}"))?
        .into_iter()
        .filter(|issue| {
            issue
                .description
                .as_deref()
                .and_then(tracked_mr_url)
                .is_some_and(same)
        })
        .collect())
}

/// Where the SIG has the merge request at `url` already: the tracking
/// issue in its repository for `package`, when it has one, or a request
/// in its tracker. An open issue comes before a closed one, wherever it
/// is, and the tracking issue before the request; the tracker is not
/// searched when the tracking issue is open.
fn already(args: &ProposeArgs, package: &str, url: &str) -> Result<Option<Known>, String> {
    let open = |issue: &Issue| issue.state == "opened";
    let repo = format!("{}/{package}", Sig::ProposedUpdates.gitlab_group());
    request(args, &format!("looking for {repo}"));
    let there = anonymous(&repo)?
        .project()
        .map_err(|e| format!("cannot read {repo}: {e}"))?
        .is_some();
    let mut tracked = match there {
        true => naming(args, &repo, url)?,
        false => Vec::new(),
    };
    if let Some(at) = tracked.iter().position(open) {
        return Ok(Some(Known::Tracked(tracked.swap_remove(at))));
    }
    let mut requested = naming(args, TRACKER, url)?;
    if let Some(at) = requested.iter().position(open) {
        return Ok(Some(Known::Requested(requested.swap_remove(at))));
    }
    let closed = tracked.into_iter().next().map(Known::Tracked);
    Ok(closed.or_else(|| requested.into_iter().next().map(Known::Requested)))
}

/// The issues among `keys` that Red Hat's Jira shows an anonymous
/// reader, so only what is public is read, found in one search: an
/// issue that is not public, or not there, is not among them, and does
/// not fail the search. `None` when there is nothing to ask about.
fn rhel_issues(
    args: &ProposeArgs,
    keys: &[String],
) -> Result<Option<Vec<sandogasa_jira::Issue>>, String> {
    if keys.is_empty() {
        return Ok(None);
    }
    let jql = format!("key in ({})", keys.join(", "));
    request(
        args,
        &format!("searching {} anonymously: {jql}", jira::site()),
    );
    let client = jira::client(&(None, None))?;
    sandogasa_cli::block_on(client.search(
        &jql,
        &["summary", "status", "resolution", "description"],
        keys.len(),
    ))?
    .map(Some)
    .map_err(|e| e.to_string())
}

/// The request's line for each of `cves`, with the severity its
/// sources give it, Red Hat's first; and those of `cves` no source
/// answered about, whose lines say "not rated yet" all the same.
fn rated(args: &ProposeArgs, cves: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    if cves.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    progress(
        args,
        &format!(
            "Reading what Red Hat, NVD, cve.org and GitHub say of {}",
            cves.join(", ")
        ),
    );
    let names: Vec<&str> = cves.iter().map(String::as_str).collect();
    let facts = sandogasa_cli::block_on(cves_facts(
        &names,
        &mut nvd_cache(args.verbose),
        &cve_lookup(args.verbose),
    ))?;
    let lines = names
        .iter()
        .zip(&facts)
        .map(|(cve, facts)| {
            cve_line(
                cve,
                facts
                    .ratings
                    .first()
                    .map(|rating| (rating.level.as_str(), rating)),
            )
        })
        .collect();
    let unanswered = cves
        .iter()
        .zip(&facts)
        .filter(|(_, facts)| !facts.answered)
        .map(|(cve, _)| cve.clone())
        .collect();
    Ok((lines, unanswered))
}

/// The request as it would be filed: its title, then its body.
fn preview(title: &str, body: &str) -> String {
    format!("---\nTitle: {title}\n---\n{}\n---\n", body.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_config::test_support::{Answers, EnvGuard};
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const CVE: &str = "CVE-2026-70001";
    /// Longer than a stand-in for `git` takes on a busy machine.
    const LIMIT: Duration = Duration::from_secs(60);
    /// The API path of zlib's CentOS Stream project, of the SIG's
    /// repository for it, and of the SIG's tracker.
    const STREAM: &str = "/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2Fzlib";
    const SIG_REPO: &str = "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fzlib";
    const SIG_TRACKER: &str = "/api/v4/projects/CentOS%2Fproposed_updates%2Fsig";

    /// A local server standing in for GitLab, Jira and the CVE sources,
    /// with the tool pointed at it and at empty config and cache
    /// directories, and `GITLAB_TOKEN` set when `token` is given.
    struct World {
        server: MockServer,
        home: tempfile::TempDir,
        _env: EnvGuard,
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        sandogasa_cli::block_on(future).unwrap()
    }

    fn new_world(token: Option<&str>) -> World {
        let server = block_on(MockServer::start());
        crate::gitlab::tests::forget_token(&server.uri());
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
        let mut unset = vec!["JIRA_EMAIL", "JIRA_TOKEN", "GITHUB_TOKEN"];
        match token {
            Some(t) => vars.push(("GITLAB_TOKEN", t)),
            None => unset.push("GITLAB_TOKEN"),
        }
        let env = EnvGuard::new(&vars).unset(&unset);
        let world = World {
            server,
            home,
            _env: env,
        };
        if let Some(token) = token {
            world.takes_token(token);
        }
        world
    }

    impl World {
        /// The URL of zlib's merge request `iid`, as GitLab gives it.
        fn url(&self, iid: u64) -> String {
            format!(
                "{}/redhat/centos-stream/rpms/zlib/-/merge_requests/{iid}",
                self.server.uri()
            )
        }

        /// zlib's merge request 3 as GitLab answers it: open, into
        /// c10s, from the branch `fix` at the commit `aaaa`, with
        /// `fields` over those.
        fn mr(&self, fields: serde_json::Value) -> serde_json::Value {
            let mut mr = json!({
                "iid": 3,
                "title": "Fix the crash on an empty window",
                "description": "Resolves: RHEL-1\n",
                "state": "opened",
                "web_url": self.url(3),
                "source_branch": "fix",
                "target_branch": "c10s",
                "sha": "aaaa",
                "author": {"username": "alice", "name": "Alice"},
            });
            for (key, value) in fields.as_object().unwrap() {
                mr[key] = value.clone();
            }
            mr
        }

        fn mount(&self, mock: Mock) {
            block_on(mock.mount(&self.server));
        }

        /// GitLab takes `token`, in the check a run that files starts
        /// with.
        fn takes_token(&self, token: &str) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path("/api/v4/user"))
                    .and(header("private-token", token))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"id": 1, "username": "alice"})),
                    ),
            );
        }

        /// Answer for zlib's merge request 3 with `mr`, and for every
        /// search of the SIG's tracker with nothing.
        fn has(&self, mr: serde_json::Value) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("{STREAM}/merge_requests/3")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(mr)),
            );
            self.requested(json!([]));
        }

        /// Answer the listing of zlib's open merge requests from the
        /// branch `fix` with `open`, and every search of the tracker
        /// with nothing.
        fn open_from_fix(&self, open: serde_json::Value) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("{STREAM}/merge_requests")))
                    .and(query_param("state", "opened"))
                    .and(query_param("source_branch", "fix"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(open)),
            );
            self.requested(json!([]));
        }

        /// Answer a search of the SIG's tracker with `issues`.
        fn requested(&self, issues: serde_json::Value) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("{SIG_TRACKER}/issues")))
                    .and(query_param("in", "description"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(issues)),
            );
        }

        /// The SIG has a repository for zlib, whose issues are
        /// `issues`.
        fn sig_repo(&self, issues: serde_json::Value) {
            self.mount(Mock::given(method("GET")).and(path(SIG_REPO)).respond_with(
                ResponseTemplate::new(200).set_body_json(json!({
                    "id": 9,
                    "path_with_namespace": "CentOS/proposed_updates/rpms/zlib",
                    "web_url": "https://gitlab.com/CentOS/proposed_updates/rpms/zlib",
                    "ssh_url_to_repo": "git@gitlab.com:x.git",
                    "http_url_to_repo": "https://gitlab.com/x.git",
                })),
            ));
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("{SIG_REPO}/issues")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(issues)),
            );
        }

        /// Answer Jira's search for `jql` with RHEL-`number` alone: the
        /// one issue of those asked about that an anonymous reader is
        /// shown.
        fn rhel(&self, jql: &str, number: u32, summary: &str, description: &str) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path("/rest/api/2/search/jql"))
                    .and(query_param("jql", jql))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "issues": [{
                            "key": format!("RHEL-{number}"),
                            "fields": {
                                "summary": summary,
                                "description": description,
                                "status": {"name": "In Progress"},
                            }
                        }],
                        "isLast": true,
                    }))),
            );
        }

        /// The CVE sources' answers for [`CVE`]: Red Hat rates it
        /// Important, and the others have nothing.
        fn cve(&self) {
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("/hydra/rest/securitydata/cve/{CVE}.json")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "public_date": "2026-01-01T00:00:00Z",
                        "threat_severity": "Important",
                        "bugzilla": {"description": "zlib: a crash"},
                    }))),
            );
            self.mount(
                Mock::given(method("GET"))
                    .and(path(format!("/api/cve/{CVE}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(
                        json!({"cveMetadata": {"cveId": CVE, "state": "PUBLISHED"}}),
                    )),
            );
            self.mount(
                Mock::given(method("GET"))
                    .and(path("/rest/json/cves/2.0"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_json(json!({"totalResults": 0, "vulnerabilities": []})),
                    ),
            );
            self.mount(
                Mock::given(method("GET"))
                    .and(path("/advisories"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!([]))),
            );
        }

        /// Take a request whose fields include `fields` as issue 7 of
        /// the tracker, once.
        fn files(&self, fields: serde_json::Value) {
            self.mount(
                Mock::given(method("POST"))
                    .and(path(format!("{SIG_TRACKER}/issues")))
                    .and(body_partial_json(fields))
                    .respond_with(ResponseTemplate::new(201).set_body_json(issue(
                        7,
                        "opened",
                        "the request",
                        "https://gitlab.com/CentOS/proposed_updates/sig/-/work_items/7",
                    )))
                    .expect(1),
            );
        }

        /// A run with no terminal, outside any checkout.
        fn env(&self, terminal: bool) -> Env {
            Env {
                terminal,
                cwd: self.home.path().to_path_buf(),
                git: vec!["false".to_string()],
                git_limit: LIMIT,
            }
        }

        /// A run in a checkout a script answers for in place of `git`:
        /// on `branch` (`None` outside a checkout, empty for a detached
        /// commit), at the commit `head`, with the remote URL `remote`.
        fn checkout(&self, branch: Option<&str>, head: &str, remote: &str) -> Env {
            let on = match branch {
                Some(name) => format!("echo '{name}'"),
                None => format!("echo '{NOT_A_CHECKOUT}' >&2; exit 128"),
            };
            self.stand_in(&format!(
                "case \"$1\" in\n\
                 branch) {on} ;;\n\
                 remote) printf 'origin\\t%s (fetch)\\n' '{remote}' ;;\n\
                 rev-parse) echo '{head}' ;;\n\
                 esac\n"
            ))
        }

        /// A run where the shell script `script` answers in place of
        /// `git`, with the words git was given as its arguments.
        fn stand_in(&self, script: &str) -> Env {
            let file = self.home.path().join("git.sh");
            std::fs::write(&file, script).unwrap();
            Env {
                terminal: false,
                cwd: self.home.path().to_path_buf(),
                git: vec!["sh".to_string(), file.display().to_string()],
                git_limit: LIMIT,
            }
        }

        /// The requests the server got, in order.
        fn asked(&self) -> Vec<String> {
            block_on(self.server.received_requests())
                .unwrap()
                .iter()
                .map(|r| format!("{} {}", r.method, r.url.path()))
                .collect()
        }

        /// The body of the one request that wrote something.
        fn posted(&self) -> serde_json::Value {
            let requests = block_on(self.server.received_requests()).unwrap();
            let posts: Vec<_> = requests
                .iter()
                .filter(|r| r.method.as_str() == "POST")
                .collect();
            assert_eq!(posts.len(), 1, "{:?}", self.asked());
            serde_json::from_slice(&posts[0].body).unwrap()
        }
    }

    /// An issue as GitLab lists it.
    fn issue(iid: u64, state: &str, description: &str, web_url: &str) -> serde_json::Value {
        json!({
            "iid": iid,
            "title": "zlib: Fix the crash on an empty window",
            "description": description,
            "state": state,
            "web_url": web_url,
        })
    }

    const STREAM_REMOTE: &str = "https://gitlab.com/redhat/centos-stream/rpms/zlib.git";
    /// Another package's merge request.
    const OTHER_MR: &str = "https://gitlab.com/redhat/centos-stream/rpms/expat/-/merge_requests/9";
    /// What git says outside a checkout.
    const NOT_A_CHECKOUT: &str =
        "fatal: not a git repository (or any of the parent directories): .git";

    fn dry_run(world: &World) -> ProposeArgs {
        ProposeArgs {
            merge_request: Some(world.url(3)),
            dry_run: true,
            ..Default::default()
        }
    }

    fn filing(world: &World) -> ProposeArgs {
        ProposeArgs {
            merge_request: Some(world.url(3)),
            yes: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_flags_parse_and_the_merge_request_is_optional() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            args: ProposeArgs,
        }
        use clap::Parser;
        let parsed = Cli::try_parse_from(["x", "https://gitlab.example/mr", "--note", "why", "-y"])
            .unwrap_or_else(|e| panic!("{e}"))
            .args;
        assert_eq!(
            parsed.merge_request.as_deref(),
            Some("https://gitlab.example/mr")
        );
        assert_eq!(parsed.note.as_deref(), Some("why"));
        assert!(parsed.yes && !parsed.dry_run && !parsed.json && !parsed.verbose);
        let bare = Cli::try_parse_from(["x", "--dry-run", "--json", "-v"])
            .unwrap_or_else(|e| panic!("{e}"))
            .args;
        assert_eq!(bare.merge_request, None);
        assert!(bare.dry_run && bare.json && bare.verbose && !bare.yes);
    }

    #[test]
    fn a_merge_request_is_centos_streams_by_its_host_and_its_group() {
        let base = "https://gitlab.com/";
        assert_eq!(
            stream_package("https://gitlab.com", "redhat/centos-stream/rpms/zlib", base),
            Some("zlib".to_string())
        );
        assert_eq!(
            stream_package("https://GitLab.com", "redhat/centos-stream/rpms/zlib", base),
            Some("zlib".to_string())
        );
        // Another GitLab, the SIG's repository, a fork, source-git.
        for (at, project) in [
            ("https://gitlab.example", "redhat/centos-stream/rpms/zlib"),
            ("https://gitlab.com", "CentOS/proposed_updates/rpms/zlib"),
            ("https://gitlab.com", "alice/centos_rpms_zlib"),
            (
                "https://gitlab.com",
                "redhat/centos-stream/src/kernel/centos-stream-10",
            ),
        ] {
            assert_eq!(stream_package(at, project, base), None, "{at} {project}");
        }
    }

    #[test]
    fn the_merge_request_at_the_checkouts_commit_is_the_one() {
        let (a, b) = (Some("aaaa"), Some("bbbb"));
        assert_eq!(choose(&[], a), Choice::None);
        assert_eq!(choose(&[a, b], b), Choice::One(1));
        // With none at the commit, the only one there is.
        assert_eq!(choose(&[b], a), Choice::One(0));
        assert_eq!(choose(&[b], None), Choice::One(0));
        // Several that nothing tells apart: none at the commit, two at
        // it, or a checkout with no commit.
        assert_eq!(choose(&[a, b], Some("cccc")), Choice::Several(vec![0, 1]));
        assert_eq!(choose(&[a, b, a], a), Choice::Several(vec![0, 2]));
        assert_eq!(choose(&[None, None], None), Choice::Several(vec![0, 1]));

        assert_eq!(differs_note(a, a), None);
        let note = differs_note(Some("0123456789abcdef"), b).unwrap();
        assert!(
            note.contains("at 0123456789ab and the merge request at bbbb"),
            "{note}"
        );
        assert!(
            differs_note(None, b)
                .unwrap()
                .contains("at no commit and the merge request at bbbb")
        );
    }

    /// The whole request, as a dry run shows it and a run would file
    /// it: no token is looked for, and nothing is written.
    #[test]
    #[serial_test::serial]
    fn a_dry_run_shows_the_request_and_needs_no_token() {
        let world = new_world(None);
        world.has(world.mr(json!({})));
        world.rhel(
            "key in (RHEL-1)",
            1,
            &format!("{CVE} zlib: a crash [rhel-10]"),
            "It crashes.",
        );
        world.cve();
        let args = ProposeArgs {
            note: Some("Our fleet crashes daily.".to_string()),
            ..dry_run(&world)
        };
        let outcome = run(&args, &world.env(false)).unwrap();
        let url = world.url(3);
        assert_eq!(outcome.merge_request, url);
        assert_eq!(
            (outcome.package.as_str(), outcome.release.as_str()),
            ("zlib", "c10s")
        );
        assert_eq!(outcome.project, TRACKER);
        assert_eq!(outcome.issues, ["RHEL-1"]);
        assert_eq!(outcome.cves, [CVE]);
        assert_eq!(
            outcome.title.as_deref(),
            Some("zlib: Fix the crash on an empty window")
        );
        assert_eq!(
            outcome.body.as_deref().unwrap(),
            format!(
                "Our fleet crashes daily.\n\n\
                 - **MR**: [Fix the crash on an empty window]({url}) — opened\n\
                 - **JIRA**: [RHEL-1](https://redhat.atlassian.net/browse/RHEL-1) — In Progress\n\
                 - **CVE**: [{CVE}](https://access.redhat.com/security/cve/{CVE}) — high \
                 (Red Hat: Important); [NVD](https://nvd.nist.gov/vuln/detail/{CVE})\n\
                 - **Release**: c10s\n\
                 - **Affected build**: _(unknown)_\n\
                 - **Expected fix**: _(unknown)_\n"
            )
        );
        assert_eq!(outcome.notes, Vec::<String>::new());
        assert_eq!((outcome.existing, outcome.filed), (None, None));
        assert!(
            world.asked().iter().all(|r| r.starts_with("GET")),
            "{:?}",
            world.asked()
        );
        // The SIG has no repository for the package: its tracker alone
        // is searched for the merge request.
        assert!(!world.asked().contains(&format!("GET {SIG_REPO}/issues")));
    }

    #[test]
    #[serial_test::serial]
    fn the_preview_is_the_title_then_the_body() {
        assert_eq!(
            preview("zlib: Fix", "- **MR**: x\n- **Release**: c10s\n"),
            "---\nTitle: zlib: Fix\n---\n- **MR**: x\n- **Release**: c10s\n---\n"
        );
    }

    #[test]
    #[serial_test::serial]
    fn yes_files_the_request_in_the_sigs_tracker_without_labels() {
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({"description": "A fix.\n"})));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let outcome = run(&filing(&world), &world.env(false)).unwrap();
        assert_eq!(
            outcome.filed.as_deref(),
            Some("https://gitlab.com/CentOS/proposed_updates/sig/-/work_items/7")
        );
        let sent = world.posted();
        assert_eq!(sent["description"], outcome.body.clone().unwrap());
        assert!(
            sent.get("labels").is_none() && sent.get("confidential").is_none(),
            "{sent}"
        );
        // No RHEL issue is named: the request says so, without the hint
        // at `cpu-sig-tracker`'s flag its own issues carry, and the note
        // says what CentOS Stream needs.
        assert_eq!(outcome.issues, Vec::<String>::new());
        assert!(
            outcome
                .body
                .unwrap()
                .contains("- **JIRA**: _(not found in MR)_\n")
        );
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        assert!(
            outcome.notes[0].contains("names no RHEL issue")
                && outcome.notes[0].contains("centos-contribute contribute"),
            "{:?}",
            outcome.notes
        );
        block_on(world.server.verify());
    }

    #[test]
    #[serial_test::serial]
    fn a_run_that_could_not_file_stops_before_anything_is_read() {
        // Nobody to confirm, and no --yes.
        let world = new_world(Some("glpat-1"));
        let unconfirmed = ProposeArgs {
            merge_request: Some(world.url(3)),
            ..Default::default()
        };
        let err = run(&unconfirmed, &world.env(false)).unwrap_err();
        assert!(err.contains("--yes") && err.contains("--dry-run"), "{err}");
        // --json asks nothing, at a terminal too.
        let json = ProposeArgs {
            json: true,
            ..unconfirmed
        };
        let err = run(&json, &world.env(true)).unwrap_err();
        assert!(err.contains("nothing would be filed"), "{err}");
        assert_eq!(world.asked(), Vec::<String>::new());
        drop(world);

        // No token.
        let world = new_world(None);
        let err = run(&filing(&world), &world.env(false)).unwrap_err();
        assert!(
            err.contains("needs a GitLab token")
                && err.contains("centos-contribute config --token 127.0.0.1")
                && err.contains("GITLAB_TOKEN"),
            "{err}"
        );
        assert_eq!(world.asked(), Vec::<String>::new());
    }

    #[test]
    #[serial_test::serial]
    fn what_is_not_a_public_centos_stream_merge_request_is_refused() {
        let world = new_world(None);
        let propose = |url: String| {
            let args = ProposeArgs {
                merge_request: Some(url),
                dry_run: true,
                ..Default::default()
            };
            run(&args, &world.env(false)).unwrap_err()
        };
        let uri = world.server.uri();
        let err = propose(format!(
            "{uri}/CentOS/proposed_updates/rpms/zlib/-/merge_requests/3"
        ));
        assert!(
            err.contains("is not a merge request of a CentOS Stream package")
                && err.contains("/redhat/centos-stream/rpms/<package>"),
            "{err}"
        );
        let err = propose(
            "https://gitlab.example/redhat/centos-stream/rpms/zlib/-/merge_requests/3".to_string(),
        );
        assert!(
            err.contains("is not a merge request of a CentOS Stream package"),
            "{err}"
        );
        let err = propose(format!("{uri}/redhat/centos-stream/rpms/zlib"));
        assert!(err.contains("not a merge request URL"), "{err}");
        assert_eq!(world.asked(), Vec::<String>::new());
        // One GitLab does not show an anonymous reader.
        let err = propose(world.url(3));
        assert!(err.contains("is not there, or is not public"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn a_closed_merge_request_and_one_into_no_release_are_refused() {
        let world = new_world(None);
        world.has(world.mr(json!({"state": "closed"})));
        let err = run(&dry_run(&world), &world.env(false)).unwrap_err();
        assert!(err.contains("is closed"), "{err}");
        drop(world);

        for target in ["main", "c10s-proposed-RHEL-1", "rhel-10.2"] {
            let world = new_world(None);
            world.has(world.mr(json!({"target_branch": target})));
            let err = run(&dry_run(&world), &world.env(false)).unwrap_err();
            assert!(
                err.contains(&format!("is into the branch {target}")),
                "{err}"
            );
        }
        // A release CentOS Stream no longer ships.
        let world = new_world(None);
        world.has(world.mr(json!({"target_branch": "c8s"})));
        let err = run(&dry_run(&world), &world.env(false)).unwrap_err();
        assert!(
            err.contains("is into c8s, a release that has reached its end of life"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_merged_merge_request_is_proposed_with_a_note() {
        let world = new_world(None);
        world.has(world.mr(json!({"state": "merged", "target_branch": "c9s"})));
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.release, "c9s");
        assert!(
            outcome.notes.iter().any(|n| n.contains("merged already")),
            "{:?}",
            outcome.notes
        );
        let body = outcome.body.unwrap();
        assert!(
            body.contains("— merged\n") && body.contains("- **Release**: c9s\n"),
            "{body}"
        );
    }

    /// The RHEL issues are read in one search. One Jira does not show an
    /// anonymous reader is named without its status, and a CVE only the
    /// merge request's description names is left out: both are said.
    #[test]
    #[serial_test::serial]
    fn what_cannot_be_read_or_told_is_left_out_and_said() {
        let world = new_world(None);
        world.has(world.mr(json!({
            "description": format!(
                "Resolves: RHEL-1\nResolves: RHEL-2\n\nSame code as {CVE}, not affected.\n"
            ),
        })));
        world.rhel(
            "key in (RHEL-1, RHEL-2)",
            1,
            "zlib: a crash [rhel-10]",
            "It crashes.",
        );
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.issues, ["RHEL-1", "RHEL-2"]);
        assert_eq!(outcome.cves, Vec::<String>::new());
        let body = outcome.body.unwrap();
        assert!(
            body.contains("/browse/RHEL-1) — In Progress\n")
                && body.contains("/browse/RHEL-2)\n")
                && !body.contains(CVE),
            "{body}"
        );
        assert_eq!(outcome.notes.len(), 2, "{:?}", outcome.notes);
        assert!(
            outcome.notes[0].starts_with("RHEL-2 is not public, or does not exist"),
            "{:?}",
            outcome.notes
        );
        assert!(
            outcome.notes[1].starts_with(&format!(
                "The merge request's description names {CVE}, which neither its title nor a \
                 public RHEL issue says it fixes"
            )),
            "{:?}",
            outcome.notes
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_jira_that_cannot_be_asked_is_said_and_yes_does_not_file() {
        // RHEL-1 may say that the change fixes the CVE its merge
        // request only mentions, and Jira does not answer.
        let unasked = |token: Option<&str>| {
            let world = new_world(token);
            world.has(world.mr(json!({
                "description": format!("Resolves: RHEL-1\n\nSee {CVE}.\n"),
            })));
            world.mount(
                Mock::given(method("GET"))
                    .and(path("/rest/api/2/search/jql"))
                    .respond_with(ResponseTemplate::new(500)),
            );
            world
        };
        let world = unasked(None);
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.notes.len(), 2, "{:?}", outcome.notes);
        assert!(
            outcome.notes[0].starts_with("Red Hat's Jira could not be asked about RHEL-1")
                && outcome.notes[0].contains(
                    "the request names it without a status, and lacks any CVE that only that \
                     issue names"
                ),
            "{:?}",
            outcome.notes
        );
        // No RHEL issue was read, so none is said not to name the CVE.
        assert!(
            outcome.notes[1].starts_with(&format!(
                "The merge request's description names {CVE}, which its title does not say \
                 it fixes, and no RHEL issue was read to say so"
            )),
            "{:?}",
            outcome.notes
        );
        assert!(outcome.body.unwrap().contains("/browse/RHEL-1)\n"));
        drop(world);

        // --yes shows the request and files nothing.
        let world = unasked(Some("glpat-1"));
        let err = run(&filing(&world), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(
                "the request may be incomplete, so --yes did not file it. Not read:\n  \
                 Red Hat's Jira, about RHEL-1\n"
            ) && err.ends_with("or without --yes to file the request as shown"),
            "{err}"
        );
        assert!(
            world.asked().iter().all(|r| r.starts_with("GET")),
            "{:?}",
            world.asked()
        );
        drop(world);

        // Somebody who is asked can still file it.
        let world = unasked(Some("glpat-1"));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let args = ProposeArgs {
            merge_request: Some(world.url(3)),
            note: Some("Because.".to_string()),
            ..Default::default()
        };
        let answers = Answers::new(&["y"]);
        let outcome = run(&args, &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.filed.is_some());
        block_on(world.server.verify());
    }

    #[test]
    #[serial_test::serial]
    fn a_cve_no_source_answers_about_is_said_and_yes_does_not_file() {
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({
            "title": format!("Fix {CVE}"),
            "description": "A fix.\n",
        })));
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.cves, [CVE]);
        assert!(
            outcome
                .body
                .unwrap()
                .contains(&format!("/{CVE}) — not rated yet")),
        );
        assert!(
            outcome.notes.iter().any(|n| n.starts_with(&format!(
                "None of Red Hat, NVD, cve.org or GitHub answered about {CVE}, so its line \
                 says \"not rated yet\""
            ))),
            "{:?}",
            outcome.notes
        );
        let err = run(&filing(&world), &world.env(false)).unwrap_err();
        assert!(
            err.contains(&format!(
                "so --yes did not file it. Not read:\n  the CVE sources, about {CVE}\n"
            )),
            "{err}"
        );
        assert!(
            world.asked().iter().all(|r| r.starts_with("GET")),
            "{:?}",
            world.asked()
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_draft_merge_request_is_proposed_with_a_note_and_a_plain_title() {
        // GitLab says it is a draft, or only the title does.
        for fields in [
            json!({"title": "Draft: Fix the crash", "draft": true}),
            json!({"title": "[draft] Fix the crash"}),
        ] {
            let world = new_world(None);
            let title = fields["title"].as_str().unwrap().to_string();
            world.has(world.mr(fields));
            let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
            assert_eq!(outcome.title.as_deref(), Some("zlib: Fix the crash"));
            assert!(
                outcome
                    .body
                    .unwrap()
                    .contains(&format!("- **MR**: [{title}](")),
                "{title}"
            );
            assert!(
                outcome
                    .notes
                    .iter()
                    .any(|n| n.starts_with("The merge request is a draft")),
                "{:?}",
                outcome.notes
            );
        }
        // One that is ready has no such note.
        let world = new_world(None);
        world.has(world.mr(json!({"draft": false})));
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert!(
            !outcome.notes.iter().any(|n| n.contains("draft")),
            "{:?}",
            outcome.notes
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_merge_request_the_sig_has_already_is_not_filed_again() {
        // A request in the tracker, open before closed. One for another
        // merge request does not count: neither one whose number starts
        // the same, nor one that mentions this one.
        let world = new_world(Some("glpat-1"));
        world.mount(
            Mock::given(method("GET"))
                .and(path(format!("{STREAM}/merge_requests/3")))
                .respond_with(ResponseTemplate::new(200).set_body_json(world.mr(json!({})))),
        );
        let url = world.url(3);
        world.mount(
            Mock::given(method("GET"))
                .and(path(format!("{SIG_TRACKER}/issues")))
                .and(query_param("search", url.as_str()))
                .and(query_param("in", "description"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    issue(
                        3,
                        "opened",
                        &format!("- **MR**: [y]({OTHER_MR}) — opened\n\nNeeds {url} first."),
                        "https://t/3"
                    ),
                    issue(
                        4,
                        "opened",
                        &format!("- **MR**: [x]({url}0)"),
                        "https://t/4"
                    ),
                    issue(5, "closed", &format!("- **MR**: [x]({url})"), "https://t/5"),
                    issue(
                        6,
                        "opened",
                        &format!("- **MR**: [x]({url}) — opened"),
                        "https://t/6"
                    ),
                ]))),
        );
        let outcome = run(&filing(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.existing.as_deref(), Some("https://t/6"));
        assert_eq!((outcome.filed, outcome.title), (None, None));
        assert!(
            world.asked().iter().all(|r| r.starts_with("GET")),
            "{:?}",
            world.asked()
        );
        drop(world);

        // The package's tracking issue in the SIG's repository for it
        // comes first, and the tracker is not searched then.
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({})));
        let url = world.url(3);
        world.sig_repo(json!([issue(
            1,
            "opened",
            &format!("- **MR**: [x]({url}) — opened"),
            "https://r/1"
        )]));
        let outcome = run(&filing(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.existing.as_deref(), Some("https://r/1"));
        assert!(
            !world.asked().contains(&format!("GET {SIG_TRACKER}/issues")),
            "{:?}",
            world.asked()
        );
        drop(world);

        // A repository whose issues name other merge requests leaves
        // the tracker to answer.
        let world = new_world(None);
        world.has(world.mr(json!({})));
        world.sig_repo(json!([]));
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.existing, None);
        assert!(outcome.body.is_some());
        assert!(
            world.asked().contains(&format!("GET {SIG_TRACKER}/issues")),
            "{:?}",
            world.asked()
        );
    }

    /// An open issue is where the merge request stands now, wherever it
    /// is: a closed tracking issue does not hide an open request.
    #[test]
    #[serial_test::serial]
    fn an_open_issue_for_the_merge_request_comes_before_a_closed_one() {
        // What a run finds, with these issues in the SIG's repository
        // for the package and in its tracker.
        let found = |tracked: &[(&str, &str)], requested: &[(&str, &str)]| {
            let world = new_world(None);
            let url = world.url(3);
            let issues = |of: &[(&str, &str)]| -> serde_json::Value {
                of.iter()
                    .map(|(state, at)| issue(1, state, &format!("- **MR**: [x]({url})"), at))
                    .collect()
            };
            world.mount(
                Mock::given(method("GET"))
                    .and(path(format!("{STREAM}/merge_requests/3")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(world.mr(json!({})))),
            );
            world.sig_repo(issues(tracked));
            world.requested(issues(requested));
            let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
            let searched = world.asked().contains(&format!("GET {SIG_TRACKER}/issues"));
            (outcome.existing, searched)
        };
        let at = |url: &str| Some(url.to_string());
        // The closed tracking issue does not hide the open request.
        assert_eq!(
            found(&[("closed", "https://r/1")], &[("opened", "https://t/2")]),
            (at("https://t/2"), true)
        );
        assert_eq!(
            found(
                &[("closed", "https://r/1")],
                &[("closed", "https://t/2"), ("opened", "https://t/3")]
            ),
            (at("https://t/3"), true)
        );
        // An open tracking issue is the answer, without a search of the
        // tracker.
        assert_eq!(
            found(
                &[("closed", "https://r/1"), ("opened", "https://r/2")],
                &[("opened", "https://t/3")]
            ),
            (at("https://r/2"), false)
        );
        // Both closed: the tracking issue, which says what the SIG did.
        assert_eq!(
            found(&[("closed", "https://r/1")], &[("closed", "https://t/2")]),
            (at("https://r/1"), true)
        );
        assert_eq!(
            found(&[], &[("closed", "https://t/2")]),
            (at("https://t/2"), true)
        );
    }

    /// An issue that mentions the merge request is not a request for
    /// it: one for another package can wait for it.
    #[test]
    #[serial_test::serial]
    fn an_issue_that_only_mentions_the_merge_request_is_not_for_it() {
        let world = new_world(Some("glpat-1"));
        let url = world.url(3);
        world.mount(
            Mock::given(method("GET"))
                .and(path(format!("{STREAM}/merge_requests/3")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(world.mr(json!({"description": "A fix.\n"}))),
                ),
        );
        let mentions = json!([
            issue(
                1,
                "opened",
                &format!("- **MR**: [y]({OTHER_MR}) — opened\n\nNeeds {url} first."),
                "https://t/1"
            ),
            issue(2, "opened", &format!("Please carry {url}."), "https://t/2"),
        ]);
        world.sig_repo(mentions.clone());
        world.requested(mentions);
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let outcome = run(&filing(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.existing, None);
        assert!(outcome.filed.is_some());
        // A slash at the end of the URL on the line is the same one.
        drop(world);
        let world = new_world(None);
        let url = world.url(3);
        world.mount(
            Mock::given(method("GET"))
                .and(path(format!("{STREAM}/merge_requests/3")))
                .respond_with(ResponseTemplate::new(200).set_body_json(world.mr(json!({})))),
        );
        world.requested(json!([issue(
            1,
            "opened",
            &format!("- **MR**: [x]({url}/) — opened"),
            "https://t/1"
        )]));
        let outcome = run(&dry_run(&world), &world.env(false)).unwrap();
        assert_eq!(outcome.existing.as_deref(), Some("https://t/1"));
    }

    /// What git printed when it failed is in the error, which is how a
    /// checkout git does not trust is told from a directory that is
    /// none.
    #[test]
    #[serial_test::serial]
    fn what_git_says_when_it_fails_is_in_the_error() {
        let world = new_world(None);
        world.open_from_fix(json!([world.mr(json!({"description": "A fix.\n"}))]));
        let args = ProposeArgs {
            dry_run: true,
            ..Default::default()
        };
        let remote = format!("remote) printf 'origin\\t%s (fetch)\\n' '{STREAM_REMOTE}' ;;");

        // A checkout of another user's, which git refuses to read.
        let err = run(
            &args,
            &world.stand_in(
                "echo \"fatal: detected dubious ownership in repository at '/srv/zlib'\" >&2\n\
                 echo >&2\n\
                 echo 'To add an exception for this directory, call:' >&2\n\
                 exit 128\n",
            ),
        )
        .unwrap_err();
        assert!(
            err.starts_with("git does not tell the branch checked out in ")
                && err.contains(
                    ":\n  fatal: detected dubious ownership in repository at '/srv/zlib'\n  \
                     To add an exception for this directory, call:\nRun this in the \
                     package's checkout, or give the merge request's URL"
                ),
            "{err}"
        );
        // One whose remotes git cannot list.
        let err = run(
            &args,
            &world.stand_in(
                "case \"$1\" in\n\
                 branch) echo fix ;;\n\
                 remote) echo 'fatal: bad config line 3 in file .git/config' >&2; exit 128 ;;\n\
                 esac\n",
            ),
        )
        .unwrap_err();
        assert!(
            err.starts_with("git does not list the remotes of the checkout in ")
                && err.contains(":\n  fatal: bad config line 3 in file .git/config\nRun this"),
            "{err}"
        );
        // A failure that says nothing is said to be that, and one that
        // says more than a pipe holds is read to its end.
        let err = run(&args, &world.stand_in("exit 3\n")).unwrap_err();
        assert!(
            err.contains(":\n  it ended with exit status: 3, saying nothing\nRun this"),
            "{err}"
        );
        let err = run(
            &args,
            &world.stand_in(
                "i=0; while [ $i -lt 3000 ]; do\n\
                 echo 'warning: one of very many lines that git prints' >&2; i=$((i+1))\n\
                 done\n\
                 echo 'fatal: the last line' >&2; exit 1\n",
            ),
        )
        .unwrap_err();
        assert!(
            err.len() > 100_000 && err.contains("\n  fatal: the last line\nRun this"),
            "{}",
            err.len()
        );
        assert_eq!(world.asked(), Vec::<String>::new());

        // A branch nothing is committed to has no commit, and that is
        // no failure: the merge request is found by the branch's name.
        let unborn = world.stand_in(&format!(
            "case \"$1\" in\n\
             branch) echo fix ;;\n\
             {remote}\n\
             rev-parse) echo \"fatal: ambiguous argument 'HEAD'\" >&2; exit 128 ;;\n\
             esac\n"
        ));
        let outcome = run(&args, &unborn).unwrap();
        assert_eq!(outcome.merge_request, world.url(3));
        assert!(
            outcome
                .notes
                .iter()
                .any(|n| n.contains("Only the name of its branch")),
            "{:?}",
            outcome.notes
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_git_that_does_not_end_is_stopped() {
        let world = new_world(None);
        let args = ProposeArgs {
            dry_run: true,
            ..Default::default()
        };
        let started = Instant::now();
        // It hangs, with its output open or closed.
        for script in ["exec sleep 60\n", "exec sleep 60 >/dev/null 2>&1\n"] {
            let stuck = Env {
                git_limit: Duration::from_millis(300),
                ..world.stand_in(script)
            };
            let err = run(&args, &stuck).unwrap_err();
            assert!(
                err.starts_with("`git branch --show-current` has not ended after 300ms in ")
                    && err.ends_with(", and was stopped: give the merge request's URL instead"),
                "{err}"
            );
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(world.asked(), Vec::<String>::new());
    }

    #[test]
    #[serial_test::serial]
    fn a_search_gitlab_refuses_stops_the_run() {
        let world = new_world(None);
        world.mount(
            Mock::given(method("GET"))
                .and(path(format!("{STREAM}/merge_requests/3")))
                .respond_with(ResponseTemplate::new(200).set_body_json(world.mr(json!({})))),
        );
        let err = run(&dry_run(&world), &world.env(false)).unwrap_err();
        assert!(
            err.contains("cannot search the issues of CentOS/proposed_updates/sig"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_filing_that_fails_says_whether_the_request_may_exist() {
        // The error of a run whose one filing GitLab answered so.
        let failed = |answer: ResponseTemplate| {
            let world = new_world(Some("glpat-1"));
            world.has(world.mr(json!({"description": "A fix.\n"})));
            world.mount(
                Mock::given(method("POST"))
                    .and(path(format!("{SIG_TRACKER}/issues")))
                    .respond_with(answer)
                    .expect(1),
            );
            let err = run(&filing(&world), &world.env(false)).unwrap_err();
            block_on(world.server.verify());
            err
        };
        let by_hand = "file the request by hand at ";
        let new = "/CentOS/proposed_updates/sig/-/issues/new (--dry-run shows it again), or ask \
                   the SIG: https://sigs.centos.org/proposed_updates/";
        let look = "Look for it before filing it again:\n    ";
        let issues = "/CentOS/proposed_updates/sig/-/issues\nRunning this again looks as well";

        // GitLab does not take the request: nothing is there.
        let err = failed(ResponseTemplate::new(400).set_body_string("no title"));
        assert!(
            err.contains("HTTP 400 Bad Request: no title\nThe request was not filed: file the")
                && err.contains(by_hand)
                && err.ends_with(new)
                && !err.contains(look),
            "{err}"
        );
        // It does not let the token file: the token is what to change.
        let err = failed(ResponseTemplate::new(403));
        assert!(
            err.contains(
                "HTTP 403 Forbidden: \nThe request was not filed: GitLab does not let the \
                 GitLab token in GITLAB_TOKEN file in CentOS/proposed_updates/sig, which \
                 takes the `api` scope. Set GITLAB_TOKEN to a token GitLab takes, or unset \
                 it to use the one `centos-contribute config --token 127.0.0.1"
            ) && err.contains("` keeps and run this again, or file the request by hand at ")
                && err.ends_with(new)
                && !err.contains(look),
            "{err}"
        );
        // No clear answer: the request may be there, and a second one
        // filed by hand would be one too many.
        let err = failed(ResponseTemplate::new(502).set_body_string("Bad Gateway"));
        assert!(
            err.contains(
                "HTTP 502 Bad Gateway: Bad Gateway\nThe request was sent, and whether it was \
                 filed is not known: it may have been.\n"
            ) && err.contains(look)
                && err.contains(issues)
                && err.contains("Only when it is not there, file the request by hand at ")
                && err.ends_with(new),
            "{err}"
        );
        // Filed, with an answer that says nothing.
        let err = failed(ResponseTemplate::new(201).set_body_string("<html>"));
        assert!(
            err.contains("did not parse: ")
                && err.contains(
                    "\nThe request was filed, and GitLab's answer naming it was not read.\n"
                )
                && err.contains(look)
                && err.contains("Only when it is not there, file the request by hand at "),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_token_gitlab_does_not_take_stops_the_run_before_anything_is_read() {
        let refuses = |status: u16| {
            let world = new_world(Some("glpat-old"));
            // Only the token that files gets this answer: a check that
            // sent another, or none, would not stop the run.
            world.mount(
                Mock::given(method("GET"))
                    .and(path("/api/v4/user"))
                    .and(header("private-token", "glpat-old"))
                    .respond_with(ResponseTemplate::new(status))
                    .with_priority(1),
            );
            world
        };
        let world = refuses(401);
        world.has(world.mr(json!({"description": "A fix.\n"})));
        let err = run(&filing(&world), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with(
                "the GitLab token in GITLAB_TOKEN is not accepted (HTTP 401 Unauthorized). \
                 Nothing was read. Set GITLAB_TOKEN to a token GitLab takes, or unset it to \
                 use the one `centos-contribute config --token 127.0.0.1"
            ) && err.ends_with("` keeps (--dry-run shows the request without a token)"),
            "{err}"
        );
        assert_eq!(world.asked(), ["GET /api/v4/user"]);
        // At a terminal too, before the first question.
        let unconfirmed = ProposeArgs {
            merge_request: Some(world.url(3)),
            ..Default::default()
        };
        let answers = Answers::new(&[]);
        let err = run(&unconfirmed, &world.env(true)).unwrap_err();
        assert!(err.contains("is not accepted"), "{err}");
        assert_eq!(answers.asked(), Vec::<String>::new());
        drop(answers);
        drop(world);

        // A GitLab that cannot say is no verdict on the token: the run
        // goes on, and the filing answers for it.
        let world = refuses(500);
        world.has(world.mr(json!({"description": "A fix.\n"})));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let outcome = run(&filing(&world), &world.env(false)).unwrap();
        assert!(outcome.filed.is_some());
        drop(world);

        // A token that cannot be sent at all is found as early.
        let world = new_world(None);
        let _token = EnvGuard::new(&[("GITLAB_TOKEN", "glpat\n-1")]);
        let err = run(&filing(&world), &world.env(false)).unwrap_err();
        assert!(
            err.starts_with("the GitLab token in GITLAB_TOKEN cannot be sent to http://127.0.0.1"),
            "{err}"
        );
        assert_eq!(world.asked(), Vec::<String>::new());
    }

    #[test]
    #[serial_test::serial]
    fn at_a_terminal_the_reason_is_asked_and_filing_is_confirmed() {
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({})));
        world.rhel(
            "key in (RHEL-1)",
            1,
            "zlib: a crash [rhel-10]",
            "It crashes.",
        );
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let args = ProposeArgs {
            merge_request: Some(world.url(3)),
            ..Default::default()
        };
        let answers = Answers::new(&["Our fleet crashes daily.", "y"]);
        let outcome = run(&args, &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        let asked = answers.asked();
        assert!(
            asked[0].starts_with("Why is the update needed"),
            "{asked:?}"
        );
        assert_eq!(asked[1], "File this request? [y/N]: ");
        assert!(outcome.filed.is_some());
        assert!(
            world.posted()["description"]
                .as_str()
                .unwrap()
                .starts_with("Our fleet crashes daily.\n\n- **MR**:")
        );
        drop(answers);
        drop(world);

        // Enter for no reason, and Enter again at filing, which is a
        // no: nothing is written.
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({})));
        let args = ProposeArgs {
            merge_request: Some(world.url(3)),
            ..Default::default()
        };
        let answers = Answers::new(&["", ""]);
        let outcome = run(&args, &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.filed, None);
        assert!(outcome.body.unwrap().starts_with("- **MR**:"));
        assert!(
            world.asked().iter().all(|r| r.starts_with("GET")),
            "{:?}",
            world.asked()
        );
        drop(answers);
        drop(world);

        // --note answers the first question, and --yes the second; a
        // dry run at a terminal still asks for the reason.
        let world = new_world(None);
        world.has(world.mr(json!({})));
        let answers = Answers::new(&["Because."]);
        let outcome = run(&dry_run(&world), &world.env(true)).unwrap();
        assert_eq!(answers.left(), 0);
        assert!(outcome.body.unwrap().starts_with("Because.\n\n"));
    }

    #[test]
    #[serial_test::serial]
    fn the_checkouts_merge_request_is_the_open_one_from_its_branch() {
        // Two forks pushed a branch of that name: the checkout's commit
        // says which.
        let world = new_world(None);
        world.open_from_fix(json!([
            world.mr(json!({"iid": 2, "sha": "bbbb", "web_url": world.url(2)})),
            world.mr(json!({})),
        ]));
        let args = ProposeArgs {
            dry_run: true,
            ..Default::default()
        };
        let env = world.checkout(Some("fix"), "aaaa", STREAM_REMOTE);
        let outcome = run(&args, &env).unwrap();
        assert_eq!(outcome.merge_request, world.url(3));
        assert_eq!(outcome.package, "zlib");
        assert!(
            !outcome
                .notes
                .iter()
                .any(|n| n.contains("The checkout is at")),
            "{:?}",
            outcome.notes
        );
        // The package is told by a fork's remote too, and by the SIG's.
        for remote in [
            "git@gitlab.com:alice/centos_rpms_zlib.git",
            "https://gitlab.com/CentOS/proposed_updates/rpms/zlib.git",
        ] {
            let env = world.checkout(Some("fix"), "aaaa", remote);
            assert_eq!(run(&args, &env).unwrap().package, "zlib", "{remote}");
        }
        drop(world);

        // One merge request, and a checkout that moved on: it is taken,
        // and the difference said.
        let world = new_world(None);
        world.open_from_fix(json!([world.mr(json!({}))]));
        let env = world.checkout(Some("fix"), "cccc", STREAM_REMOTE);
        let outcome = run(&args, &env).unwrap();
        assert_eq!(outcome.merge_request, world.url(3));
        assert!(
            outcome.notes[0].starts_with("The checkout is at cccc and the merge request at aaaa"),
            "{:?}",
            outcome.notes
        );
        // Only the branch's name ties them, which the note says.
        assert!(
            outcome.notes[0].contains("Only the name of its branch says")
                && outcome.notes[0].ends_with("--yes does not file a request for it."),
            "{:?}",
            outcome.notes
        );
    }

    /// Forks share branch names, so the one open merge request from a
    /// branch of the checkout's name can be someone else's.
    #[test]
    #[serial_test::serial]
    fn a_merge_request_found_by_branch_name_alone_is_filed_for_only_by_the_person_asked() {
        let world = new_world(Some("glpat-1"));
        world.open_from_fix(json!([world.mr(json!({"description": "A fix.\n"}))]));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let yes = ProposeArgs {
            yes: true,
            ..Default::default()
        };
        // The run stops at the listing, before anything else is read.
        let moved_on = world.checkout(Some("fix"), "cccc", STREAM_REMOTE);
        let err = run(&yes, &moved_on).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "{} is the only open merge request from a branch named fix, and the checkout \
                 is not at its commit (cccc here, aaaa there). Only the name of its branch",
                world.url(3)
            )),
            "{err}"
        );
        assert!(
            err.contains("so --yes did not file a request for it")
                && err.contains("Give the merge request's URL")
                && err.ends_with("or run without --yes to be asked"),
            "{err}"
        );
        assert_eq!(
            world.asked(),
            [
                "GET /api/v4/user".to_string(),
                format!("GET {STREAM}/merge_requests")
            ]
        );
        // At the checkout's commit it is the checkout's, and --yes files.
        let there = world.checkout(Some("fix"), "aaaa", STREAM_REMOTE);
        let outcome = run(&yes, &there).unwrap();
        assert!(outcome.filed.is_some());
        assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
        world.posted();
        drop(world);

        // Asked, with the same said first, the person can file.
        let world = new_world(Some("glpat-1"));
        world.open_from_fix(json!([world.mr(json!({"description": "A fix.\n"}))]));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let at_terminal = Env {
            terminal: true,
            ..world.checkout(Some("fix"), "cccc", STREAM_REMOTE)
        };
        let answers = Answers::new(&["", "y"]);
        let outcome = run(&ProposeArgs::default(), &at_terminal).unwrap();
        assert_eq!(answers.asked()[1], "File this request? [y/N]: ");
        assert!(outcome.filed.is_some());
        assert!(
            outcome.notes[0].contains("of that name: check that before filing."),
            "{:?}",
            outcome.notes
        );
        drop(answers);
        drop(world);

        // One a person picked among several is the one they mean, and
        // --yes files a request for it.
        let world = new_world(Some("glpat-1"));
        world.open_from_fix(json!([
            world.mr(json!({"iid": 2, "sha": "bbbb", "web_url": world.url(2)})),
            world.mr(json!({"description": "A fix.\n"})),
        ]));
        world.files(json!({"title": "zlib: Fix the crash on an empty window"}));
        let at_terminal = Env {
            terminal: true,
            ..world.checkout(Some("fix"), "cccc", STREAM_REMOTE)
        };
        let answers = Answers::new(&["!3"]);
        let outcome = run(&yes, &at_terminal).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.merge_request, world.url(3));
        assert!(outcome.filed.is_some());
        assert!(
            outcome.notes[0].ends_with("so push first if the checkout is ahead."),
            "{:?}",
            outcome.notes
        );
    }

    #[test]
    #[serial_test::serial]
    fn several_merge_requests_are_chosen_from_at_a_terminal_or_listed() {
        let world = new_world(None);
        world.open_from_fix(json!([
            world.mr(json!({"iid": 2, "sha": "bbbb", "web_url": world.url(2)})),
            world.mr(json!({"author": null})),
        ]));
        let args = ProposeArgs {
            dry_run: true,
            note: Some("Because.".to_string()),
            ..Default::default()
        };
        let env = world.checkout(Some("fix"), "cccc", STREAM_REMOTE);
        let err = run(&args, &env).unwrap_err();
        assert!(
            err.contains("several open merge requests of redhat/centos-stream/rpms/zlib")
                && err.contains(&format!(
                    "\n  {}  (Fix the crash on an empty window, by alice, into c10s)",
                    world.url(2)
                ))
                && err.contains(&format!(
                    "\n  {}  (Fix the crash on an empty window, into c10s)",
                    world.url(3)
                )),
            "{err}"
        );

        let answers = Answers::new(&["9", "!3"]);
        let at_terminal = Env {
            terminal: true,
            ..env
        };
        let outcome = run(&args, &at_terminal).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(outcome.merge_request, world.url(3));
        assert!(
            outcome.notes[0].starts_with("The checkout is at cccc"),
            "{:?}",
            outcome.notes
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_checkout_that_leads_to_no_merge_request_says_what_to_do() {
        let world = new_world(None);
        world.open_from_fix(json!([]));
        let args = ProposeArgs {
            dry_run: true,
            ..Default::default()
        };
        for (branch, remote, why) in [
            (None, STREAM_REMOTE, NOT_A_CHECKOUT),
            (Some(""), STREAM_REMOTE, "is on no branch"),
            (
                Some("fix"),
                "https://github.com/madler/zlib.git",
                "says which package it is of",
            ),
        ] {
            let err = run(&args, &world.checkout(branch, "aaaa", remote)).unwrap_err();
            assert!(
                err.contains(why) && err.contains("give the merge request's URL"),
                "{err}"
            );
        }
        assert_eq!(world.asked(), Vec::<String>::new());
        let err = run(&args, &world.checkout(Some("fix"), "aaaa", STREAM_REMOTE)).unwrap_err();
        assert!(
            err.contains("no open merge request of")
                && err.contains("/redhat/centos-stream/rpms/zlib comes from a branch named fix")
                && err.contains("push the branch and open one")
                && err.contains("give the merge request's URL"),
            "{err}"
        );
        // A git that cannot be run is said to be that.
        let no_git = Env {
            terminal: false,
            cwd: world.home.path().to_path_buf(),
            git: vec![world.home.path().join("no-git").display().to_string()],
            git_limit: LIMIT,
        };
        let err = run(&args, &no_git).unwrap_err();
        assert!(
            err.starts_with("cannot run ") && err.contains("install git"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn the_outcome_is_json_and_the_process_environment_is_detected() {
        let world = new_world(Some("glpat-1"));
        world.has(world.mr(json!({"description": "A fix.\n"})));
        world.files(json!({}));
        let args = ProposeArgs {
            json: true,
            verbose: true,
            ..filing(&world)
        };
        // At a terminal too, --json asks nothing: --yes files.
        let answers = Answers::new(&[]);
        let outcome = run(&args, &world.env(true)).unwrap();
        assert!(answers.asked().is_empty(), "{:?}", answers.asked());
        let json = serde_json::to_value(&outcome).unwrap();
        for key in [
            "merge_request",
            "package",
            "release",
            "issues",
            "cves",
            "notes",
            "project",
            "title",
            "body",
            "existing",
            "filed",
        ] {
            assert!(json.get(key).is_some(), "{key}: {json}");
        }
        assert_eq!(json["project"], TRACKER);
        assert_eq!(json["existing"], serde_json::Value::Null);

        let env = Env::detect().unwrap();
        assert_eq!(env.git, ["git"]);
        assert_eq!(env.cwd, std::env::current_dir().unwrap());
    }
}
