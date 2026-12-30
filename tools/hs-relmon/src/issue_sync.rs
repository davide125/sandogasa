// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Keeping a package's `rfe::new-version` issue in step with a check.
//!
//! What to change is worked out first ([`plan`]), reading only, so it
//! can be shown ([`render`]) and asked about before [`write`] makes it.

use sandogasa_cli::line_diff;

use crate::check_latest::{self, CheckResult, IssueRef};
use crate::gitlab::{Client, Issue, IssueUpdate};

/// The label of the issues that track a new version.
pub const LABEL: &str = "rfe::new-version";

const IN_PROGRESS: &str = "In progress";

type Error = Box<dyn std::error::Error>;

/// What happens to the issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Create,
    Update,
    Reopen,
    Close,
}

/// An issue as it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Current {
    pub iid: u64,
    pub url: String,
    pub title: String,
    pub description: String,
    /// `opened` or `closed`.
    pub state: String,
    /// The work-item status (`To do`), else the state.
    pub status: String,
}

impl Current {
    fn new(issue: &Issue, status: Option<String>) -> Self {
        Self {
            iid: issue.iid,
            url: issue.web_url.clone(),
            title: issue.title.clone(),
            description: issue.description.clone().unwrap_or_default(),
            state: issue.state.clone(),
            status: status.unwrap_or_else(|| issue.state.clone()),
        }
    }

    fn is_open(&self) -> bool {
        self.state == "opened"
    }
}

/// One package's change to its issue. A field that is `None` stays as
/// it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub package: String,
    pub project_url: String,
    pub kind: Kind,
    /// The issue changed; `None` for a new one.
    pub current: Option<Current>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub comment: Option<String>,
    pub status: Option<&'static str>,
}

/// Which issues a run is about: the ones with this status and this
/// assignee, all of them when neither is given.
#[derive(Debug, Clone, Copy, Default)]
pub struct Filter<'a> {
    pub status: Option<&'a str>,
    pub assignee: Option<&'a str>,
}

impl Filter<'_> {
    pub fn is_set(&self) -> bool {
        self.status.is_some() || self.assignee.is_some()
    }

    fn matches(&self, issue: &IssueRef) -> bool {
        check_latest::matches_filter(&issue.status, &issue.assignees, self.status, self.assignee)
    }
}

/// What a package's builds lack of their branches, as an issue's line:
/// `Some(None)` when nothing, `None` when it cannot be told.
pub type NotBuilt = Option<Option<String>>;

/// The issue a package is listed by: its open one, else the newest, as
/// GitLab lists them newest first.
pub fn newest(issues: &[Issue]) -> Option<&Issue> {
    issues
        .iter()
        .find(|i| i.state == "opened")
        .or(issues.first())
}

/// Work out what `result` changes in its package's issue in
/// `project_url`, which `client` reads, and set `result.issue` to the
/// issue as it is now. Writes nothing.
///
/// An outdated package gets an open issue: the one it has, else a closed
/// one asking for the same version, else a new one. One with a build in
/// testing has its issue set to In progress, and one released
/// everywhere has it closed, unless its title asks for a newer version.
/// A closed issue is otherwise left alone, and so is one `filter` does
/// not match; with a filter, no new issue is filed. `not_built` is called when the description is written.
pub fn plan(
    client: &Client,
    project_url: &str,
    result: &mut CheckResult,
    filter: &Filter,
    not_built: impl FnOnce(&mut CheckResult) -> NotBuilt,
) -> Result<Option<Change>, Error> {
    let title = match result.is_outdated() {
        true => Some(format!(
            "{}-{} is available",
            result.package,
            result
                .ref_version()
                .ok_or("no reference version available")?
        )),
        false => None,
    };
    let issues = client.list_issues(LABEL, None)?;
    let read = |issue: &Issue| -> Result<IssueRef, Error> {
        let status = client.get_work_item_status(issue.iid)?;
        Ok(IssueRef::from_gitlab_issue(issue, status))
    };
    let shown = newest(&issues);
    let target = match &title {
        // A closed issue asking for another version is that version's.
        Some(title) => shown
            .filter(|i| i.state == "opened")
            .or_else(|| issues.iter().find(|i| i.title == *title)),
        None => shown,
    };
    if filter.is_set() {
        // The filter is about the issue that would change. A package
        // without one is listed by its newest, and none is filed: a new
        // issue is not among those asked for.
        result.issue = target.or(shown).map(read).transpose()?;
        let matches = result.issue.as_ref().is_some_and(|i| filter.matches(i));
        if target.is_none() || !matches {
            return Ok(None);
        }
    } else {
        result.issue = target.map(read).transpose()?;
    }
    let current = target.map(|i| {
        let status = result.issue.as_ref().map(|r| r.status.clone());
        Current::new(i, status)
    });
    let open = current.as_ref().is_some_and(Current::is_open);
    let not_built = if title.is_some() || (open && result.is_released()) {
        not_built(result)
    } else {
        None
    };
    if let Some(current) = current.as_ref().filter(|_| open && result.is_released())
        && let Some(why) = result.short_of_request(&current.title)
    {
        eprintln!("{}: {} stays open: {why}", result.package, current.url);
    }
    Ok(change(result, project_url, title, current, &not_built))
}

