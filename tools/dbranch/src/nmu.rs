// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Recognize a non-maintainer upload and what its upload needs.
//!
//! An upload is an NMU when the person who signs its changelog entry
//! is neither the `Maintainer` nor one of the `Uploaders`, which is
//! the test `dch` applies too. The Developer's Reference ("When and
//! how to do an NMU") then asks for an NMU version (`1.25-1.1`, or
//! `+nmu1` for a native package), an entry starting "Non-maintainer
//! upload.", usually a DELAYED upload, and, on each bug it closes, the
//! debdiff and a note that the upload is waiting in DELAYED.

use crate::bts::{Bug, Person, people};

/// Where the recommendations come from, with its address.
pub fn reference() -> String {
    let source = crate::cite::DEVREF_NMU.source;
    format!("{} ({})", source.text(), source.url().unwrap_or_default())
}

/// How long an upload waits in the DELAYED queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delay {
    /// Straight to the archive, with no DELAYED queue.
    None,
    /// `DELAYED/<days>`, 0 to 15. A delay of 0 still goes through the
    /// queue, which differs from no delay at all.
    Days(u8),
}

/// What the top changelog entry says about an NMU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nmu {
    /// Who signs the entry.
    pub signer: Person,
    /// When it was signed, in seconds since the epoch.
    pub signed: Option<i64>,
    /// Who is in `Maintainer` and `Uploaders`.
    pub maintainers: Vec<Person>,
    /// Bug numbers the entry closes.
    pub closes: Vec<u32>,
    /// What the entry does differently from an NMU's: the version or
    /// the first line. Empty when it follows the reference.
    pub problems: Vec<String>,
}

/// The delay the Developer's Reference recommends for an NMU, from the
/// bugs it fixes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub days: u8,
    /// Which of [`RECOMMENDED_DELAYS`] applies, and what decided it.
    pub reason: String,
    /// What is known of each bug, a line each.
    pub evidence: Vec<String>,
}

/// What an upload changes, written to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    /// The version it starts from.
    pub from: String,
    pub path: String,
    /// Whether it compares the files with the patches applied (see
    /// [`applied_debdiff_argv`]).
    pub applied: bool,
}

/// A mail telling a bug that its fix was uploaded: to
/// `<bug>@bugs.debian.org`, which reaches the maintainer and the bug
/// log, carrying `Control: tag -1 + ...` so one mail does both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BugMail {
    pub to: String,
    pub subject: String,
    /// The body, wrapped for mail.
    pub body: String,
    /// The path of the diff to attach.
    pub diff: Option<String>,
}

/// An upload waiting in the archive's DELAYED queue, from
/// ftp-master's deferred status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deferred {
    /// When it leaves the queue (`Delayed-Until`). The status's
    /// `Delay-Remaining` is left out: it stays at what it was when the
    /// upload arrived instead of counting down.
    pub until: String,
    /// The name of its `.changes` file in the queue (`Changes-file`),
    /// which `dcut` takes.
    pub changes: String,
}

/// Which package's `dcut` is installed: they take a queue command's
/// arguments differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dcut {
    /// `dput`'s, taking the archive's own syntax: `cancel <changes>`.
    Dput,
    /// `dput-ng`'s, taking options: `cancel -f <changes>`.
    DputNg,
}

/// ftp-master's machine-readable list of the uploads in the DELAYED
/// queue, the one the deferred uploads page links to.
pub const DEFERRED_STATUS_URL: &str = "https://ftp-master.debian.org/deferred/status";

/// The dput host whose DELAYED queue `dbranch` follows up. The `dcut`
/// commands name it although it is dput's own default: `--stage notify`
/// may run where the default is another queue, as on Ubuntu.
pub const DELAYED_HOST: &str = "ftp-master";

/// The longest delay the DELAYED queue offers.
pub const MAX_DELAY: u8 = 15;

/// The Developer's Reference's recommended delays in days, and the
/// uploads each is for ("When and how to do an NMU").
pub const RECOMMENDED_DELAYS: [(u8, &str); 4] = [
    (
        0,
        "only release-critical bugs older than 7 days, with no maintainer activity for \
         7 days and no sign of a fix in progress",
    ),
    (2, "only release-critical bugs older than 7 days"),
    (5, "only release-critical and important bugs"),
    (15, "other NMUs"),
];

/// Parse `--delayed`: a number of days from 0 to 15, or `none`.
pub fn parse_delay(value: &str) -> Result<Delay, String> {
    if value.eq_ignore_ascii_case("none") {
        return Ok(Delay::None);
    }
    match value.parse::<u8>() {
        Ok(days) if days <= MAX_DELAY => Ok(Delay::Days(days)),
        _ => Err(format!(
            "expected a number of days from 0 to {MAX_DELAY}, or none; got '{value}'"
        )),
    }
}

/// Read the top changelog entry and `debian/control`, and say whether
/// the upload is an NMU. `None` when it is the maintainer's or an
/// uploader's own, a team upload (an entry starting "Team upload.",
/// made by a member of the maintaining team who isn't listed), or when
/// the entry has no signer to compare.
pub fn detect(changelog: &str, control: &str) -> Option<Nmu> {
    let entry = top_entry(changelog);
    let (signer, signed) = signer(&entry)?;
    let maintainers = maintainers(control);
    // By address alone, as dch does.
    let listed = |m: &Person| m.address.eq_ignore_ascii_case(&signer.address);
    if maintainers.is_empty() || maintainers.iter().any(listed) {
        return None;
    }
    let first_line = entry
        .iter()
        .skip(1)
        .map(|l| l.trim().trim_start_matches("* "))
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    if first_line == "Team upload." {
        return None;
    }
    let mut problems = Vec::new();
    let version = entry
        .first()
        .and_then(|header| header.split_once('(')?.1.split_once(')'))
        .map(|(version, _)| version.to_string())
        .unwrap_or_default();
    if let Some(problem) = version_problem(&version) {
        problems.push(problem);
    }
    if first_line != "Non-maintainer upload." {
        problems.push("its entry should start with \"* Non-maintainer upload.\"".to_string());
    }
    Some(Nmu {
        signer,
        signed,
        maintainers,
        closes: closes(&entry.join("\n")),
        problems,
    })
}

