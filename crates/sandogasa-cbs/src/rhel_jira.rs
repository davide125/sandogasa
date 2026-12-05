// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Telling a RHEL Jira issue that a Proposed Update fixing it is
//! released (#156): RHEL users follow the issue in Jira, not the SIG's
//! tracking issue on GitLab, so the issue gets one comment per released
//! build, saying how to install it.
//!
//! What is the SIG's here: the issue's key, which a Proposed Updates
//! branch carries in its name (`c10s-proposed-RHEL-306261`), the
//! comment's text, and when not to comment. A restricted issue (one
//! with a security level, such as an embargoed security issue) is left
//! alone, since its watchers may be the only people meant to know of
//! the fix yet; and a build an earlier comment already names, whoever
//! posted it, is not announced again, as Jira comments cannot carry a
//! hidden marker the way GitLab's do. A resolved issue may still get
//! the comment, but not by default: the build can be released after
//! the issue was rejected, or fixed by a newer CentOS Stream compose,
//! when the comment would only mislead. Reading and posting go through
//! [`sandogasa_jira`]; the caller logs in and blocks on the futures.
//!
//! The SIG also tells an issue still open when it retires a Proposed
//! Update because the change is in CentOS Stream (#303), as nothing
//! else may: the change can reach stock outside the issue's own
//! process, as a compose change did for RHEL-86174.

use sandogasa_jira::{Comment, Issue, JiraClient};

/// What to do on one RHEL issue about one released build.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Plan {
    /// Post `body` on the issue. `closed` is its status and
    /// resolution (`Closed (Won't Do)`) when it is resolved, so the
    /// comment is not [`suggested`](Plan::suggested).
    Post {
        key: String,
        nvr: String,
        body: String,
        closed: Option<String>,
    },
    /// Leave the issue alone, for `reason`.
    Skip {
        key: String,
        nvr: String,
        reason: Skip,
    },
}

/// Why an issue gets no comment.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Skip {
    /// It has this security level, so not everyone may read it.
    Restricted(String),
    /// An earlier comment already names the build: by whom, and on
    /// which day, as far as Jira says.
    Mentioned {
        by: Option<String>,
        on: Option<String>,
    },
    /// Jira answered that there is no such issue, or none these
    /// credentials can see.
    NotVisible,
    /// There is no Jira token to post with.
    NoToken,
    /// The issue could not be read: the error, rendered.
    Lookup(String),
    /// It is resolved already, with this status and resolution, so
    /// there is nothing to ask of it.
    Resolved(String),
}

impl Plan {
    /// The issue's key.
    pub fn key(&self) -> &str {
        match self {
            Plan::Post { key, .. } | Plan::Skip { key, .. } => key,
        }
    }

    /// The build the comment is about.
    pub fn nvr(&self) -> &str {
        match self {
            Plan::Post { nvr, .. } | Plan::Skip { nvr, .. } => nvr,
        }
    }

    /// Whether to post by default: a planned comment on an issue not
    /// resolved yet. A caller asking whether to post takes this as the
    /// answer Enter gives.
    pub fn suggested(&self) -> bool {
        matches!(self, Plan::Post { closed: None, .. })
    }

    /// For a report line, why there is no comment, in a few words
    /// (`restricted: Red Hat Employee`, `no Jira token`); `None` for a
    /// comment to post.
    pub fn reason(&self) -> Option<String> {
        let Plan::Skip { reason, .. } = self else {
            return None;
        };
        Some(match reason {
            Skip::Restricted(level) => format!("restricted: {level}"),
            Skip::Mentioned { by, on } => format!("{} already names it", said(by, on)),
            Skip::NotVisible => "not visible to this account".to_string(),
            Skip::NoToken => "no Jira token".to_string(),
            Skip::Lookup(e) => format!("could not be read: {e}"),
            Skip::Resolved(state) => format!("already {state}"),
        })
    }