/// [`plan`]'s decision, from what was read.
fn change(
    result: &CheckResult,
    project_url: &str,
    title: Option<String>,
    current: Option<Current>,
    not_built: &NotBuilt,
) -> Option<Change> {
    let describe = |existing: Option<&str>| {
        issue_description(&issue_table(result), not_built, existing, kept_rows(result))
    };
    let testing = result.is_in_testing().then_some(IN_PROGRESS);
    let mut change = Change {
        package: result.package.clone(),
        project_url: project_url.to_string(),
        kind: Kind::Update,
        current: None,
        title: None,
        description: None,
        comment: None,
        status: None,
    };
    let Some(current) = current else {
        // Nothing to track for a package that is up to date.
        change.title = Some(title?);
        change.kind = Kind::Create;
        change.description = Some(describe(None));
        change.status = testing;
        return Some(change);
    };
    let outdated = title.is_some();
    if !current.is_open() && !outdated {
        return None;
    }
    if outdated || result.is_released() {
        change.description =
            Some(describe(Some(&current.description))).filter(|d| !same(d, &current.description));
    }
    change.title = title.filter(|t| *t != current.title);
    if !current.is_open() {
        change.kind = Kind::Reopen;
        change.status = testing;
    } else if result.is_released() && result.short_of_request(&current.title).is_none() {
        change.kind = Kind::Close;
        change.comment = Some(result.close_comment());
    } else {
        change.status = testing.filter(|s| *s != current.status);
    }
    if change.kind == Kind::Update
        && change.title.is_none()
        && change.description.is_none()
        && change.status.is_none()
    {
        return None;
    }
    change.current = Some(current);
    Some(change)
}

/// `change` in full: what it does to which issue, then each field, the
/// description as a diff.
pub fn render(change: &Change) -> String {
    let package = &change.package;
    let Some(current) = &change.current else {
        let mut out = format!("{package}: file an issue in {}\n", change.project_url);
        out.push_str(&format!(
            "  title: {}\n",
            change.title.as_deref().unwrap_or("")
        ));
        out.push_str(&format!("  label: {LABEL}\n"));
        if let Some(status) = change.status {
            out.push_str(&format!("  status: {status}\n"));
        }
        out.push_str("  description:\n");
        out.push_str(&indent(change.description.as_deref().unwrap_or("")));
        return out;
    };
    let verb = match change.kind {
        Kind::Create | Kind::Update => "update",
        Kind::Reopen => "reopen",
        Kind::Close => "close",
    };
    let mut out = format!("{package}: {verb} {}\n", current.url);
    if let Some(title) = &change.title {
        out.push_str(&format!("  title: {} -> {title}\n", current.title));
    }
    if change.kind == Kind::Reopen {
        out.push_str("  label added: reopened\n");
    }
    if let Some(status) = change.status {
        out.push_str(&format!("  status: {} -> {status}\n", current.status));
    }
    if let Some(comment) = &change.comment {
        out.push_str("  comment:\n");
        out.push_str(&indent(comment));
    }
    if let Some(description) = &change.description {
        out.push_str("  description:\n");
        out.push_str(&indent(&line_diff(&current.description, description)));
    }
    out
}