/// The delay the Developer's Reference recommends for `nmu`, at `now`
/// (seconds since the epoch), given the bugs it closes. `None` when the
/// tracker's answer lacks one of them.
///
/// The reference's 0 days asks for no maintainer activity and no sign of
/// a fix in progress, which a log shows only in part: a team's member
/// need not be listed as a maintainer. So any recent message from
/// someone other than the reporter and the uploader rules it out.
pub fn suggest_delay(nmu: &Nmu, bugs: &[Bug], now: i64) -> Option<Suggestion> {
    let bugs: Vec<&Bug> = nmu
        .closes
        .iter()
        .map(|n| bugs.iter().find(|b| b.number == *n))
        .collect::<Option<_>>()?;
    let recent = |then: i64| now - then <= 7 * DAY;
    let maintains = |p: &Person| nmu.maintainers.iter().any(|m| m.is(p));
    // The last message that may be the maintainers'. A reporter who is
    // one counts, told by the tracker's record of them too, whose name
    // is always decoded.
    let last_reply = |bug: &Bug| {
        let reported_by_maintainer = maintains(&bug.submitter);
        bug.replies()?
            .rev()
            .filter(|m| !m.from.is(&nmu.signer))
            .find(|m| reported_by_maintainer || maintains(&m.from) || !m.from.is(&bug.submitter))
            .cloned()
    };
    let lesser = |b: &&&Bug| !b.is_release_critical();
    let (days, why) = if bugs.is_empty() {
        (15, "it closes no bug".to_string())
    } else if let Some(bug) = bugs
        .iter()
        .filter(lesser)
        .find(|b| b.severity != "important")
        .or(bugs.iter().find(lesser))
    {
        let days = if bug.severity == "important" { 5 } else { 15 };
        (days, format!("#{} is {}", bug.number, bug.severity))
    } else if let Some(bug) = bugs.iter().find(|b| recent(b.reported)) {
        let ago = ago(now - bug.reported);
        (5, format!("#{} was reported {ago}", bug.number))
    } else if let Some(bug) = bugs.iter().find(|b| b.tags.iter().any(|t| t == "pending")) {
        (2, format!("#{} is tagged pending", bug.number))
    } else if let Some(bug) = bugs.iter().find(|b| b.done) {
        (2, format!("#{} is closed already", bug.number))
    } else if let Some(bug) = bugs.iter().find(|b| b.messages.is_none()) {
        (2, format!("the log of #{} could not be read", bug.number))
    } else if let Some(reply) = bugs
        .iter()
        .filter_map(|b| last_reply(b))
        .find(|m| recent(m.received))
    {
        let ago = ago(now - reply.received);
        let did = if reply.report { "reported" } else { "wrote to" };
        (2, format!("{} {did} #{} {ago}", reply.from, reply.bug))
    } else {
        (0, "nobody else wrote to them in that time".to_string())
    };
    let rule = RECOMMENDED_DELAYS
        .iter()
        .find(|(d, _)| *d == days)
        .map(|(_, rule)| *rule)
        .unwrap_or_default();
    let evidence = bugs
        .iter()
        .map(|bug| {
            let last = match (&bug.messages, last_reply(bug)) {
                (None, _) => "log not read".to_string(),
                (_, None) => "no reply from anyone else".to_string(),
                (_, Some(m)) => {
                    let role = match maintains(&m.from) {
                        true => ", a maintainer",
                        false => "",
                    };
                    let merged = match (m.bug == bug.number, m.report) {
                        (true, _) => String::new(),
                        (_, false) => format!(", to #{}, merged with it", m.bug),
                        (_, true) => format!(", reporting #{}, merged with it", m.bug),
                    };
                    let ago = ago(now - m.received);
                    format!("last reply {ago} from {}{role}{merged}", m.from)
                }
            };
            let reported = ago(now - bug.reported);
            format!(
                "#{}: {}, reported {reported}, {last}",
                bug.number, bug.severity
            )
        })
        .collect();
    Some(Suggestion {
        days,
        reason: format!("{rule} ({why})"),
        evidence,
    })
}

/// `curl -fsS --max-time 30 <deferred status>` — fetch the DELAYED
/// queue's contents.
pub fn deferred_status_argv() -> Vec<String> {
    ["curl", "-fsS", "--max-time", "30", DEFERRED_STATUS_URL]
        .map(String::from)
        .to_vec()
}

/// The DELAYED queue's entry for `package` at `version`, from the
/// deferred status: stanzas of `Field: value` lines, one per upload.
pub fn deferred_entry(status: &str, package: &str, version: &str) -> Option<Deferred> {
    for stanza in status.split("\n\n") {
        let field = |name: &str| {
            stanza
                .lines()
                .filter(|l| !l.starts_with([' ', '\t']))
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.trim() == name)
                .map(|(_, v)| v.trim().to_string())
        };
        // The status's Version comes from the .changes, epoch and all;
        // compare with and without it.
        if field("Source").as_deref() == Some(package)
            && field("Version").is_some_and(|v| no_epoch(&v) == no_epoch(version))
        {
            return Some(Deferred {
                until: field("Delayed-Until").unwrap_or_default(),
                changes: field("Changes-file").unwrap_or_default(),
            });
        }
    }
    None
}