    /// For a person: the comment as it will be posted, indented under a
    /// line naming the issue and, when resolved, its state, or why
    /// there is none. `set_up` is the
    /// command that sets up a Jira token (`cpu-sig-tracker config`),
    /// for the hint on a missing one.
    pub fn describe(&self, set_up: &str) -> String {
        match self {
            Plan::Post {
                key, body, closed, ..
            } => {
                let indented: Vec<String> = body
                    .lines()
                    .map(|l| {
                        if l.is_empty() {
                            String::new()
                        } else {
                            format!("    {l}")
                        }
                    })
                    .collect();
                let state = match closed {
                    Some(state) => format!(", though it is {state}"),
                    None => String::new(),
                };
                format!(
                    "Comment on {key} ({}){state}:\n{}\n",
                    browse_url(key),
                    indented.join("\n")
                )
            }
            Plan::Skip { key, nvr, reason } => {
                let why = match reason {
                    Skip::Restricted(level) => format!("it is restricted ({level})"),
                    Skip::Mentioned { by, on } => {
                        format!("{} already names {nvr}", said(by, on))
                    }
                    Skip::NotVisible => "Jira shows no such issue to this account".to_string(),
                    Skip::NoToken => format!(
                        "there is no Jira token to post with (`{set_up}` sets the one the \
                         sandogasa tools share)"
                    ),
                    Skip::Lookup(e) => format!("it could not be read: {e}"),
                    Skip::Resolved(state) => format!("it is {state} already"),
                };
                format!("No comment on {key}: {why}.\n")
            }
        }
    }
}

/// The RHEL Jira site, as `sandogasa-rhel-jira` has it.
pub const SITE: &str = sandogasa_rhel_jira::SITE;

/// The issue's page on the RHEL Jira site, for a person to open: where
/// `sandogasa-rhel-jira` puts it.
pub fn browse_url(key: &str) -> String {
    sandogasa_rhel_jira::browse_url(SITE, key)
}

/// The RHEL issue a Proposed Updates branch is for:
/// `c10s-proposed-RHEL-306261` → `RHEL-306261`. `None` for a branch
/// keyed by a CVE or an advisory, or not a Proposed Updates branch.
pub fn key_from_branch(branch: &str) -> Option<&str> {
    let (_, key) = branch.split_once("-proposed-")?;
    let number = key.strip_prefix("RHEL-")?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(key)
}

/// The comment announcing `nvr`, released for `release` (`c10s`), in
/// the wiki markup Jira's v2 API takes: the build, the person's own
/// `notes` when there are any (posted as they are, so in wiki markup
/// too), how to install it, and where the SIG tracks it, when there is
/// a tracking issue.
pub fn comment(
    nvr: &str,
    release: &str,
    package: &str,
    tracking_url: Option<&str>,
    notes: Option<&str>,
) -> String {
    let stream = release.trim_start_matches('c').trim_end_matches('s');
    let tracked = match tracking_url {
        Some(url) => format!("The SIG tracks the update in [its tracking issue|{url}]; more"),
        None => "More".to_string(),
    };
    let notes = match notes.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("\n\n{n}\n\n"),
        None => " ".to_string(),
    };
    format!(
        "The CentOS Proposed Updates SIG has released {nvr} for CentOS Stream {stream}, \
         with the fix for this issue.{notes}To install it:\n\n\
         {{noformat}}\n\
         sudo dnf install centos-release-proposed_updates\n\
         sudo dnf upgrade {package}\n\
         {{noformat}}\n\n\
         {tracked} about the repository, including enabling CRB, at \
         https://sigs.centos.org/proposed_updates/content/repositories/\n"
    )
}

/// The words [`retired_comment`] opens with, which [`plan_retired`]
/// looks for to tell whether an issue was told already.
const RETIRED: &str = "has retired its Proposed Update";