/// What [`write`] did.
#[derive(Debug)]
pub struct Written {
    /// The issue as it is afterwards.
    pub issue: IssueRef,
    /// What went wrong after the issue itself was written: a closing
    /// comment or a status that could not be set.
    pub problems: Vec<String>,
}

/// Make `change`. Refused when the issue is no longer as [`plan`] read
/// it, since what was shown is then not what would be written.
pub fn write(client: &Client, change: &Change) -> Result<Written, Error> {
    let issue = match &change.current {
        None => create(client, change)?,
        Some(current) => edit(client, change, current)?,
    };
    let mut problems = Vec::new();
    // After the close, so that one that fails leaves no comment behind
    // for the next run to repeat.
    if let Some(comment) = &change.comment
        && let Err(e) = client.add_note(issue.iid, comment)
    {
        problems.push(format!("{}: adding the comment: {e}", issue.web_url));
    }
    let mut status = (change.kind == Kind::Close).then(|| "closed".to_string());
    if let Some(new) = change.status {
        match client.set_work_item_status(issue.iid, new) {
            Ok(()) => {
                eprintln!("Set issue #{} to {new}: {}", issue.iid, issue.web_url);
                status = Some(new.to_string());
            }
            Err(e) => problems.push(format!("{}: setting the status: {e}", issue.web_url)),
        }
    }
    if status.is_none() {
        match client.get_work_item_status(issue.iid) {
            Ok(read) => status = read,
            Err(e) => eprintln!("warning: {}: reading its status: {e}", issue.web_url),
        }
    }
    Ok(Written {
        issue: IssueRef::from_gitlab_issue(&issue, status),
        problems,
    })
}

fn create(client: &Client, change: &Change) -> Result<Issue, Error> {
    if let Some(issue) = client.list_issues(LABEL, Some("opened"))?.first() {
        return Err(format!("{} was filed since the check; run it again", issue.web_url).into());
    }
    let title = change.title.as_deref().ok_or("a new issue needs a title")?;
    let issue = client.create_issue(title, change.description.as_deref(), Some(LABEL))?;
    eprintln!("Created issue #{}: {}", issue.iid, issue.web_url);
    Ok(issue)
}

fn edit(client: &Client, change: &Change, current: &Current) -> Result<Issue, Error> {
    let now = client.issue(current.iid)?;
    let mut changed = now.title != current.title
        || now.state != current.state
        || now.description.as_deref().unwrap_or("") != current.description;
    // The status is read only when it would be replaced.
    if !changed && change.status.is_some() {
        let status = client.get_work_item_status(current.iid)?;
        changed = status.is_some_and(|s| s != current.status);
    }
    if changed {
        return Err(format!("{} was changed since the check; run it again", current.url).into());
    }
    let (state_event, done) = match change.kind {
        Kind::Reopen => (Some("reopen"), "Reopened"),
        Kind::Close => (Some("close"), "Closed"),
        Kind::Create | Kind::Update => (None, "Updated"),
    };
    if state_event.is_none() && change.title.is_none() && change.description.is_none() {
        return Ok(now);
    }
    let updates = IssueUpdate {
        title: change.title.clone(),
        description: change.description.clone(),
        add_labels: (change.kind == Kind::Reopen).then(|| "reopened".to_string()),
        state_event: state_event.map(String::from),
        ..Default::default()
    };
    let issue = client.edit_issue(current.iid, &updates)?;
    eprintln!("{done} issue #{}: {}", issue.iid, issue.web_url);
    Ok(issue)
}

/// `result`'s table as it goes in an issue description.
fn issue_table(result: &CheckResult) -> String {
    format!("```\n{}```", check_latest::format_table(result))
}

/// The rows an issue keeps from its current table when this run could
/// not read them: the ones Repology was asked for, when it refused
/// this network. A row fedrq read stays as fedrq read it, absent
/// included.
fn kept_rows(result: &CheckResult) -> &[&'static str] {
    if result.repology_refused {
        &result.repology_rows
    } else {
        &[]
    }
}