/// Which `dcut` a script is, from its text. Running it to ask is not
/// safe: `dput-ng`'s reads `--version` as an upload with no command.
pub fn dcut_flavor(script: &str) -> Dcut {
    match script.contains("import dput.command") {
        true => Dcut::DputNg,
        false => Dcut::Dput,
    }
}

/// `dcut ftp-master cancel <changes>` — remove an upload from the
/// DELAYED queue.
pub fn dcut_cancel(dcut: Dcut, changes: &str) -> String {
    let command = match dcut {
        Dcut::Dput => format!("cancel {changes}"),
        Dcut::DputNg => format!("cancel -f {changes}"),
    };
    format!("dcut {DELAYED_HOST} {command}")
}

/// `dcut ftp-master reschedule <changes> <DAYS>-day` — move an upload
/// to another DELAYED queue, with the days left to fill in.
pub fn dcut_reschedule(dcut: Dcut, changes: &str) -> String {
    let command = match dcut {
        Dcut::Dput => format!("reschedule {changes} <DAYS>-day"),
        Dcut::DputNg => format!("reschedule -f {changes} -d <DAYS>"),
    };
    format!("dcut {DELAYED_HOST} {command}")
}

/// When `nmu`'s signer sent `bug` the diff of this upload, in seconds
/// since the epoch: a mail with `nmudiff`'s subject, or a diff attached
/// that is named for this version. Someone else's diff of the same
/// version is another change, and a reply to it is no diff; nor does one
/// older than the changelog entry count, as when the NMU was cancelled,
/// corrected and uploaded again under the same version. `None` when there is none, or when the
/// bug's log could not be read.
pub fn diff_sent(nmu: &Nmu, bug: &Bug, package: &str, version: &str) -> Option<i64> {
    let title = diff_subject(package, version);
    let version = no_epoch(version);
    let stems = [
        format!("{package}_{version}"),
        format!("{package}-{version}"),
    ];
    let is_diff = |name: &String| {
        stems
            .iter()
            .filter_map(|stem| name.strip_prefix(stem.as_str()))
            .map(|rest| rest.strip_prefix("-nmu").unwrap_or(rest))
            .any(|rest| matches!(rest, ".debdiff" | ".diff" | ".patch"))
    };
    bug.messages
        .iter()
        .flatten()
        .filter(|m| m.from.is(&nmu.signer) && nmu.signed.is_none_or(|t| m.received >= t))
        .find(|m| m.subject == title || m.attachments.iter().any(is_diff))
        .map(|m| m.received)
}

/// Whether the archive accepted this upload and told `bug` so, by the
/// mail that closes it ("Bug#1: fixed in <package> <version>").
pub fn accepted(bug: &Bug, package: &str, version: &str) -> bool {
    let fixed = format!(": fixed in {package} {version}");
    let mut messages = bug.messages.iter().flatten();
    messages.any(|m| m.subject.ends_with(&fixed))
}

/// Whether [`debsnap_argv`]'s output says that the snapshots lack the
/// version. Its exit status, 2, doesn't tell: some failures to fetch
/// share it.
pub fn not_in_snapshots(output: &str) -> bool {
    output.contains("No matching versions found")
}

/// `debsnap -d <dir> <package> <version>` — fetch a version of the
/// source package that was in the archive, from snapshot.debian.org: the
/// pool drops the version an NMU replaces.
pub fn debsnap_argv(dir: &str, package: &str, version: &str) -> Vec<String> {
    ["timeout", "300", "debsnap", "-d", dir, package, version]
        .map(String::from)
        .to_vec()
}

/// `debdiff <old .dsc> <new .dsc>` — what the upload changes.
pub fn debdiff_argv(old: &str, new: &str) -> Vec<String> {
    ["debdiff", old, new].map(String::from).to_vec()
}

/// [`debdiff_argv`] for a package that keeps its changes in git
/// ([`crate::singlepatch`]): with the patches applied to both, so that a
/// change to a file reads as one, and without the generated patch.
pub fn applied_debdiff_argv(old: &str, new: &str) -> Vec<String> {
    let exclude = crate::singlepatch::GENERATED;
    ["debdiff", "--apply-patches", "--exclude", exclude, old, new]
        .map(String::from)
        .to_vec()
}

/// Whether a version is numbered as an NMU's (`1.25-1.1`, `1.2+nmu1`).
pub fn is_nmu_version(version: &str) -> bool {
    version_problem(version).is_none()
}

/// The name of a source package version's `.dsc`.
pub fn dsc_name(package: &str, version: &str) -> String {
    format!("{package}_{}.dsc", no_epoch(version))
}

/// The files a `.dsc` lists in `Checksums-Sha256`: the rest of the
/// source package.
pub fn dsc_files(dsc: &str) -> Vec<String> {
    dsc.lines()
        .skip_while(|l| !l.starts_with("Checksums-Sha256:"))
        .skip(1)
        .take_while(|l| l.starts_with(' '))
        .filter_map(|l| l.split_whitespace().nth(2))
        .map(String::from)
        .collect()
}

/// The name `nmudiff` gives the diff it mails.
pub fn diff_name(package: &str, version: &str) -> String {
    format!("{package}-{}-nmu.diff", no_epoch(version))
}

