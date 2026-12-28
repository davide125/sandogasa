// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The merge request that replaces one closed without merging.
//!
//! A stock maintainer who takes a change another way closes the SIG's
//! merge request with a comment linking their own: git!32 (2.52.1) was
//! closed on c10s with a link to git!54, a rebase to 2.56.1. The rebase
//! names no CVE and none of the RHEL issues git!32 does, so searching
//! stock's history for the change cannot find it, and only the comment
//! connects the two.
//!
//! The link is a person's statement, not proof that the change is in:
//! `timeline` dates the stock fix by it and says so, while the commands
//! that act on a change being in stock show it and leave the decision
//! to a person.

use chrono::{DateTime, Duration, FixedOffset};

use crate::gitlab::{Client, MergeRequest, Note, parse_mr_url};

/// Starts the marker in every comment this tool posts.
const OUR_MARKER: &str = "<!-- cpu-sig-tracker:";

/// How far from the closing a comment still counts as made at closing:
/// it is written before or after the button is pressed.
const AT_CLOSING: Duration = Duration::days(1);

/// A merge request linked when another was closed.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LinkedMr {
    pub iid: u64,
    /// Its short name, `git!54`.
    pub reference: String,
    pub url: String,
    pub title: String,
    pub state: String,
    /// RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<String>,
}

impl LinkedMr {
    /// `git!54 ("Update to 2.56.1", merged on 2026-12-16)`.
    fn describe(&self) -> String {
        let state = match (self.state.as_str(), &self.merged_at) {
            ("merged", Some(at)) => format!("merged on {}", at.get(..10).unwrap_or(at)),
            ("opened", _) => "still open".to_string(),
            (other, _) => other.to_string(),
        };
        format!("{} (\"{}\", {state})", self.reference, self.title.trim())
    }
}

/// What was linked when a merge request was closed; empty when it was
/// not closed, or nothing was.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Replacing {
    /// The closed merge request's short name, `git!32`, and when it was
    /// opened (RFC 3339).
    pub closed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<String>,
    pub linked: Vec<LinkedMr>,
}

impl Replacing {
    pub fn is_empty(&self) -> bool {
        self.linked.is_empty()
    }

    /// The replacement, when it merged and is the only one linked: of
    /// several, none is chosen, and one merged before the closed one was
    /// opened is linked for another reason.
    pub fn merged(&self) -> Option<&LinkedMr> {
        let earlier = |m: &LinkedMr| match (time(&m.merged_at), time(&self.opened_at)) {
            (Some(merged), Some(opened)) => merged < opened,
            _ => false,
        };
        match self.linked.as_slice() {
            [only] if only.state == "merged" && !earlier(only) => Some(only),
            _ => None,
        }
    }