/// `table` as an issue's description, with the not-built line
/// `not_built` gives, or for `None` (not told) the one `existing`
/// (the issue's current description) has.
///
/// The rows in `keep` that `table` lacks are taken from `existing`
/// ([`sandogasa_cbs::issue_table::carry_rows`]): a run Repology refused
/// keeps the issue's upstream row rather than dropping it.
fn issue_description(
    table: &str,
    not_built: &NotBuilt,
    existing: Option<&str>,
    keep: &[&str],
) -> String {
    let table = match existing {
        Some(e) if !keep.is_empty() => sandogasa_cbs::issue_table::carry_rows(table, e, keep),
        _ => table.to_string(),
    };
    let table = table.as_str();
    let line = match not_built {
        Some(line) => line.clone(),
        None => existing.and_then(|d| {
            d.lines()
                .find(|l| l.trim_start().starts_with(sandogasa_cbs::unbuilt::LINE))
                .map(|l| l.trim().to_string())
        }),
    };
    sandogasa_cbs::unbuilt::with_body_line(table, line.as_deref())
}

/// Whether two texts read the same, whatever ends their lines: a diff
/// could not show the difference.
fn same(a: &str, b: &str) -> bool {
    a.lines().eq(b.lines())
}

/// `text` with every line set in, for a preview.
fn indent(text: &str) -> String {
    text.lines()
        .map(|l| format!("    {l}").trim_end().to_string() + "\n")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::{Matcher, Server, ServerGuard};
    use serde_json::json;

    const PROJECT: &str = "/api/v4/projects/sig%2Ffoo";

    fn current(title: &str, state: &str, status: &str) -> Current {
        Current {
            iid: 5,
            url: "https://gitlab.example/sig/foo/-/issues/5".into(),
            title: title.into(),
            description: "old table".into(),
            state: state.into(),
            status: status.into(),
        }
    }

    /// The change for a check with these versions, tracked against 2.0,
    /// of an issue as `current` has it.
    fn changed(
        release: Option<&str>,
        testing: Option<&str>,
        current: Option<Current>,
    ) -> Option<Change> {
        let result = CheckResult::for_test("foo", "2.0", release, testing);
        let title = result
            .is_outdated()
            .then(|| "foo-2.0 is available".to_string());
        change(
            &result,
            "https://gitlab.example/sig/foo",
            title,
            current,
            &None,
        )
    }

    #[test]
    fn an_outdated_package_gets_an_issue() {
        let new = changed(Some("1.0"), None, None).unwrap();
        assert_eq!(new.kind, Kind::Create);
        assert_eq!(new.title.as_deref(), Some("foo-2.0 is available"));
        assert_eq!(new.status, None);

        let old = current("foo-1.5 is available", "opened", "To do");
        let update = changed(Some("1.0"), None, Some(old)).unwrap();
        assert_eq!(update.kind, Kind::Update);
        assert_eq!(update.title.as_deref(), Some("foo-2.0 is available"));
        assert!(update.description.is_some() && update.comment.is_none());

        let closed = current("foo-2.0 is available", "closed", "Done");
        let reopen = changed(Some("1.0"), None, Some(closed)).unwrap();
        assert_eq!(reopen.kind, Kind::Reopen);
        assert_eq!(reopen.title, None);
    }

    #[test]
    fn an_issue_already_up_to_date_is_no_change() {
        let table = issue_table(&CheckResult::for_test("foo", "2.0", Some("1.0"), None));
        // Line endings no diff could show are no change either.
        for description in [table.clone(), table.replace('\n', "\r\n") + "\r\n"] {
            let mut same = current("foo-2.0 is available", "opened", "To do");
            same.description = description;
            assert_eq!(changed(Some("1.0"), None, Some(same)), None);
        }
        // Nor is a package that is up to date and has no issue.
        assert_eq!(changed(Some("2.0"), None, None), None);
    }

    #[test]
    fn a_build_in_testing_sets_the_status_once() {
        let title = "foo-2.0 is available";
        let todo = changed(None, Some("2.0"), Some(current(title, "opened", "To do"))).unwrap();
        assert_eq!(todo.kind, Kind::Update);
        assert_eq!(todo.status, Some("In progress"));
        assert!(todo.title.is_none() && todo.description.is_none());
        let set = current(title, "opened", "In progress");
        assert_eq!(changed(None, Some("2.0"), Some(set)), None);
    }

    #[test]
    fn a_released_package_has_its_issue_closed() {
        let open = current("foo-2.0 is available", "opened", "In progress");
        let close = changed(Some("2.0"), None, Some(open)).unwrap();
        assert_eq!(close.kind, Kind::Close);
        assert!(
            close
                .comment
                .unwrap()
                .starts_with("Released:\n- Hyperscale 9")
        );
        assert!(close.description.is_some());
        // One that asks for more stays open, its table brought up to date.
        let more = current("foo-3.0 is available", "opened", "To do");
        let kept = changed(Some("2.0"), None, Some(more)).unwrap();
        assert_eq!(kept.kind, Kind::Update);
        assert!(kept.comment.is_none() && kept.description.is_some());
        assert_eq!(kept.title, None);
    }

    /// A rebuild in testing after the release, with the issue closed:
    /// every run used to set it back to In progress.
    #[test]
    fn a_closed_issue_is_left_closed() {
        let closed = || Some(current("foo-2.0 is available", "closed", "Done"));
        assert_eq!(changed(Some("2.0"), None, closed()), None);
        assert_eq!(changed(Some("2.0"), Some("2.0"), closed()), None);
        assert_eq!(changed(None, Some("2.0"), closed()), None);
    }

    #[test]
    fn a_preview_shows_every_field() {
        let new = render(&changed(Some("1.0"), Some("2.0"), None).unwrap());
        assert!(
            new.starts_with(
                "foo: file an issue in https://gitlab.example/sig/foo\n  \
                 title: foo-2.0 is available\n  label: rfe::new-version\n  \
                 status: In progress\n  description:\n    ```\n"
            ),
            "{new}"
        );
        assert!(new.contains("foo-1.0-1.hs.el9"));

        let old = current("foo-1.5 is available", "opened", "To do");
        let update = render(&changed(Some("1.0"), Some("2.0"), Some(old)).unwrap());
        assert!(update.starts_with("foo: update https://gitlab.example/sig/foo/-/issues/5\n"));
        assert!(update.contains("  title: foo-1.5 is available -> foo-2.0 is available\n"));
        assert!(update.contains("  status: To do -> In progress\n"));
        assert!(
            update.contains("\n    - old table\n    + ```\n"),
            "{update}"
        );

        let closed = current("foo-2.0 is available", "closed", "Done");
        let reopen = render(&changed(Some("1.0"), None, Some(closed)).unwrap());
        assert!(reopen.contains("foo: reopen ") && reopen.contains("  label added: reopened\n"));

        let open = current("foo-2.0 is available", "opened", "In progress");
        let close = render(&changed(Some("2.0"), None, Some(open)).unwrap());
        assert!(close.contains("foo: close ") && close.contains("  comment:\n    Released:\n"));
    }

    // ---- against a mock GitLab ----

    fn client(server: &ServerGuard) -> Client {
        Client::new(&server.url(), "sig/foo", "token").unwrap()
    }

    fn issue_json(iid: u64, title: &str, state: &str) -> serde_json::Value {
        json!({
            "iid": iid, "title": title, "description": "old table", "state": state,
            "web_url": format!("https://gitlab.example/sig/foo/-/issues/{iid}"),
            "assignees": [{"username": "alice"}],
        })
    }

    fn listing(server: &mut ServerGuard, issues: serde_json::Value) -> mockito::Mock {
        server
            .mock("GET", format!("{PROJECT}/issues").as_str())
            .match_query(Matcher::Any)
            .with_body(issues.to_string())
            .create()
    }

    /// The GraphQL answers for reading and setting a status; the second
    /// mock is the mutation.
    fn statuses(server: &mut ServerGuard, status: &str) -> [mockito::Mock; 4] {
        let mut answer = |matching: &str, data: serde_json::Value| {
            server
                .mock("POST", "/api/graphql")
                .match_body(Matcher::Regex(matching.into()))
                .with_body(json!({ "data": data }).to_string())
                .create()
        };
        [
            answer(
                "widgets",
                json!({"project": {"workItems": {"nodes": [
                    {"widgets": [{"type": "STATUS", "status": {"name": status}}]}]}}}),
            ),
            answer("mutation", json!({"workItemUpdate": {"errors": []}})),
            answer(
                "nodes \\{ id \\}",
                json!({"project": {"workItems": {"nodes": [{"id": "gid://5"}]}}}),
            ),
            answer(
                "workItemTypes",
                json!({"project": {"workItemTypes": {"nodes": [{"widgetDefinitions": [
                    {"type": "STATUS", "allowedStatuses": [
                        {"id": "gid://s", "name": "In progress"}]}]}]}}}),
            ),
        ]
    }

    /// The issue after `change` was written without a problem.
    fn done(server: &ServerGuard, change: &Change) -> IssueRef {
        let written = write(&client(server), change).unwrap();
        assert_eq!(written.problems, [""; 0]);
        written.issue
    }

    fn planned(server: &ServerGuard, result: &mut CheckResult, filter: &Filter) -> Option<Change> {
        plan(&client(server), &server.url(), result, filter, |_| None).unwrap()
    }

    #[test]
    fn planning_reads_the_issue_and_writes_nothing() {
        let mut server = Server::new();
        // A newer closed issue does not hide the open one.
        let _list = listing(
            &mut server,
            json!([
                issue_json(6, "foo-1.9 is available", "closed"),
                issue_json(5, "foo-1.5 is available", "opened"),
            ]),
        );
        let [_status, mutation, ..] = statuses(&mut server, "To do");
        let puts = server.mock("PUT", Matcher::Any).expect(0).create();
        let mut result = CheckResult::for_test("foo", "2.0", Some("1.0"), Some("2.0"));
        let change = planned(&server, &mut result, &Filter::default()).unwrap();
        assert_eq!(change.current.unwrap().iid, 5);
        assert_eq!(change.status, Some("In progress"));
        assert_eq!(result.issue.unwrap().status, "To do");
        puts.assert();
        assert!(!mutation.matched());
    }

    #[test]
    fn an_issue_the_filter_leaves_out_is_not_changed() {
        let mut server = Server::new();
        let _list = listing(
            &mut server,
            json!([issue_json(5, "foo-2.0 is available", "opened")]),
        );
        let _graphql = statuses(&mut server, "To do");
        let mut filter = Filter {
            status: Some("Done"),
            assignee: None,
        };
        // Released: without the filter, its issue would be closed.
        let mut result = CheckResult::for_test("foo", "2.0", Some("2.0"), None);
        assert_eq!(planned(&server, &mut result, &filter), None);
        assert!(result.issue.is_some());
        filter.status = Some("To do");
        filter.assignee = Some("alice");
        let change = planned(&server, &mut result, &filter).unwrap();
        assert_eq!(change.kind, Kind::Close);
    }

    #[test]
    fn a_closed_issue_for_the_same_version_is_reopened() {
        let mut server = Server::new();
        let _list = listing(
            &mut server,
            json!([
                issue_json(6, "foo-1.9 is available", "closed"),
                issue_json(5, "foo-2.0 is available", "closed"),
            ]),
        );
        let _graphql = statuses(&mut server, "Done");
        let mut result = CheckResult::for_test("foo", "2.0", Some("1.0"), None);
        let change = planned(&server, &mut result, &Filter::default()).unwrap();
        assert_eq!(
            (change.kind, change.current.unwrap().iid),
            (Kind::Reopen, 5)
        );
        // Another version's closed issue is not this one's.
        let mut result = CheckResult::for_test("foo", "3.0", Some("1.0"), None);
        let change = planned(&server, &mut result, &Filter::default()).unwrap();
        assert_eq!(change.kind, Kind::Create);
        assert!(result.issue.is_none());
    }

    #[test]
    fn an_issue_is_closed_and_then_commented_on() {
        let mut server = Server::new();
        let open = current("foo-2.0 is available", "opened", "In progress");
        let change = changed(Some("2.0"), None, Some(open)).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, "foo-2.0 is available", "opened").to_string())
            .create();
        let note = server
            .mock("POST", format!("{PROJECT}/issues/5/notes").as_str())
            .match_body(Matcher::Regex("Released:".into()))
            .with_body("{}")
            .create();
        let put = server
            .mock("PUT", format!("{PROJECT}/issues/5").as_str())
            .match_body(Matcher::PartialJson(json!({"state_event": "close"})))
            .with_body(issue_json(5, "foo-2.0 is available", "closed").to_string())
            .create();
        let issue = done(&server, &change);
        note.assert();
        put.assert();
        assert_eq!(issue.status, "closed");
    }

    #[test]
    fn reopening_adds_the_label_and_sets_the_status() {
        let mut server = Server::new();
        let closed = current("foo-2.0 is available", "closed", "Done");
        let change = changed(Some("1.0"), Some("2.0"), Some(closed)).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, "foo-2.0 is available", "closed").to_string())
            .create();
        let put = server
            .mock("PUT", format!("{PROJECT}/issues/5").as_str())
            .match_body(Matcher::PartialJson(
                json!({"state_event": "reopen", "add_labels": "reopened"}),
            ))
            .with_body(issue_json(5, "foo-2.0 is available", "opened").to_string())
            .create();
        let [_status, mutation, ..] = statuses(&mut server, "Done");
        let issue = done(&server, &change);
        put.assert();
        mutation.assert();
        assert_eq!(issue.status, "In progress");
    }

    #[test]
    fn a_new_issue_is_filed_unless_one_was_meanwhile() {
        let mut server = Server::new();
        let change = changed(Some("1.0"), None, None).unwrap();
        let empty = listing(&mut server, json!([]));
        let post = server
            .mock("POST", format!("{PROJECT}/issues").as_str())
            .match_body(Matcher::Regex("rfe::new-version".into()))
            .with_body(issue_json(7, "foo-2.0 is available", "opened").to_string())
            .expect(1)
            .create();
        let _graphql = statuses(&mut server, "To do");
        let issue = done(&server, &change);
        assert_eq!((issue.iid, issue.status.as_str()), (7, "To do"));
        empty.remove();
        let _filed = listing(
            &mut server,
            json!([issue_json(7, "foo-2.0 is available", "opened")]),
        );
        let err = write(&client(&server), &change).unwrap_err().to_string();
        assert!(err.contains("issues/7 was filed since the check"), "{err}");
        post.assert();
    }

    /// Only the closed issue for the version wanted could change, and it
    /// is not the one the filter matches.
    #[test]
    fn a_filter_is_about_the_issue_that_would_change() {
        let mut server = Server::new();
        let mut theirs = issue_json(5, "foo-2.0 is available", "closed");
        theirs["assignees"] = json!([{"username": "bob"}]);
        let _list = listing(
            &mut server,
            json!([issue_json(6, "foo-1.9 is available", "closed"), theirs]),
        );
        let _graphql = statuses(&mut server, "Done");
        let mut filter = Filter {
            status: None,
            assignee: Some("alice"),
        };
        let mut result = CheckResult::for_test("foo", "2.0", Some("1.0"), None);
        assert_eq!(planned(&server, &mut result, &filter), None);
        filter.assignee = Some("bob");
        let change = planned(&server, &mut result, &filter).unwrap();
        assert_eq!(change.kind, Kind::Reopen);
        // No issue for 3.0: the package is listed by its newest one, and
        // none is filed.
        filter.assignee = Some("alice");
        let mut result = CheckResult::for_test("foo", "3.0", Some("1.0"), None);
        assert_eq!(planned(&server, &mut result, &filter), None);
        assert_eq!(result.issue.unwrap().iid, 6);
    }

    #[test]
    fn a_failed_close_leaves_no_comment() {
        let mut server = Server::new();
        let open = current("foo-2.0 is available", "opened", "In progress");
        let change = changed(Some("2.0"), None, Some(open)).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, "foo-2.0 is available", "opened").to_string())
            .create();
        let _put = server
            .mock("PUT", format!("{PROJECT}/issues/5").as_str())
            .with_status(403)
            .create();
        let note = server
            .mock("POST", format!("{PROJECT}/issues/5/notes").as_str())
            .expect(0)
            .create();
        assert!(write(&client(&server), &change).is_err());
        note.assert();
    }

    /// The issue is there, so it is returned along with what failed.
    #[test]
    fn a_failure_after_the_issue_is_written_is_reported_with_it() {
        let mut server = Server::new();
        let _list = listing(&mut server, json!([]));
        let _post = server
            .mock("POST", format!("{PROJECT}/issues").as_str())
            .with_body(issue_json(7, "foo-2.0 is available", "opened").to_string())
            .create();
        let _graphql = server
            .mock("POST", "/api/graphql")
            .with_status(403)
            .create();
        // Reading the status fails: the issue's state stands in.
        let change = changed(Some("1.0"), None, None).unwrap();
        assert_eq!(done(&server, &change).status, "opened");
        // Setting it fails.
        let change = changed(Some("1.0"), Some("2.0"), None).unwrap();
        let written = write(&client(&server), &change).unwrap();
        assert_eq!(written.issue.iid, 7);
        assert!(written.problems[0].contains("setting the status"));
    }

    #[test]
    fn a_status_set_since_it_was_shown_is_kept() {
        let mut server = Server::new();
        let title = "foo-2.0 is available";
        let change = changed(None, Some("2.0"), Some(current(title, "opened", "To do"))).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, title, "opened").to_string())
            .create();
        let [_status, mutation, ..] = statuses(&mut server, "Blocked");
        let err = write(&client(&server), &change).unwrap_err().to_string();
        assert!(err.contains("was changed since the check"), "{err}");
        assert!(!mutation.matched());
    }

    #[test]
    fn an_issue_changed_since_it_was_shown_is_not_written() {
        let mut server = Server::new();
        let old = current("foo-1.5 is available", "opened", "To do");
        let change = changed(Some("1.0"), None, Some(old)).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, "foo: please update", "opened").to_string())
            .create();
        let puts = server.mock("PUT", Matcher::Any).expect(0).create();
        let err = write(&client(&server), &change).unwrap_err().to_string();
        assert!(err.contains("was changed since the check"), "{err}");
        puts.assert();
    }

    /// A status alone is set without editing the issue.
    #[test]
    fn a_status_change_edits_nothing_else() {
        let mut server = Server::new();
        let title = "foo-2.0 is available";
        let change = changed(None, Some("2.0"), Some(current(title, "opened", "To do"))).unwrap();
        let _now = server
            .mock("GET", format!("{PROJECT}/issues/5").as_str())
            .with_body(issue_json(5, title, "opened").to_string())
            .create();
        let puts = server.mock("PUT", Matcher::Any).expect(0).create();
        let [_status, mutation, ..] = statuses(&mut server, "To do");
        let issue = done(&server, &change);
        mutation.assert();
        puts.assert();
        assert_eq!(issue.status, "In progress");
    }

    #[test]
    fn a_refused_run_keeps_the_issues_repology_rows() {
        use sandogasa_cbs::issue_table::{Row, render};
        let fence = |rows: &[Row]| format!("```\n{}```", render("foo", rows));
        let existing = fence(&[
            Row::new("Upstream", "2.0", "", ""),
            Row::new("Hyperscale 9", "1.0", "foo-1.0-1.hs.el9", "outdated"),
        ]);
        let now = fence(&[
            Row::new("Fedora Rawhide", "2.0", "", ""),
            Row::new("Hyperscale 9", "2.0", "foo-2.0-1.hs.el9", "newest"),
        ]);
        let kept = issue_description(&now, &None, Some(&existing), &["Upstream"]);
        assert!(kept.contains("Upstream"));
        assert!(kept.contains("Fedora Rawhide"));
        assert!(kept.contains("foo-2.0-1.hs.el9"));
        // A run Repology answered draws its own table.
        assert_eq!(issue_description(&now, &None, Some(&existing), &[]), now);
    }

    #[test]
    fn an_issue_keeps_its_not_built_line_when_it_cannot_be_told() {
        let table = "```\nethtool 7.1\n```";
        let existing = "```\nold\n```\n\n- **Not built**: 9 commit(s) on `c9s-hs`";
        assert_eq!(
            issue_description(table, &None, Some(existing), &[]),
            format!("{table}\n\n- **Not built**: 9 commit(s) on `c9s-hs`")
        );
        assert_eq!(
            issue_description(table, &Some(None), Some(existing), &[]),
            table
        );
        assert_eq!(
            issue_description(table, &Some(Some("- **Not built**: 1".into())), None, &[]),
            format!("{table}\n\n- **Not built**: 1")
        );
        assert_eq!(issue_description(table, &None, None, &[]), table);
    }
}