/// The comment telling a RHEL issue that the SIG retired its Proposed
/// Update of `package` for `release` (`c10s`) because the change is in
/// CentOS Stream, in Jira's wiki markup: `evidence` says how it got
/// there (`[its merge request|…] was merged on 2025-09-26`), then the
/// person's own `notes`, posted as they are, the SIG's tracking issue,
/// and that the issue can be closed if nothing else is left.
pub fn retired_comment(
    package: &str,
    release: &str,
    evidence: &str,
    tracking_url: &str,
    notes: Option<&str>,
) -> String {
    let stream = release.trim_start_matches('c').trim_end_matches('s');
    let notes = match notes.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("\n\n{n}\n\n"),
        None => " ".to_string(),
    };
    format!(
        "The CentOS Proposed Updates SIG {RETIRED} of {package} for CentOS Stream {stream}, as \
         the change is in CentOS Stream: {evidence}.{notes}The SIG tracked the update in \
         [its tracking issue|{tracking_url}]. If nothing else is left to do here, this issue \
         can be closed.\n"
    )
}

/// Whether `body`, a comment as Jira gives it back, names `nvr` as a
/// whole: not as the start of a longer NVR (`…el10_1`), and whatever
/// backslash escapes Jira added in turning the comment back into wiki
/// markup (`2\~proposed`).
pub fn mentions(body: &str, nvr: &str) -> bool {
    let text = body.replace('\\', "");
    let part = |c: char| c.is_alphanumeric() || "-_.~+^".contains(c);
    text.match_indices(nvr).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let mut after = text[at + nvr.len()..].chars();
        let ends = match after.next() {
            None => true,
            // A sentence's full stop, not a longer release.
            Some('.') => !after.next().is_some_and(char::is_alphanumeric),
            Some(c) => !part(c),
        };
        !before.is_some_and(part) && ends
    })
}

/// What to do on the issue `key` about `nvr`, given what reading it
/// found (`Ok(None)` when Jira showed no such issue) and whether there
/// is a token to post with. A restricted issue is left alone first,
/// whatever else holds; an issue hidden from a run with no token is
/// put down to the missing token, which is what to fix. A resolved
/// issue is planned with its state, for the caller to ask about.
pub fn plan(
    key: &str,
    nvr: &str,
    body: String,
    looked_up: Result<Option<(Issue, Vec<Comment>)>, String>,
    can_post: bool,
) -> Plan {
    plan_with(
        key,
        nvr,
        body,
        looked_up,
        can_post,
        |c| mentions(c, nvr),
        false,
    )
}

/// What to do on the issue `key` about the SIG retiring the update
/// `tracking_url` tracks, as [`plan`] does about a release, with a
/// [`retired_comment`] as `body`. The plan's `nvr` is `tracking_url`.
/// An issue resolved already is left alone, and so is one with a
/// comment saying the update was retired and naming its tracking issue,
/// by either form of its URL.
pub fn plan_retired(
    key: &str,
    tracking_url: &str,
    body: String,
    looked_up: Result<Option<(Issue, Vec<Comment>)>, String>,
    can_post: bool,
) -> Plan {
    // GitLab gives a work item's page as `/-/issues/N` or
    // `/-/work_items/N`; a comment naming either names the issue.
    let forms = [
        tracking_url.to_string(),
        tracking_url.replace("/-/issues/", "/-/work_items/"),
        tracking_url.replace("/-/work_items/", "/-/issues/"),
    ];
    let told =
        |c: &str| c.replace('\\', "").contains(RETIRED) && forms.iter().any(|u| mentions(c, u));
    plan_with(key, tracking_url, body, looked_up, can_post, told, true)
}

/// Read the issue `key` and its comments, for [`plan`]: `Ok(None)` when
/// Jira shows no such issue.
pub async fn look_up(
    client: &JiraClient,
    key: &str,
) -> Result<Option<(Issue, Vec<Comment>)>, String> {
    let Some(issue) = client.issue(key).await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let comments = client.comments(key).await.map_err(|e| e.to_string())?;
    Ok(Some((issue, comments)))
}

/// Post a planned comment; a skipped one posts nothing.
pub async fn post(client: &JiraClient, plan: &Plan) -> Result<(), String> {
    match plan {
        Plan::Post { key, body, .. } => client.add_comment(key, body).await.map(|_| ()),
        Plan::Skip { .. } => Ok(()),
    }
}