/// The mail to one bug the NMU closes: that it was uploaded, and when it
/// leaves the DELAYED queue (`until`, the queue's own answer, or counted
/// from the upload without one), adding `tags` to the bug, with `diff`
/// attached. With a diff it has `nmudiff`'s subject, by which
/// [`diff_sent`] finds it later. `Delay::None` also stands for an upload
/// that has left the queue: the mail says nothing of waiting.
pub fn bug_mail(
    bug: u32,
    package: &str,
    version: &str,
    delay: Delay,
    until: Option<&str>,
    tags: &[&str],
    diff: Option<&Diff>,
) -> BugMail {
    let mut note = format!("I've uploaded an NMU of {package} ({version}), fixing this bug");
    note.push_str(&match delay {
        Delay::None => ".".to_string(),
        // DELAYED/0 is processed at the next queue run, too soon for an
        // answer to change anything.
        Delay::Days(0) => {
            ", to DELAYED/0, so it reaches the archive at the next queue run.".to_string()
        }
        Delay::Days(days) => {
            // The day alone: the queue doesn't name its time zone.
            let when = match until.and_then(|u| u.split_whitespace().next()) {
                Some(date) => format!("on {date}"),
                None => format!("in {days} day{}", if days == 1 { "" } else { "s" }),
            };
            format!(
                ", to DELAYED/{days}. It reaches the archive {when} unless it is delayed \
                 further or cancelled; please tell me if you'd like either."
            )
        }
    });
    if let Some(diff) = diff {
        note.push_str(&format!(" The diff from {} is attached", diff.from));
        note.push_str(match diff.applied {
            true => {
                ", as changes to the files themselves, without the generated \
                 debian/patches/debian-changes."
            }
            false => ".",
        });
    }
    let mut body = String::new();
    if !tags.is_empty() {
        body = format!("Control: tag -1 + {}\n\n", tags.join(" "));
    }
    for line in wrap(&note, MAIL_WIDTH) {
        body.push_str(&line);
        body.push('\n');
    }
    let subject = match (diff, delay) {
        (Some(_), _) => diff_subject(package, version),
        (None, Delay::Days(days)) => format!("{package} {version} uploaded to DELAYED/{days}"),
        (None, Delay::None) => format!("{package} {version} uploaded"),
    };
    BugMail {
        to: format!("{bug}@bugs.debian.org"),
        subject,
        body,
        diff: diff.map(|d| d.path.clone()),
    }
}

/// `xdg-email --subject <s> --body <b> [--attach <diff>] <to>` — open the
/// mail in the desktop's mail client, for the person to read and send.
pub fn xdg_email_argv(mail: &BugMail) -> Vec<String> {
    let mut v = vec![
        "xdg-email".to_string(),
        "--subject".to_string(),
        mail.subject.clone(),
        "--body".to_string(),
        mail.body.clone(),
    ];
    if let Some(diff) = &mail.diff {
        v.extend(["--attach".to_string(), diff.clone()]);
    }
    v.push(mail.to.clone());
    v
}

/// How every note [`mr_note`] writes for this upload starts, so a
/// merge request that has one already is not noted again.
pub fn mr_note_prefix(package: &str, version: &str) -> String {
    format!("Uploaded as a non-maintainer upload of {package} {version}")
}

/// The note for the merge request the NMU was prepared in, with its
/// bugs as URLs, since GitLab reads `#N` as one of its own issues.
pub fn mr_note(package: &str, version: &str, delay: Delay, bugs: &[u32]) -> String {
    let queue = match delay {
        Delay::Days(days) => format!(" to DELAYED/{days}"),
        Delay::None => String::new(),
    };
    let mut note = format!("{}{queue}", mr_note_prefix(package, version));
    if !bugs.is_empty() {
        let urls: Vec<String> = bugs
            .iter()
            .map(|b| format!("https://bugs.debian.org/{b}"))
            .collect();
        note.push_str(&format!(", closing {}", urls.join(", ")));
    }
    note.push('.');
    note
}

/// The width a mail body is wrapped at, leaving room for `> ` quoting
/// in replies.
const MAIL_WIDTH: usize = 68;

/// The subject `nmudiff` gives its mail.
fn diff_subject(package: &str, version: &str) -> String {
    format!("{package}: diff for NMU version {version}")
}

/// A version without its epoch, as file names have it.
fn no_epoch(version: &str) -> &str {
    version.split_once(':').map_or(version, |(_, rest)| rest)
}

/// Wrap `text` at word boundaries to lines of at most `width`
/// characters (a longer word gets a line of its own).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The header, body and trailer of the top changelog entry, as lines.
fn top_entry(changelog: &str) -> Vec<&str> {
    let mut entry = Vec::new();
    for line in changelog.lines() {
        if entry.is_empty() && line.trim().is_empty() {
            continue;
        }
        entry.push(line);
        if line.starts_with(" -- ") {
            break;
        }
    }
    entry
}

/// Seconds in a day.
const DAY: i64 = 24 * 60 * 60;

/// A number of seconds as an age in days.
pub(crate) fn ago(seconds: i64) -> String {
    match seconds / DAY {
        ..=0 => "less than a day ago".to_string(),
        1 => "1 day ago".to_string(),
        days => format!("{days} days ago"),
    }
}

/// Who signs the entry, and when, from its ` -- Name <address>  date`
/// trailer.
fn signer(entry: &[&str]) -> Option<(Person, Option<i64>)> {
    let trailer = entry.last()?.strip_prefix(" -- ")?;
    let date = trailer.rsplit_once('>')?.1.trim();
    let signed = chrono::DateTime::parse_from_rfc2822(date).ok();
    let signer = people(trailer).into_iter().next()?;
    Some((signer, signed.map(|d| d.timestamp())))
}