    /// What was linked, in words; `None` when nothing was.
    pub fn describe(&self) -> Option<String> {
        match self.linked.as_slice() {
            [] => None,
            [only] => Some(format!(
                "{}, linked when {} was closed",
                only.describe(),
                self.closed
            )),
            several => Some(format!(
                "several merge requests were linked when {} was closed, and none is taken as \
                 its replacement: {}",
                self.closed,
                several
                    .iter()
                    .map(LinkedMr::describe)
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
        }
    }
}

/// The merge requests linked when `mr` of `project` was closed, in the
/// same project and for the same branch. `notes` are its comments when
/// the caller has them already. A lookup that fails counts as nothing
/// linked, with a warning: GitLab shows comments only with a token, so
/// it can fail where reading the merge request did not.
pub fn find(
    client: &Client,
    project: &str,
    mr: &MergeRequest,
    notes: Option<&[Note]>,
) -> Replacing {
    if mr.state != "closed" {
        return Replacing::default();
    }
    match look_up(client, project, mr, notes) {
        Ok(found) => found,
        Err(e) => {
            eprintln!(
                "warning: cannot tell whether another merge request replaced {} (reading \
                 its comments needs a GitLab token): {e}",
                mr.web_url
            );
            Replacing::default()
        }
    }
}

fn look_up(
    client: &Client,
    project: &str,
    mr: &MergeRequest,
    notes: Option<&[Note]>,
) -> Result<Replacing, Box<dyn std::error::Error>> {
    let fetched;
    let notes = match notes {
        Some(n) => n,
        None => {
            fetched = client.merge_request_notes(mr.iid)?;
            &fetched
        }
    };
    let iids = linked_at_closing(notes, mr, project);
    let mut linked: Vec<LinkedMr> = client
        .merge_requests(&iids)?
        .into_iter()
        .filter(|m| m.target_branch == mr.target_branch)
        .map(|m| LinkedMr {
            iid: m.iid,
            reference: reference(project, m.iid),
            url: m.web_url,
            title: m.title,
            state: m.state,
            merged_at: m.merged_at,
        })
        .collect();
    linked.sort_by_key(|m| m.iid);
    Ok(Replacing {
        closed: reference(project, mr.iid),
        opened_at: mr.created_at.clone(),
        linked,
    })
}

/// `git!54`: the project's own name and the merge request's number.
fn reference(project: &str, iid: u64) -> String {
    format!("{}!{iid}", own_name(project))
}

fn own_name(project: &str) -> &str {
    project.rsplit('/').next().unwrap_or(project)
}

fn time(rfc3339: &Option<String>) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(rfc3339.as_deref()?).ok()
}

/// The other merge requests of `project` that people linked in the
/// comments made when `mr` was closed, ours left out.
fn linked_at_closing(notes: &[Note], mr: &MergeRequest, project: &str) -> Vec<u64> {
    let Some(closed) = time(&mr.closed_at) else {
        return Vec::new();
    };
    let mut iids: Vec<u64> = notes
        .iter()
        .filter(|n| !n.system && !n.body.contains(OUR_MARKER))
        .filter(|n| time(&n.created_at).is_some_and(|at| (at - closed).abs() <= AT_CLOSING))
        .flat_map(|n| linked_iids(&n.body, &mr.web_url, project))
        .filter(|iid| *iid != mr.iid)
        .collect();
    iids.sort_unstable();
    iids.dedup();
    iids
}

/// The merge requests of `project` that `text` links: by full URL on
/// `mr_url`'s host, or as `!54`, `git!54` or `<project>!54`.
fn linked_iids(text: &str, mr_url: &str, project: &str) -> Vec<u64> {
    let host = parse_mr_url(mr_url).ok().map(|(base, _, _)| base);
    let mut iids = Vec::new();
    // Markdown's and prose's delimiters; a reference has none of them.
    for word in text.split(|c: char| c.is_whitespace() || "()[]<>\"'`,;*|~".contains(c)) {
        // Emphasis, or a label such as `Superseded-by:`, may lead.
        if let Some(at) = word.find("https://").or_else(|| word.find("http://")) {
            let word = &word[at..];
            // A page of the MR (`/diffs`) or the sentence's full stop
            // may follow the number.
            let Some((head, tail)) = word.split_once("/-/merge_requests/") else {
                continue;
            };
            if let Some(iid) = leading_number(tail)
                && let Ok((base, linked, iid)) =
                    parse_mr_url(&format!("{head}/-/merge_requests/{iid}"))
                && Some(&base) == host.as_ref()
                && linked == project
            {
                iids.push(iid);
            }
        } else if let Some((named, tail)) = word.split_once('!')
            && let named = named.rsplit(':').next().unwrap_or(named)
            && let named = named.trim_start_matches('_')
            && (named.is_empty() || named == project || named == own_name(project))
            && let Some(iid) = leading_number(tail)
        {
            iids.push(iid);
        }
    }
    iids
}

/// The number `s` starts with, unless letters run on from it.
fn leading_number(s: &str) -> Option<u64> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if s[end..].starts_with(char::is_alphanumeric) {
        return None;
    }
    s[..end].parse().ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const PROJECT: &str = "redhat/centos-stream/rpms/git";

    /// git!32 of c10s, closed on 2026-12-10.
    pub(crate) fn git_32() -> serde_json::Value {
        serde_json::json!({
            "iid": 32, "title": "Update git to 2.52.1", "state": "closed",
            "web_url": "https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/32",
            "source_branch": "c10s-2.52.1", "target_branch": "c10s",
            "created_at": "2026-11-13T10:00:00Z", "closed_at": "2026-12-10T16:34:55.000Z"
        })
    }

    /// The comment it was closed with.
    pub(crate) fn closing_note() -> serde_json::Value {
        serde_json::json!({
            "id": 1, "created_at": "2026-12-10T16:34:20.000Z", "system": false,
            "author": {"username": "lzaoral", "name": ""},
            "body": "The CVE remediation is going to be handled in \
                     https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54 \
                     through a rebase to 2.56.1."
        })
    }

    pub(crate) fn git_54(state: &str, branch: &str) -> serde_json::Value {
        serde_json::json!({
            "iid": 54, "title": "Update to 2.56.1", "state": state,
            "web_url": "https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54",
            "source_branch": "c10s-2.56.1", "target_branch": branch,
            "merged_at": (state == "merged").then_some("2026-12-16T15:13:44.000Z")
        })
    }

    fn mr(v: serde_json::Value) -> MergeRequest {
        serde_json::from_value(v).unwrap()
    }

    fn note(body: &str, at: &str, system: bool) -> Note {
        serde_json::from_value(serde_json::json!({
            "id": 1, "body": body, "created_at": at, "system": system
        }))
        .unwrap()
    }

    fn linked(iid: u64, state: &str) -> LinkedMr {
        LinkedMr {
            iid,
            reference: format!("git!{iid}"),
            url: String::new(),
            title: "Update to 2.56.1".into(),
            state: state.into(),
            merged_at: (state == "merged").then(|| "2026-12-16T15:13:44.000Z".into()),
        }
    }