/// [`plan`] and [`plan_retired`]: `named` says whether a comment's
/// body already says what `body` would, and `skip_resolved` leaves a
/// resolved issue alone rather than planning a comment with its state.
fn plan_with(
    key: &str,
    nvr: &str,
    body: String,
    looked_up: Result<Option<(Issue, Vec<Comment>)>, String>,
    can_post: bool,
    named: impl Fn(&str) -> bool,
    skip_resolved: bool,
) -> Plan {
    let skip = |reason| Plan::Skip {
        key: key.to_string(),
        nvr: nvr.to_string(),
        reason,
    };
    let (issue, comments) = match looked_up {
        Err(e) => return skip(Skip::Lookup(e)),
        Ok(None) if !can_post => return skip(Skip::NoToken),
        Ok(None) => return skip(Skip::NotVisible),
        Ok(Some(found)) => found,
    };
    if let Some(level) = issue.security_level() {
        return skip(Skip::Restricted(level.to_string()));
    }
    let closed = issue
        .resolution()
        .map(|r| format!("{} ({r})", issue.status()));
    if skip_resolved && let Some(state) = closed {
        return skip(Skip::Resolved(state));
    }
    if let Some(c) = comments.iter().find(|c| named(&c.body)) {
        return skip(Skip::Mentioned {
            by: c.author.as_ref().map(|a| a.display_name.clone()),
            on: c
                .created
                .as_deref()
                .and_then(|t| t.get(..10))
                .map(String::from),
        });
    }
    if !can_post {
        return skip(Skip::NoToken);
    }
    Plan::Post {
        key: key.to_string(),
        nvr: nvr.to_string(),
        body,
        closed,
    }
}

