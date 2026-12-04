// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What tests point the tool at in place of Fedora's services: a mock
//! server answering as both the Forgejo tracker and meetbot, and a
//! state file of their own. Each is per thread, so tests running side
//! by side do not see each other's.

use std::cell::RefCell;
use std::path::PathBuf;

thread_local! {
    static FORGE_BASE: RefCell<Option<String>> = const { RefCell::new(None) };
    static MEETBOT_BASE: RefCell<Option<String>> = const { RefCell::new(None) };
    static STATE_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static FESCO_GROUP: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static ANSWERS: RefCell<Option<std::collections::VecDeque<String>>> = const { RefCell::new(None) };
}

/// The Forgejo address this thread's test set, if any.
pub fn forge_base() -> Option<String> {
    FORGE_BASE.with(|b| b.borrow().clone())
}

/// The meetbot address this thread's test set, if any.
pub fn meetbot_base() -> Option<String> {
    MEETBOT_BASE.with(|b| b.borrow().clone())
}

/// The agenda state file this thread's test set; `None` (no state
/// saved or read) otherwise, so a test never touches the user's.
pub fn state_file() -> Option<PathBuf> {
    STATE_FILE.with(|f| f.borrow().clone())
}

/// The FESCo group this thread's test set, if any.
pub fn fesco_group() -> Option<Vec<String>> {
    FESCO_GROUP.with(|g| g.borrow().clone())
}

/// The next answer this thread's test scripted for a prompt: `None`
/// when it scripted none, and an empty line once they run out.
pub fn answer() -> Option<String> {
    ANSWERS.with(|a| {
        a.borrow_mut()
            .as_mut()
            .map(|q| q.pop_front().unwrap_or_default())
    })
}

/// A mock server standing in for the tracker and meetbot, and a
/// temporary state file, for as long as it lives.
pub struct Services {
    pub server: mockito::ServerGuard,
    pub state: tempfile::TempDir,
}

impl Services {
    pub fn new() -> Services {
        let server = mockito::Server::new();
        let state = tempfile::tempdir().expect("a temp dir");
        FORGE_BASE.with(|b| *b.borrow_mut() = Some(server.url()));
        MEETBOT_BASE.with(|b| *b.borrow_mut() = Some(server.url()));
        STATE_FILE.with(|f| *f.borrow_mut() = Some(state.path().join("agenda.json")));
        Services { server, state }
    }

    /// Have FESCo's group be `members`, in place of asking FAS.
    pub fn fesco(&self, members: &[&str]) {
        let members = members.iter().map(|m| m.to_string()).collect();
        FESCO_GROUP.with(|g| *g.borrow_mut() = Some(members));
    }

    /// Answer the prompts with `lines`, in order.
    pub fn answers(&self, lines: &[&str]) {
        let lines = lines.iter().map(|l| l.to_string()).collect();
        ANSWERS.with(|a| *a.borrow_mut() = Some(lines));
    }

    /// The saved agenda state file.
    pub fn state_file(&self) -> PathBuf {
        self.state.path().join("agenda.json")
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        FORGE_BASE.with(|b| *b.borrow_mut() = None);
        MEETBOT_BASE.with(|b| *b.borrow_mut() = None);
        STATE_FILE.with(|f| *f.borrow_mut() = None);
        FESCO_GROUP.with(|g| *g.borrow_mut() = None);
        ANSWERS.with(|a| *a.borrow_mut() = None);
    }
}

/// A meetbot search result for a FESCo meeting at `at`
/// (`2026-06-30T17:00`), its minutes and log under `/m/<day>/`.
pub fn meeting(at: &str) -> serde_json::Value {
    let (day, time) = at.split_once('T').unwrap();
    let base = format!(
        "https://meetbot-raw.fedoraproject.org/m/{day}/fesco.{day}-{}",
        time.replace(':', ".")
    );
    serde_json::json!({
        "channel": "meeting_matrix_fedoraproject-org",
        "datetime": format!("{at}:00"),
        "topic": "fesco",
        "url": { "logs": format!("{base}.log.html"), "summary": format!("{base}.html") }
    })
}

impl Services {
    /// Answer meetbot's search with `meetings`.
    pub fn meetbot_search(&mut self, meetings: serde_json::Value) -> mockito::Mock {
        self.server
            .mock("GET", "/fragedpt/")
            .match_query(mockito::Matcher::Any)
            .with_status(200)
            .with_body(meetings.to_string())
            .create()
    }