    #[test]
    fn a_comment_links_merge_requests_of_its_own_project() {
        let url = "https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/32";
        let of = |text: &str| linked_iids(text, url, PROJECT);
        for text in [
            "see https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54.",
            "[this](https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54/diffs#x)",
            "superseded by !54.",
            "superseded by (!54)",
            "superseded by git!54",
            "superseded by redhat/centos-stream/rpms/git!54",
            "superseded by **!54**",
            "superseded by _git!54_",
            "Superseded-by:!54",
            "**https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54**",
            "by:https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/54",
        ] {
            assert_eq!(of(text), [54], "{text}");
        }
        for text in [
            "https://gitlab.com/redhat/centos-stream/rpms/perl-Git/-/merge_requests/54",
            "https://example.com/redhat/centos-stream/rpms/git/-/merge_requests/54",
            "https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/",
            "https://gitlab.com/redhat/centos-stream/rpms/git/-/issues/54",
            "curl!54",
            "!54bit, !important, thanks!",
        ] {
            assert!(of(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn only_what_people_wrote_at_closing_counts() {
        let closed = mr(git_32());
        let of = |notes: &[Note]| linked_at_closing(notes, &closed, PROJECT);
        let at = "2026-12-10T16:34:20Z";
        assert_eq!(of(&[note("use !54, not !32", at, false)]), [54]);
        // Twice is once, and a comment the next morning still counts.
        assert_eq!(
            of(&[
                note("see !54", at, false),
                note("!54 and !60", "2026-12-11T09:00:00Z", false)
            ]),
            [54, 60]
        );
        // Weeks earlier, GitLab's own, and ours.
        assert!(of(&[note("see !54", "2026-11-20T09:00:00Z", false)]).is_empty());
        assert!(of(&[note("mentioned in !54", at, true)]).is_empty());
        assert!(of(&[note("see !54\n\n<!-- cpu-sig-tracker: ping -->", at, false)]).is_empty());
        // No closing date to compare with.
        let mut undated = mr(git_32());
        undated.closed_at = None;
        assert!(linked_at_closing(&[note("!54", at, false)], &undated, PROJECT).is_empty());
    }

    #[test]
    fn one_merged_link_is_the_replacement_and_several_are_only_listed() {
        let of = |linked: Vec<LinkedMr>| Replacing {
            closed: "git!32".into(),
            opened_at: Some("2026-11-13T10:00:00Z".into()),
            linked,
        };
        let one = of(vec![linked(54, "merged")]);
        assert_eq!(one.merged().map(|m| m.iid), Some(54));
        assert_eq!(
            one.describe().unwrap(),
            "git!54 (\"Update to 2.56.1\", merged on 2026-12-16), linked when git!32 was closed"
        );
        // Merged before git!32 was opened, so it can't replace it.
        let mut earlier = linked(10, "merged");
        earlier.merged_at = Some("2025-11-01T10:00:00Z".into());
        let earlier = of(vec![earlier]);
        assert_eq!(earlier.merged(), None);
        assert!(earlier.describe().unwrap().contains("git!10"));
        let open = of(vec![linked(54, "opened")]);
        assert_eq!(open.merged(), None);
        assert!(open.describe().unwrap().contains("still open"));
        let several = of(vec![linked(54, "merged"), linked(60, "closed")]);
        assert_eq!(several.merged(), None);
        let text = several.describe().unwrap();
        assert!(
            text.contains("none is taken") && text.contains("git!54") && text.contains("git!60"),
            "{text}"
        );
        assert_eq!(Replacing::default().describe(), None);
        assert!(Replacing::default().is_empty());
    }

    #[test]
    fn a_replacement_is_read_from_gitlab_for_a_closed_mr_only() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let mrs = "/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2Fgit/merge_requests";
        rt.block_on(async {
            Mock::given(method("GET"))
                .and(path(format!("{mrs}/32/notes")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!([closing_note()])),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(mrs))
                .and(query_param("iids[]", "54"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!([git_54("merged", "c10s")])),
                )
                .mount(&server)
                .await;
        });
        let client = Client::new(&server.uri(), PROJECT, "test-token").unwrap();
        let closed = mr(git_32());
        let found = find(&client, PROJECT, &closed, None);
        assert_eq!(found.closed, "git!32");
        assert_eq!(found.merged().map(|m| m.reference.as_str()), Some("git!54"));
        // For another branch, it is no replacement.
        let mut c9s = mr(git_32());
        c9s.target_branch = "c9s".into();
        assert!(find(&client, PROJECT, &c9s, None).is_empty());
        // An open MR is not asked about, and a failed lookup is nothing.
        let mut open = mr(git_32());
        open.state = "opened".into();
        assert!(find(&client, PROJECT, &open, None).is_empty());
        let mut unknown = closed;
        unknown.iid = 33;
        assert!(find(&client, PROJECT, &unknown, None).is_empty());
    }
}