/// The people in the source stanza's `Maintainer` and `Uploaders`
/// fields, `Uploaders` continuation lines included.
pub(crate) fn maintainers(control: &str) -> Vec<Person> {
    let mut out = Vec::new();
    let mut in_field = false;
    for line in control.lines() {
        if line.trim().is_empty() {
            break; // the end of the source stanza
        }
        if line.starts_with('#') {
            continue; // a comment, which may sit inside a field
        }
        if line.starts_with([' ', '\t']) {
            if in_field {
                out.extend(people(line));
            }
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or_default();
        in_field = ["Maintainer", "Uploaders"]
            .iter()
            .any(|f| field.trim().eq_ignore_ascii_case(f));
        if in_field {
            out.extend(people(value));
        }
    }
    out
}

/// Why a version isn't an NMU's, or `None` when it is: a non-native
/// package's Debian revision gains a `.N` (`1.25-1.1`, or `-0.1` for a
/// new upstream version), a native package's version a `+nmuN`.
fn version_problem(version: &str) -> Option<String> {
    let ok = match version.rsplit_once('-') {
        Some((_, revision)) => revision.contains('.'),
        None => version.contains("+nmu"),
    };
    (!ok).then(|| {
        format!(
            "its version {version} is not an NMU version (1.2-3.1, or 1.2+nmu1 for \
             a native package)"
        )
    })
}

/// The bug numbers in an entry's `Closes:` statements, in order and
/// without repeats (`Closes: #1, #2`, also written `closes: bug#3`).
fn closes(text: &str) -> Vec<u32> {
    let mut bugs = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("closes:") {
        rest = &rest[at + "closes:".len()..];
        let mut list = rest;
        loop {
            let trimmed = list.trim_start();
            let trimmed = trimmed.strip_prefix("bug").unwrap_or(trimmed);
            let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed).trim_start();
            let digits: String = trimmed.chars().take_while(char::is_ascii_digit).collect();
            let Ok(bug) = digits.parse::<u32>() else {
                break;
            };
            if !bugs.contains(&bug) {
                bugs.push(bug);
            }
            list = &trimmed[digits.len()..];
            match list.trim_start().strip_prefix(',') {
                Some(after) => list = after,
                None => break,
            }
        }
    }
    bugs
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROL: &str = "\
Source: libdeflate
Maintainer: Deflate Team <libdeflate@packages.debian.org>
Uploaders: Nick Black <dankamongmen@gmail.com>,
           Andrea Pappacoda <tachi@debian.org>
Section: libs

Package: libdeflate0
Maintainer: Not The Source <other@example.org>
";

    fn changelog(version: &str, first: &str, signer: &str) -> String {
        format!(
            "libdeflate ({version}) unstable; urgency=medium\n\n  * {first}\n  \
             * Backport upstream's fix\n    for FTBFS with glibc 2.43 (Closes: #1145454).\n\n \
             -- {signer}  Fri, 13 Nov 2026 21:19:42 +0000\n\n\
             libdeflate (1.25-1) unstable; urgency=medium\n\n  * New upstream release.\n\n \
             -- Andrea Pappacoda <tachi@debian.org>  Sun, 01 Jun 2026 10:00:00 +0000\n"
        )
    }

    #[test]
    fn wrap_breaks_at_words() {
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("toolongword x", 4), ["toolongword", "x"]);
        assert!(wrap("", 10).is_empty());
    }

    #[test]
    fn each_dcut_gets_its_own_syntax() {
        // The scripts' imports, from dput 1.2.7 and dput-ng 1.48.
        let dput = dcut_flavor("import re\nimport sys\nfrom dput.dcut import dcut\n");
        let ng = dcut_flavor("import dput.core\nimport dput.command\n");
        assert_eq!((dput, ng), (Dcut::Dput, Dcut::DputNg));
        let changes = "foo_1.2-1.1_source.changes";
        assert_eq!(
            dcut_cancel(dput, changes),
            "dcut ftp-master cancel foo_1.2-1.1_source.changes"
        );
        assert_eq!(
            dcut_cancel(ng, changes),
            "dcut ftp-master cancel -f foo_1.2-1.1_source.changes"
        );
        assert_eq!(
            dcut_reschedule(dput, changes),
            "dcut ftp-master reschedule foo_1.2-1.1_source.changes <DAYS>-day"
        );
        assert_eq!(
            dcut_reschedule(ng, changes),
            "dcut ftp-master reschedule -f foo_1.2-1.1_source.changes -d <DAYS>"
        );
    }

    #[test]
    fn parse_delay_takes_days_or_none() {
        assert_eq!(parse_delay("2"), Ok(Delay::Days(2)));
        assert_eq!(parse_delay("0"), Ok(Delay::Days(0)));
        assert_eq!(parse_delay("15"), Ok(Delay::Days(15)));
        assert_eq!(parse_delay("None"), Ok(Delay::None));
        assert!(parse_delay("16").unwrap_err().contains("0 to 15"));
        assert!(parse_delay("-1").is_err());
        assert!(parse_delay("soon").is_err());
    }

    /// 2026-12-01 12:00 UTC.
    const NOW: i64 = 1796126400;

    /// A bug reported `days` before [`NOW`] by A Reporter, with replies
    /// given as days before it and who from.
    fn bug(number: u32, severity: &str, days: i64, replies: &[(i64, &str)]) -> Bug {
        let who = |s: &str| people(s).remove(0);
        Bug {
            number,
            severity: severity.to_string(),
            reported: NOW - days * DAY,
            tags: Vec::new(),
            submitter: who("A Reporter <reporter@example.org>"),
            done: false,
            merged: Vec::new(),
            messages: Some(
                replies
                    .iter()
                    .map(|(days, from)| crate::bts::Message {
                        bug: number,
                        report: false,
                        received: NOW - days * DAY,
                        from: who(from),
                        subject: String::new(),
                        attachments: Vec::new(),
                    })
                    .collect(),
            ),
            title: String::new(),
            sources: Vec::new(),
            affects: 0,
        }
    }

    /// The suggestion for an NMU by An Uploader closing `bugs`.
    fn suggest(bugs: &[Bug]) -> Suggestion {
        let who = "An Uploader <uploader@example.org>";
        let text = changelog("1.25-1.1", "Non-maintainer upload.", who);
        let mut nmu = detect(&text, CONTROL).unwrap();
        nmu.closes = bugs.iter().map(|b| b.number).collect();
        suggest_delay(&nmu, bugs, NOW).unwrap()
    }

    #[test]
    fn the_severity_and_age_of_the_bugs_pick_the_delay() {
        assert_eq!(suggest(&[]).days, 15);
        assert!(suggest(&[]).reason.contains("it closes no bug"));
        let old = bug(1, "serious", 98, &[]);
        assert_eq!(suggest(std::slice::from_ref(&old)).days, 0);
        // One lesser or newer bug decides for the upload.
        let important = bug(2, "important", 98, &[]);
        let both = suggest(&[old.clone(), important.clone()]);
        assert_eq!(both.days, 5);
        assert_eq!(
            both.reason,
            "only release-critical and important bugs (#2 is important)"
        );
        let normal = bug(3, "normal", 98, &[]);
        let all = suggest(&[old.clone(), important, normal]);
        assert_eq!(all.days, 15);
        assert_eq!(all.reason, "other NMUs (#3 is normal)");
        let new = suggest(&[old, bug(4, "grave", 7, &[])]);
        assert_eq!(new.days, 5);
        assert!(new.reason.contains("#4 was reported 7 days ago"), "{new:?}");
        assert_eq!(suggest(&[bug(5, "critical", 8, &[])]).days, 0);
    }

    #[test]
    fn a_recent_reply_or_an_unread_log_rules_out_no_delay() {
        // The reporter's and the uploader's own messages don't count,
        // from another address either.
        let own = [
            (98, "A Reporter <reporter@example.org>"),
            (3, "A Reporter <other@example.net>"),
            (1, "An Uploader <other@example.com>"),
        ];
        let own = suggest(&[bug(1145454, "serious", 98, &own)]);
        assert_eq!(own.days, 0);
        assert_eq!(
            own.evidence,
            ["#1145454: serious, reported 98 days ago, no reply from anyone else"]
        );
        // A maintainer, from an address debian/control doesn't have.
        let maintainer = suggest(&[bug(1, "serious", 98, &[(1, "Nick Black <n@example.org>")])]);
        assert_eq!(maintainer.days, 2);
        assert_eq!(
            maintainer.reason,
            "only release-critical bugs older than 7 days (Nick Black wrote to #1 1 day ago)"
        );
        assert!(
            maintainer.evidence[0].ends_with("from Nick Black, a maintainer"),
            "{maintainer:?}"
        );
        // Someone else may be a member of the team; a reply over a week
        // old no longer counts.
        let other = suggest(&[bug(1, "serious", 98, &[(7, "X <x@y>")])]);
        assert_eq!(other.days, 2);
        let old = suggest(&[bug(1, "serious", 98, &[(8, "X <x@y>")])]);
        assert_eq!(old.days, 0);
        assert!(old.evidence[0].ends_with("last reply 8 days ago from X"));
        let mut unread = bug(1, "serious", 98, &[]);
        unread.messages = None;
        let unread = suggest(&[unread]);
        assert_eq!(unread.days, 2);
        assert!(unread.evidence[0].ends_with("log not read"));
        let mut pending = bug(1, "serious", 98, &[]);
        pending.tags = vec!["pending".to_string()];
        assert_eq!(suggest(&[pending]).days, 2);
        let mut done = bug(1, "serious", 98, &[]);
        done.done = true;
        assert_eq!(suggest(&[done]).days, 2);
    }

    #[test]
    fn a_reply_to_a_merged_bug_names_that_bug() {
        let mut merged = bug(1, "serious", 98, &[(1, "X <x@y>")]);
        merged.messages.as_mut().unwrap()[0].bug = 2;
        let mut report = merged.clone();
        report.messages.as_mut().unwrap()[0].report = true;
        let report = suggest(&[report]);
        assert_eq!(report.days, 2);
        assert!(report.reason.contains("X reported #2 1 day ago"));
        assert!(
            report.evidence[0].ends_with("from X, reporting #2, merged with it"),
            "{report:?}"
        );
        let merged = suggest(&[merged]);
        assert_eq!(merged.days, 2);
        assert!(merged.reason.contains("X wrote to #2 1 day ago"));
        assert!(
            merged.evidence[0].ends_with("last reply 1 day ago from X, to #2, merged with it"),
            "{merged:?}"
        );
    }

    #[test]
    fn a_reporter_who_maintains_the_package_counts_as_active() {
        let mut reported = bug(1, "serious", 98, &[(2, "Nick Black <n@example.org>")]);
        reported.submitter = people("Nick Black <nick@example.org>").remove(0);
        assert_eq!(suggest(&[reported.clone()]).days, 2);
        // Their name encoded in the message, from the address they
        // reported it from.
        let encoded = "=?UTF-8?B?TmljayBCbGFjaw==?= <nick@example.org>";
        let messages = reported.messages.as_mut().unwrap();
        messages[0].from = people(encoded).remove(0);
        assert_eq!(suggest(&[reported]).days, 2);
    }

    #[test]
    fn a_bug_the_tracker_did_not_report_gets_no_suggestion() {
        let text = changelog("1.25-1.1", "Non-maintainer upload.", "M <m@x>");
        let nmu = detect(&text, CONTROL).unwrap();
        let another = bug(1, "serious", 98, &[]);
        assert_eq!(suggest_delay(&nmu, &[another], NOW), None);
        assert_eq!(ago(3600), "less than a day ago");
    }

    #[test]
    fn someone_outside_maintainer_and_uploaders_makes_an_nmu() {
        let text = changelog(
            "1.25-1.1",
            "Non-maintainer upload.",
            "Michel Lind <michel@michel-slm.name>",
        );
        let nmu = detect(&text, CONTROL).unwrap();
        assert_eq!(nmu.signer.address, "michel@michel-slm.name");
        assert_eq!(nmu.closes, [1145454]);
        assert!(nmu.problems.is_empty(), "{:?}", nmu.problems);
    }

    #[test]
    fn an_uploader_or_the_maintainer_is_not_an_nmu() {
        for signer in [
            "Andrea Pappacoda <TACHI@debian.org>",
            "Deflate Team <libdeflate@packages.debian.org>",
        ] {
            let text = changelog("1.25-2", "New upstream release.", signer);
            assert_eq!(detect(&text, CONTROL), None, "{signer}");
        }
        // A binary stanza's Maintainer is not the source's.
        let text = changelog("1.25-1.1", "Fix.", "Not The Source <other@example.org>");
        assert!(detect(&text, CONTROL).is_some());
    }

    #[test]
    fn a_team_upload_is_not_an_nmu() {
        let text = changelog("1.25-2", "Team upload.", "M <member@x>");
        assert_eq!(detect(&text, CONTROL), None);
    }

    #[test]
    fn a_comment_inside_uploaders_keeps_the_rest() {
        let control = "Source: x\nMaintainer: T <t@x>\nUploaders: A <a@x>,\n\
                       # B retired\n C <c@x>\n";
        let text = changelog("1.25-2", "Fix.", "C <c@x>");
        assert_eq!(detect(&text, control), None);
    }

    #[test]
    fn nothing_to_compare_is_not_an_nmu() {
        let text = changelog("1.25-1.1", "Fix.", "Michel Lind <michel@michel-slm.name>");
        assert_eq!(detect(&text, "Source: libdeflate\n"), None);
        assert_eq!(detect("libdeflate (1.0-1) unstable\n", CONTROL), None);
    }

    #[test]
    fn a_wrong_version_or_first_line_is_reported() {
        let text = changelog("1.25-2", "Fix the build.", "M <m@x>");
        let nmu = detect(&text, CONTROL).unwrap();
        assert_eq!(nmu.problems.len(), 2, "{:?}", nmu.problems);
        assert!(nmu.problems[0].contains("1.25-2 is not an NMU version"));
        assert!(nmu.problems[1].contains("Non-maintainer upload."));
    }

    #[test]
    fn nmu_versions() {
        assert_eq!(version_problem("1.25-1.1"), None);
        assert_eq!(version_problem("1.26-0.1"), None);
        assert_eq!(version_problem("2:1.0-3.2"), None);
        assert_eq!(version_problem("0.4+nmu1"), None);
        assert!(version_problem("0.4").is_some());
        assert!(version_problem("1.0-2").is_some());
    }

    #[test]
    fn closes_reads_every_form_once() {
        assert_eq!(
            closes("(Closes: #1, #2)\n  * x (closes: bug#3, 2)\n  * Closes:#4 and #5"),
            [1, 2, 3, 4]
        );
        assert!(closes("no bugs").is_empty());
    }

    #[test]
    fn deferred_entry_matches_source_and_version() {
        let status = "\
Changes-file: alire_1.2.1-2.2_source.changes
Delayed-Until: 2026-12-01 22:28:36
Delay-Remaining: 0 days 10:33
Source: alire
Version: 1.2.1-2.2

Changes-file: libdeflate_1.25-1.1_source.changes
Location: DEFERRED
Delayed-Until: 2026-12-03 11:53:05
Delay-Remaining: 1 days 23:57
Source: libdeflate
Version: 1.25-1.1
Changes:
 libdeflate (1.25-1.1) unstable; urgency=medium
 Source: not-a-field
";
        assert_eq!(
            deferred_entry(status, "libdeflate", "1.25-1.1"),
            Some(Deferred {
                until: "2026-12-03 11:53:05".to_string(),
                changes: "libdeflate_1.25-1.1_source.changes".to_string(),
            })
        );
        assert_eq!(deferred_entry(status, "libdeflate", "1.25-1.2"), None);
        let epoch = "Source: foo\nVersion: 1:2.3-1.1\nDelayed-Until: x\nDelay-Remaining: y\n";
        assert!(deferred_entry(epoch, "foo", "1:2.3-1.1").is_some());
        assert!(deferred_entry(epoch, "foo", "2.3-1.1").is_some());
        assert_eq!(deferred_entry(status, "not-a-field", "1.25-1.1"), None);
        assert_eq!(deferred_entry("", "libdeflate", "1.25-1.1"), None);
        assert_eq!(
            deferred_status_argv(),
            ["curl", "-fsS", "--max-time", "30", DEFERRED_STATUS_URL]
        );
    }

    #[test]
    fn a_diff_counts_as_sent_only_for_this_upload() {
        let me = "A Developer <dev@example.org>";
        let entry = changelog("1:1.25-1.1", "Non-maintainer upload.", me);
        let nmu = detect(&entry, CONTROL).unwrap();
        let sent = |by: &str, subject: &str, attachment: &str| {
            let mut bug = bug(1, "serious", 30, &[(3, by)]);
            let mail = &mut bug.messages.as_mut().unwrap()[0];
            mail.subject = subject.to_string();
            mail.attachments = vec![attachment.to_string()];
            diff_sent(&nmu, &bug, "libdeflate", "1:1.25-1.1").is_some()
        };
        let titled = "libdeflate: diff for NMU version 1:1.25-1.1";
        assert!(sent(me, titled, ""));
        for name in [
            "libdeflate_1.25-1.1.debdiff",
            "libdeflate-1.25-1.1-nmu.diff",
            "libdeflate-1.25-1.1.patch",
        ] {
            assert!(sent(me, "hello", name), "{name}");
        }
        // Another version's, or no diff at all.
        for name in [
            "libdeflate_1.25-1.10.debdiff",
            "libdeflate_1.25-1.1.1.debdiff",
            "libdeflate_1.25-1.debdiff",
            "libdeflate_1.25-1.1.build",
        ] {
            assert!(!sent(me, "hello", name), "{name}");
        }
        assert!(!sent(me, &format!("{titled}0"), ""));
        // Mailed before the entry was signed: the diff of an earlier try.
        let mut later = nmu.clone();
        later.signed = Some(NOW);
        let mut old = bug(1, "serious", 30, &[(3, me)]);
        old.messages.as_mut().unwrap()[0].subject = titled.to_string();
        assert!(diff_sent(&nmu, &old, "libdeflate", "1:1.25-1.1").is_some());
        assert!(diff_sent(&later, &old, "libdeflate", "1:1.25-1.1").is_none());
        // Nor is a reply to someone else's.
        assert!(!sent(me, &format!("Re: {titled}"), ""));
        // Someone else's NMU of the same version is another change.
        assert!(!sent("Other <other@example.org>", titled, ""));

        let mut unread = bug(1, "serious", 30, &[]);
        unread.messages = None;
        assert_eq!(diff_sent(&nmu, &unread, "libdeflate", "1.25-1.1"), None);
    }

    #[test]
    fn an_upload_is_accepted_when_the_archive_told_the_bug() {
        let mut closed = bug(1, "serious", 30, &[(3, "F <f@example.org>")]);
        // As in libdeflate's #1145454.
        let subject = "Bug#1145454: fixed in libdeflate 1.25-1.1";
        closed.messages.as_mut().unwrap()[0].subject = subject.to_string();
        assert!(accepted(&closed, "libdeflate", "1.25-1.1"));
        assert!(!accepted(&closed, "libdeflate", "1.25-1"));
        closed.messages = None;
        assert!(!accepted(&closed, "libdeflate", "1.25-1.1"));
    }

    #[test]
    fn the_diff_is_made_with_devscripts() {
        assert!(not_in_snapshots(
            "debsnap: No matching versions found for hello\n"
        ));
        assert!(!not_in_snapshots("debsnap: No source files found\n"));
        assert_eq!(
            debsnap_argv("/tmp/x/old", "hello", "1:2.10-5"),
            [
                "timeout",
                "300",
                "debsnap",
                "-d",
                "/tmp/x/old",
                "hello",
                "1:2.10-5"
            ]
        );
        assert!(is_nmu_version("1:2.10-5.1"));
        assert!(!is_nmu_version("1:2.10-5"));
        assert_eq!(debdiff_argv("a", "b"), ["debdiff", "a", "b"]);
        assert_eq!(dsc_name("hello", "1:2.10-5"), "hello_2.10-5.dsc");
        let dsc = "Format: 3.0 (quilt)\nChecksums-Sha256:\n aa 12 a.orig.tar.xz\n \
                   bb 34 a.debian.tar.xz\nFiles:\n cc 12 other\n";
        assert_eq!(dsc_files(dsc), ["a.orig.tar.xz", "a.debian.tar.xz"]);
        assert!(dsc_files("").is_empty());
        assert_eq!(diff_name("hello", "1:2.10-5.1"), "hello-2.10-5.1-nmu.diff");
    }

    #[test]
    fn a_bugs_mail_says_how_long_and_carries_the_diff() {
        let mail = |delay, tags: &[&str], diff| {
            bug_mail(1145454, "libdeflate", "1.25-1.1", delay, None, tags, diff)
        };
        let diff = Diff {
            from: "1.25-1".to_string(),
            path: "/x/a.diff".to_string(),
            applied: false,
        };
        let plain = mail(Delay::Days(2), &["pending"], None);
        assert_eq!(plain.to, "1145454@bugs.debian.org");
        assert_eq!(plain.subject, "libdeflate 1.25-1.1 uploaded to DELAYED/2");
        assert!(plain.body.starts_with("Control: tag -1 + pending\n\nI've"));
        assert!(plain.body.contains("in 2 days"));
        assert!(!plain.body.contains("attached"));
        assert_eq!(
            xdg_email_argv(&plain),
            [
                "xdg-email",
                "--subject",
                &plain.subject,
                "--body",
                &plain.body,
                "1145454@bugs.debian.org"
            ]
        );
        assert!(
            mail(Delay::Days(1), &[], None)
                .body
                .contains("in 1 day unless")
        );

        let full = mail(Delay::Days(2), &["patch", "pending"], Some(&diff));
        assert_eq!(full.subject, "libdeflate: diff for NMU version 1.25-1.1");
        assert!(full.body.starts_with("Control: tag -1 + patch pending\n"));
        let text = full.body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.ends_with("The diff from 1.25-1 is attached."),
            "{text}"
        );
        assert!(full.body.lines().all(|l| l.len() <= MAIL_WIDTH));
        assert_eq!(
            xdg_email_argv(&full)[5..],
            ["--attach", "/x/a.diff", "1145454@bugs.debian.org"]
        );

        // The queue's own date counts, on whatever day this is sent.
        let until = Some("2026-12-03 11:53:05");
        let dated = bug_mail(1, "x", "1-1.1", Delay::Days(5), until, &[], None);
        let text = dated.body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains("reaches the archive on 2026-12-03 unless"),
            "{text}"
        );
        assert!(!text.contains("5 days"), "{text}");

        let direct = mail(Delay::None, &[], Some(&diff));
        assert!(direct.body.starts_with("I've uploaded"), "{}", direct.body);
        assert!(!direct.body.contains("DELAYED"), "{}", direct.body);
        assert_eq!(
            mail(Delay::None, &[], None).subject,
            "libdeflate 1.25-1.1 uploaded"
        );
    }

    #[test]
    fn mr_note_names_the_queue_and_bug_urls() {
        assert_eq!(
            mr_note("libdeflate", "1.25-1.1", Delay::Days(2), &[1145454]),
            "Uploaded as a non-maintainer upload of libdeflate 1.25-1.1 to DELAYED/2, \
             closing https://bugs.debian.org/1145454."
        );
        assert_eq!(
            mr_note("x", "1-1.1", Delay::None, &[]),
            "Uploaded as a non-maintainer upload of x 1-1.1."
        );
    }
}