    /// Serve `body` at `path`.
    pub fn serve(&mut self, path: &str, body: &str) -> mockito::Mock {
        self.server
            .mock("GET", path)
            .with_status(200)
            .with_body(body)
            .create()
    }

    /// Answer the tracker's open issues carrying `label` with `issues`.
    pub fn tracker_label(&mut self, label: &str, issues: &str) -> mockito::Mock {
        self.server
            .mock("GET", "/api/v1/repos/fesco/tickets/issues")
            .match_query(mockito::Matcher::UrlEncoded("labels".into(), label.into()))
            .with_status(200)
            .with_body(issues)
            .create()
    }

    /// Answer `path` on the tracker (`issues/3685/timeline`) with `body`.
    pub fn tracker(&mut self, path: &str, body: &str) -> mockito::Mock {
        self.server
            .mock(
                "GET",
                format!("/api/v1/repos/fesco/tickets/{path}").as_str(),
            )
            .match_query(mockito::Matcher::Any)
            .with_status(200)
            .with_body(body)
            .create()
    }

    /// A vote on #3685, open since January 2026: four for, and one
    /// comment both for and against, which counts as unclear.
    pub fn open_vote(&mut self) {
        let ticket = serde_json::json!([issue(3685, "Change: Something", "2026-01-05T10:00:00Z")]);
        self.tracker_label(crate::sources::VOTE_LABEL, &ticket.to_string());
        self.tracker_label(crate::sources::FAST_TRACK_LABEL, "[]");
        let timeline = serde_json::json!([
            comment("alice", "+1", "2026-01-05T11:00:00Z"),
            comment("bob", "+1", "2026-01-05T12:00:00Z"),
            comment("carol", "+1", "2026-01-06T09:00:00Z"),
            comment("dave", "+1", "2026-01-06T10:00:00Z"),
            comment(
                "erin",
                "+1 for the idea, -1 for the timing",
                "2026-01-06T11:00:00Z"
            ),
        ]);
        self.tracker("issues/3685/timeline", &timeline.to_string());
    }

    /// Answer every tracker issue list with `issues` (`[]` for none).
    pub fn tracker_issues(&mut self, issues: &str) -> mockito::Mock {
        self.server
            .mock("GET", "/api/v1/repos/fesco/tickets/issues")
            .match_query(mockito::Matcher::Any)
            .with_status(200)
            .with_body(issues)
            .create()
    }
}

/// Command-line arguments `T` parses from `args`, as the tool would.
pub fn parse<T: clap::Args>(args: &[&str]) -> T {
    #[derive(clap::Parser)]
    struct Cli<T: clap::Args> {
        #[command(flatten)]
        args: T,
    }
    <Cli<T> as clap::Parser>::parse_from(std::iter::once("fesco-chair").chain(args.iter().copied()))
        .args
}

/// A saved agenda for `date`: one followup, one docs item left off.
pub fn agenda_state(date: chrono::NaiveDate) -> crate::state::AgendaState {
    let ticket =
        |number: u64, title: &str, repo: Option<&str>, pull: bool| crate::sources::Ticket {
            number,
            title: title.to_string(),
            url: format!("https://forge.fedoraproject.org/fesco/tickets/issues/{number}"),
            decision: None,
            repo: repo.map(str::to_string),
            pull,
            created: None,
            updated: None,
        };
    crate::state::AgendaState {
        date,
        sections: crate::sources::Sections {
            voted: vec![],
            followups: vec![ticket(
                3623,
                "Planning for the Forgejo distgit migration",
                None,
                false,
            )],
            new_business: vec![],
        },
        docs_open: vec![ticket(
            28,
            "Clarify updates policy",
            Some("fesco/docs"),
            true,
        )],
    }
}

/// A tracker issue, as the Forgejo API returns it.
pub fn issue(number: u64, title: &str, created: &str) -> serde_json::Value {
    serde_json::json!({
        "number": number,
        "title": title,
        "state": "open",
        "html_url": format!("https://forge.fedoraproject.org/fesco/tickets/issues/{number}"),
        "created_at": created,
        "updated_at": created,
    })
}

/// A timeline comment by `who`.
pub fn comment(who: &str, body: &str, at: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "comment",
        "body": body,
        "user": {"login": who},
        "created_at": at,
        "html_url": format!("https://forge.fedoraproject.org/fesco/tickets/issues/3685#{who}"),
    })
}