/// The comment that already names a build, for a person: "Davide
/// Cavalca's comment of 2026-11-13", or as much of that as Jira gave.
fn said(by: &Option<String>, on: &Option<String>) -> String {
    match (by, on) {
        (Some(by), Some(on)) => format!("{by}'s comment of {on}"),
        (Some(by), None) => format!("a comment by {by}"),
        (None, Some(on)) => format!("a comment of {on}"),
        (None, None) => "a comment there".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const NVR: &str = "rsync-3.5.0-2~proposed.el10";

    fn issue(security: Option<&str>) -> Issue {
        serde_json::from_value(serde_json::json!({
            "key": "RHEL-306261",
            "fields": {
                "summary": "s",
                "status": {"name": "New"},
                "security": security.map(|name| serde_json::json!({"name": name})),
            }
        }))
        .unwrap()
    }

    fn resolved(status: &str, resolution: &str) -> Issue {
        serde_json::from_value(serde_json::json!({
            "key": "RHEL-306261",
            "fields": {
                "summary": "s",
                "status": {"name": status},
                "resolution": {"name": resolution},
            }
        }))
        .unwrap()
    }

    fn said(body: &str) -> Comment {
        serde_json::from_value(serde_json::json!({"id": "1", "body": body})).unwrap()
    }

    fn decide(found: Result<Option<(Issue, Vec<Comment>)>, String>, can_post: bool) -> Plan {
        plan("RHEL-306261", NVR, "BODY".into(), found, can_post)
    }

    fn reason(p: Plan) -> Skip {
        match p {
            Plan::Skip { reason, .. } => reason,
            Plan::Post { .. } => panic!("expected a skip"),
        }
    }

    #[test]
    fn the_key_comes_from_a_rhel_branch_only() {
        assert_eq!(
            key_from_branch("c10s-proposed-RHEL-306261"),
            Some("RHEL-306261")
        );
        assert_eq!(key_from_branch("c9s-proposed-CVE-2026-1234"), None);
        assert_eq!(key_from_branch("c9s-proposed-ALSA-2026-1234"), None);
        assert_eq!(key_from_branch("c10s-proposed-RHEL-"), None);
        assert_eq!(key_from_branch("c10s-proposed-RHEL-12a"), None);
        assert_eq!(key_from_branch("c10s-hs"), None);
    }

    #[test]
    fn the_comment_says_how_to_install_and_where_it_is_tracked() {
        let url = "https://gitlab.com/CentOS/proposed_updates/rpms/rsync/-/work_items/1";
        assert_eq!(
            comment(NVR, "c10s", "rsync", Some(url), None),
            "The CentOS Proposed Updates SIG has released rsync-3.5.0-2~proposed.el10 for \
             CentOS Stream 10, with the fix for this issue. To install it:\n\n\
             {noformat}\n\
             sudo dnf install centos-release-proposed_updates\n\
             sudo dnf upgrade rsync\n\
             {noformat}\n\n\
             The SIG tracks the update in [its tracking issue|https://gitlab.com/CentOS/\
             proposed_updates/rpms/rsync/-/work_items/1]; more about the repository, \
             including enabling CRB, at \
             https://sigs.centos.org/proposed_updates/content/repositories/\n"
        );
        let untracked = comment("rsync-3.5.0-2~proposed.el9", "c9s", "rsync", None, None);
        assert!(untracked.contains("for CentOS Stream 9, "), "{untracked}");
        assert!(
            untracked.contains("\n\nMore about the repository"),
            "{untracked}"
        );
    }

    #[test]
    fn the_persons_notes_come_after_the_announcement() {
        let noted = comment(
            NVR,
            "c10s",
            "rsync",
            None,
            Some("  The fix is not in CentOS Stream yet.\n"),
        );
        assert!(
            noted.starts_with(
                "The CentOS Proposed Updates SIG has released rsync-3.5.0-2~proposed.el10 for \
                 CentOS Stream 10, with the fix for this issue.\n\n\
                 The fix is not in CentOS Stream yet.\n\n\
                 To install it:\n\n{noformat}\n"
            ),
            "{noted}"
        );
        // Blank notes are none.
        assert_eq!(
            comment(NVR, "c10s", "rsync", None, Some(" \n")),
            comment(NVR, "c10s", "rsync", None, None)
        );
    }

    const TRACKING: &str = "https://gitlab.com/CentOS/proposed_updates/rpms/mesa/-/work_items/1";

    fn retired(found: Result<Option<(Issue, Vec<Comment>)>, String>) -> Plan {
        plan_retired("RHEL-306261", TRACKING, "BODY".into(), found, true)
    }

    #[test]
    fn the_retirement_comment_says_how_the_change_reached_stock() {
        let evidence = "[Add mesa-vulkan-drivers to all architectures|https://gitlab.com/x/-/\
                        merge_requests/970] was merged on 2025-09-26";
        assert_eq!(
            retired_comment("mesa", "c10s", evidence, TRACKING, None),
            format!(
                "The CentOS Proposed Updates SIG has retired its Proposed Update of mesa for \
                 CentOS Stream 10, as the change is in CentOS Stream: {evidence}. The SIG \
                 tracked the update in [its tracking issue|{TRACKING}]. If nothing else is \
                 left to do here, this issue can be closed.\n"
            )
        );
        let noted = retired_comment(
            "mesa",
            "c10s",
            "e",
            TRACKING,
            Some(" Shipped by the compose.\n"),
        );
        assert!(
            noted.contains("CentOS Stream: e.\n\nShipped by the compose.\n\nThe SIG tracked"),
            "{noted}"
        );
    }

    #[test]
    fn a_retirement_is_told_once_and_only_to_an_open_issue() {
        let told = retired_comment("mesa", "c10s", "e", TRACKING, None);
        assert!(matches!(
            retired(Ok(Some((issue(None), vec![said("unrelated")])))),
            Plan::Post { closed: None, .. }
        ));
        // Jira escapes what it gives back; the release announcement
        // names the tracking issue too, but is no retirement.
        let announced = comment(NVR, "c10s", "mesa", Some(TRACKING), None);
        assert!(matches!(
            retired(Ok(Some((issue(None), vec![said(&announced)])))),
            Plan::Post { .. }
        ));
        assert!(matches!(
            reason(retired(Ok(Some((
                issue(None),
                vec![said(&told.replace('~', "\\~"))]
            ))))),
            Skip::Mentioned { .. }
        ));
        let other_form = told.replace("/-/work_items/", "/-/issues/");
        assert!(matches!(
            reason(retired(Ok(Some((issue(None), vec![said(&other_form)]))))),
            Skip::Mentioned { .. }
        ));
        let p = retired(Ok(Some((resolved("Closed", "Done"), vec![]))));
        assert_eq!(p.reason().as_deref(), Some("already Closed (Done)"));
        assert_eq!(
            p.describe("x"),
            "No comment on RHEL-306261: it is Closed (Done) already.\n"
        );
        assert!(matches!(
            reason(retired(Ok(Some((issue(Some("Red Hat Employee")), vec![]))))),
            Skip::Restricted(_)
        ));
    }

    #[test]
    fn a_visible_open_issue_not_told_yet_gets_the_comment() {
        let p = decide(Ok(Some((issue(None), vec![said("unrelated")]))), true);
        assert_eq!(
            p,
            Plan::Post {
                key: "RHEL-306261".into(),
                nvr: NVR.into(),
                body: "BODY".into(),
                closed: None,
            }
        );
        assert_eq!((p.key(), p.nvr()), ("RHEL-306261", NVR));
        assert!(p.suggested());
    }

    #[test]
    fn a_resolved_issue_is_planned_with_its_state_but_not_suggested() {
        let p = decide(Ok(Some((resolved("Closed", "Won't Do"), vec![]))), true);
        assert!(
            matches!(&p, Plan::Post { closed: Some(s), .. } if s == "Closed (Won't Do)"),
            "{p:?}"
        );
        assert!(!p.suggested());
        assert!(
            p.describe("x")
                .starts_with("Comment on RHEL-306261 (https://redhat.atlassian.net/browse/RHEL-306261), though it is Closed (Won't Do):\n"),
            "{}",
            p.describe("x")
        );
        // Nor is a skip.
        assert!(!decide(Ok(None), true).suggested());
    }

    #[test]
    fn a_restricted_issue_is_left_alone_before_anything_else() {
        let found = Ok(Some((
            issue(Some("Embargoed Security Issue")),
            vec![said(NVR)],
        )));
        assert_eq!(
            reason(decide(found, false)),
            Skip::Restricted("Embargoed Security Issue".into())
        );
    }

    #[test]
    fn a_build_already_named_is_not_announced_again() {
        let found = Ok(Some((
            issue(None),
            vec![said(&format!("Fixed in {NVR}, see ..."))],
        )));
        assert_eq!(
            reason(decide(found, true)),
            Skip::Mentioned { by: None, on: None }
        );
        // Who said it, and when, as far as Jira says.
        let theirs: Comment = serde_json::from_value(serde_json::json!({
            "id": "2", "body": format!("Shipped as {NVR}"),
            "author": {"displayName": "Davide Cavalca"},
            "created": "2026-11-13T22:58:00.000+0000",
        }))
        .unwrap();
        let p = decide(Ok(Some((issue(None), vec![theirs]))), true);
        assert_eq!(
            p.reason().as_deref(),
            Some("Davide Cavalca's comment of 2026-11-13 already names it")
        );
        assert_eq!(
            p.describe("x"),
            format!(
                "No comment on RHEL-306261: Davide Cavalca's comment of 2026-11-13 already \
                 names {NVR}.\n"
            )
        );
    }

    #[test]
    fn without_a_token_or_the_issue_nothing_is_posted() {
        assert_eq!(
            reason(decide(Ok(Some((issue(None), vec![]))), false)),
            Skip::NoToken
        );
        assert_eq!(reason(decide(Ok(None), true)), Skip::NotVisible);
        // Hidden from an anonymous reader: the token is what is missing.
        assert_eq!(reason(decide(Ok(None), false)), Skip::NoToken);
        assert_eq!(
            reason(decide(Err("timed out".into()), true)),
            Skip::Lookup("timed out".into())
        );
    }

    #[test]
    fn a_build_is_named_as_a_whole_and_through_escapes() {
        assert!(mentions(&format!("Fixed in {NVR}."), NVR));
        assert!(mentions(NVR, NVR));
        assert!(mentions(&format!("({NVR}) works"), NVR));
        assert!(mentions(
            "Fixed in rsync-3.5.0-2\\~proposed.el10, thanks",
            NVR
        ));
        assert!(!mentions(&format!("{NVR}_1 is broken"), NVR));
        assert!(!mentions(&format!("{NVR}.1 is broken"), NVR));
        assert!(!mentions(&format!("x{NVR}"), NVR));
        assert!(!mentions("rsync-3.5.0-1~proposed.el10", NVR));
    }

    #[test]
    fn a_plan_describes_itself() {
        let post = Plan::Post {
            key: "RHEL-1".into(),
            nvr: NVR.into(),
            body: "Line one.\n\nLine two.\n".into(),
            closed: None,
        };
        assert_eq!(
            post.describe("cbspkg"),
            "Comment on RHEL-1 (https://redhat.atlassian.net/browse/RHEL-1):\n    Line one.\n\n    Line two.\n"
        );
        let skip = |reason| Plan::Skip {
            key: "RHEL-1".into(),
            nvr: NVR.into(),
            reason,
        };
        assert_eq!(
            skip(Skip::Restricted("Red Hat Employee".into())).describe("cbspkg"),
            "No comment on RHEL-1: it is restricted (Red Hat Employee).\n"
        );
        assert_eq!(
            skip(Skip::Mentioned { by: None, on: None }).describe("cbspkg"),
            format!("No comment on RHEL-1: a comment there already names {NVR}.\n")
        );
        assert!(
            skip(Skip::NoToken)
                .describe("cpu-sig-tracker config")
                .contains("(`cpu-sig-tracker config` sets the one the sandogasa tools share)")
        );
        assert!(
            skip(Skip::NotVisible)
                .describe("x")
                .contains("no such issue")
        );
        assert!(
            skip(Skip::Lookup("503".into()))
                .describe("x")
                .contains("could not be read: 503")
        );
        let reasons: Vec<Option<String>> = [
            skip(Skip::Restricted("Red Hat Employee".into())),
            skip(Skip::Mentioned { by: None, on: None }),
            skip(Skip::Mentioned {
                by: Some("A".into()),
                on: None,
            }),
            skip(Skip::Mentioned {
                by: None,
                on: Some("2026-11-13".into()),
            }),
            skip(Skip::NotVisible),
            skip(Skip::NoToken),
            skip(Skip::Lookup("503".into())),
            post,
        ]
        .iter()
        .map(Plan::reason)
        .collect();
        assert_eq!(
            reasons,
            [
                Some("restricted: Red Hat Employee".to_string()),
                Some("a comment there already names it".to_string()),
                Some("a comment by A already names it".to_string()),
                Some("a comment of 2026-11-13 already names it".to_string()),
                Some("not visible to this account".to_string()),
                Some("no Jira token".to_string()),
                Some("could not be read: 503".to_string()),
                None,
            ]
        );
    }

    #[tokio::test]
    async fn the_issue_and_its_comments_are_read_and_the_comment_posted() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-306261"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "RHEL-306261",
                "fields": {"summary": "s", "status": {"name": "New"}},
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-306261/comment"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "startAt": 0, "maxResults": 50, "total": 1,
                "comments": [{"id": "9", "body": "earlier"}],
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue/RHEL-306261/comment"))
            .and(body_json(serde_json::json!({"body": "BODY"})))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"id": "10"})))
            .expect(1)
            .mount(&server)
            .await;
        let client = JiraClient::new(&server.uri());
        let found = look_up(&client, "RHEL-306261").await;
        let p = plan("RHEL-306261", NVR, "BODY".into(), found, true);
        assert!(matches!(p, Plan::Post { .. }));
        post(&client, &p).await.unwrap();
        // A skip posts nothing (the mock above expects one post only).
        let skip = Plan::Skip {
            key: "RHEL-306261".into(),
            nvr: NVR.into(),
            reason: Skip::Mentioned { by: None, on: None },
        };
        post(&client, &skip).await.unwrap();
    }

    #[tokio::test]
    async fn an_issue_jira_does_not_show_is_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-9"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let client = JiraClient::new(&server.uri());
        assert!(look_up(&client, "RHEL-9").await.unwrap().is_none());
    }
}
