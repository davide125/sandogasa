// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `summary` subcommand — compose the post-meeting summary email from
//! the meetbot minutes, sent as a reply to the schedule announcement.
//!
//! Tickets still tagged `pending announcement` are announced here
//! too: the label is dropped once an announcement goes out, so
//! anything still carrying it was decided in-ticket after the
//! schedule was sent and would otherwise never be announced.

use std::process::ExitCode;

use chrono::{NaiveDate, Utc};

use crate::sources;

#[derive(clap::Args)]
pub struct SummaryArgs {
    /// Meeting date (default: today).
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub date: Option<NaiveDate>,

    #[command(flatten)]
    pub voters: crate::votes::VoterArgs,

    /// Machine-readable JSON output.
    #[arg(long)]
    pub json: bool,

    /// Print progress to stderr.
    #[arg(short, long)]
    pub verbose: bool,
}

#[derive(serde::Serialize)]
struct SummaryJson {
    date: String,
    subject: String,
    minutes_url: String,
    minutes_txt_url: String,
    log_url: String,
    log_txt_url: String,
    /// Tickets announced alongside the minutes (still tagged
    /// `pending announcement` when this ran).
    voted: Vec<sources::Ticket>,
    /// Votes that concluded in ticket but were not yet tagged
    /// `pending announcement`, with the decision the tally gives —
    /// whether or not they were taken into `voted`.
    votes_concluded: Vec<sources::Ticket>,
    body: String,
}

pub fn run(args: &SummaryArgs) -> ExitCode {
    let date = args
        .date
        .unwrap_or_else(|| chrono::Local::now().date_naive());
    let meetbot = sources::meetbot();
    let meeting = match sources::find_meeting(&meetbot, date) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let minutes_txt_url = sources::txt_url(&meeting.summary_url);
    let log_txt_url = sources::txt_url(&meeting.logs_url);
    if args.verbose {
        eprintln!("[summary] fetching {minutes_txt_url}");
    }
    let minutes = match sources::fetch_text(&sources::http_client(), &minutes_txt_url) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (voted, votes_concluded) = pending_announcements(args, date);
    let body = render_body(
        &meeting.summary_url,
        &minutes_txt_url,
        &meeting.logs_url,
        &log_txt_url,
        &voted,
        &minutes,
    );
    if args.json {
        let out = SummaryJson {
            date: date.to_string(),
            subject: subject(date),
            minutes_url: meeting.summary_url,
            minutes_txt_url,
            log_url: meeting.logs_url,
            log_txt_url,
            voted,
            votes_concluded,
            body,
        };
        println!("{}", serde_json::to_string_pretty(&out).expect("serialize"));
    } else {
        print!("Subject: {}\n\n{body}", subject(date));
        eprintln!(
            "\nreminder: send this as a reply to the schedule announcement \
             (same thread), then comment/close the discussed tickets"
        );
        if !voted.is_empty() {
            eprintln!(
                "after sending: on each of the {} announced ticket(s) above, \
                 comment \"Announced: <archive link>\", untag `pending \
                 announcement`, and close it with the matching status",
                voted.len()
            );
        }
        for t in votes_concluded
            .iter()
            .filter(|c| voted.iter().any(|t| t.number == c.number))
        {
            eprintln!(
                "before sending: comment \"After a week: {}\" on {} and tag it \
                 `pending announcement` — it concluded in ticket but was not tagged",
                t.decision.as_deref().unwrap_or("DECISION"),
                t.label()
            );
        }
    }
    // The meeting is over; the saved agenda has served its purpose.
    if crate::state::clear() && args.verbose {
        eprintln!("[summary] cleared the saved agenda state");
    }
    ExitCode::SUCCESS
}

/// The summary subject line.
pub fn subject(date: NaiveDate) -> String {
    format!("Summary/Minutes from today's FESCo Meeting ({date})")
}

/// Tickets to announce alongside the minutes, with their decisions.
/// Best-effort: without a token or a reachable tracker the summary
/// still stands on the minutes alone, so any failure warns rather
/// than aborting a run whose expensive part already succeeded.
///
/// A vote that reached its week between the agenda and now — approved
/// or rejected by the tally, but not yet tagged — is offered for the
/// section too (default yes) with the decision the tally gives; the
/// chair then comments and tags it before sending. The second list
/// holds every such ticket, taken or not; off a terminal none is
/// taken.
fn pending_announcements(
    args: &SummaryArgs,
    date: NaiveDate,
) -> (Vec<sources::Ticket>, Vec<sources::Ticket>) {
    let client = match sources::forge_client() {
        Ok(client) => client,
        Err(e) => {
            eprintln!("warning: not checking for pending announcements ({e})");
            return (Vec::new(), Vec::new());
        }
    };
    if args.verbose {
        eprintln!("[summary] fetching '{}' tickets", sources::PENDING_LABEL);
    }
    let mut voted = match sources::pending_tickets(&client) {
        Ok(voted) => voted,
        Err(e) => {
            eprintln!("warning: could not fetch pending announcements ({e})");
            return (Vec::new(), Vec::new());
        }
    };
    sources::fill_decisions(&client, &mut voted, args.verbose);
    let interactive = !args.json && std::io::IsTerminal::is_terminal(&std::io::stdin());
    let mut concluded = Vec::new();
    for report in crate::votes::open_votes(&client, &args.voters, args.verbose, Utc::now()) {
        let Some(decision) = crate::votes::decision(&report) else {
            continue;
        };
        if voted.iter().any(|t| t.number == report.ticket.number) {
            continue;
        }
        let mut ticket = report.ticket.clone();
        ticket.decision = Some(decision.clone());
        let take = interactive && {
            eprintln!(
                "\n{} \u{201c}{}\u{201d}\n  {}\n  {}",
                ticket.label(),
                ticket.title,
                ticket.url,
                crate::votes::brief(&report, date)
            );
            sandogasa_cli::confirm(
                &format!(
                    "announce as {decision}? (comment the decision on the \
                     ticket and tag it `pending announcement` first)"
                ),
                true,
            )
            .unwrap_or(false)
        };
        if take {
            voted.push(ticket.clone());
        }
        concluded.push(ticket);
    }
    if !concluded.is_empty() && !interactive {
        eprintln!(
            "note: {} vote(s) concluded in ticket but not tagged `pending \
             announcement`; comment the decision, tag, and re-run to announce",
            concluded.len()
        );
    }
    voted.sort_by_key(|t| t.number);
    (voted, concluded)
}

/// The email body: the artifact links, any tickets decided in-ticket
/// but not yet announced, then the full plain-text minutes. The
/// section header matches the schedule announcement's, since it lists
/// the same kind of item; it is omitted when there is nothing to
/// announce.
///
/// Ticket entries and the minutes are wrapped to
/// [`sources::WRAP`] columns. The artifact links aren't: each is one
/// unbreakable URL already past the width, and wrapping would only
/// orphan its label.
pub fn render_body(
    minutes_url: &str,
    minutes_txt_url: &str,
    log_url: &str,
    log_txt_url: &str,
    voted: &[sources::Ticket],
    minutes: &str,
) -> String {
    use std::fmt::Write as _;
    let mut o = format!(
        "Minutes: {minutes_url}\n\
         Minutes (text): {minutes_txt_url}\n\
         Log: {log_url}\n\
         Log (text): {log_txt_url}\n"
    );
    if !voted.is_empty() {
        let _ = writeln!(o, "\n= Discussed and Voted in the Ticket =");
        for t in voted {
            let decision = t.decision.as_deref().unwrap_or("DECISION (+X, Y, -Z)");
            let _ = writeln!(o, "\n{}\n{decision}", sources::entry(t));
        }
    }
    o.push('\n');
    for line in minutes.lines() {
        let _ = writeln!(o, "{}", sources::wrap_line(line));
    }
    if !o.ends_with('\n') {
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_embeds_date() {
        assert_eq!(
            subject(NaiveDate::from_ymd_opt(2026, 7, 7).unwrap()),
            "Summary/Minutes from today's FESCo Meeting (2026-07-07)"
        );
    }

    #[test]
    fn render_body_links_then_minutes() {
        let body = render_body(
            "https://m/f.html",
            "https://m/f.txt",
            "https://m/f.log.html",
            "https://m/f.log.txt",
            &[],
            "Meeting summary\n---------------\n* TOPIC: Init Process\n",
        );
        let expected = "\
Minutes: https://m/f.html
Minutes (text): https://m/f.txt
Log: https://m/f.log.html
Log (text): https://m/f.log.txt

Meeting summary
---------------
* TOPIC: Init Process
";
        assert_eq!(body, expected);
    }

    #[test]
    fn the_summary_body_never_ends_a_line_in_whitespace() {
        let voted = vec![sources::Ticket {
            number: 3696,
            title: "[FastTrack] Incompatible update exception for gedit and libgedit-*".to_string(),
            url: "https://forge.fedoraproject.org/fesco/tickets/issues/3696".to_string(),
            decision: Some("APPROVED (+6, 0, -0)".to_string()),
            repo: None,
            pull: false,
            created: None,
            updated: None,
        }];
        let body = render_body(
            "https://m/f.html",
            "https://m/f.txt",
            "https://m/f.log.html",
            "https://m/f.log.txt",
            &voted,
            "Meeting summary\n---------------\n* TOPIC: Init Process\n",
        );
        sources::assert_no_trailing_whitespace("summary body", &body);
    }

    #[test]
    fn render_body_announces_pending_tickets() {
        // A ticket tagged after the schedule went out (the real
        // ticket-3656 shape), announced with the minutes.
        let voted = vec![
            sources::Ticket {
                number: 3656,
                title: "[FastTrack] Proposal: gate stable updates on rmdepcheck".to_string(),
                url: "https://forge.fedoraproject.org/fesco/tickets/issues/3656".to_string(),
                decision: Some("APPROVED (+8, 0, -0)".to_string()),
                repo: None,
                pull: false,
                created: None,
                updated: None,
            },
            // No tally parsed → the chair fills the line in.
            sources::Ticket {
                number: 3660,
                title: "T".to_string(),
                url: "https://forge.fedoraproject.org/fesco/tickets/issues/3660".to_string(),
                decision: None,
                repo: None,
                pull: false,
                created: None,
                updated: None,
            },
        ];
        let body = render_body(
            "https://m/f.html",
            "https://m/f.txt",
            "https://m/f.log.html",
            "https://m/f.log.txt",
            &voted,
            "Meeting summary\n---------------\n* TOPIC: Init Process\n",
        );
        let expected = "\
Minutes: https://m/f.html
Minutes (text): https://m/f.txt
Log: https://m/f.log.html
Log (text): https://m/f.log.txt

= Discussed and Voted in the Ticket =

#3656 [FastTrack] Proposal: gate stable updates on rmdepcheck
https://forge.fedoraproject.org/fesco/tickets/issues/3656
APPROVED (+8, 0, -0)

#3660 T
https://forge.fedoraproject.org/fesco/tickets/issues/3660
DECISION (+X, Y, -Z)

Meeting summary
---------------
* TOPIC: Init Process
";
        assert_eq!(body, expected);
    }

    use crate::test_support::{Services, meeting};

    const MINUTES: &str = "#fedora-meeting: FESCO (2026-06-30)\n\nMeeting summary\n---------------\n* TOPIC: Init Process\n";

    fn args(json: bool) -> SummaryArgs {
        SummaryArgs {
            date: Some(NaiveDate::from_ymd_opt(2026, 6, 30).unwrap()),
            voters: Default::default(),
            json,
            verbose: true,
        }
    }

    #[test]
    fn the_summary_is_written_from_the_day_s_minutes_and_clears_the_agenda() {
        let mut services = Services::new();
        services.meetbot_search(serde_json::json!([meeting("2026-06-30T17:00")]));
        let minutes = services.serve("/m/2026-06-30/fesco.2026-06-30-17.00.txt", MINUTES);
        services.tracker_issues("[]");
        std::fs::write(services.state_file(), "{}").unwrap();
        assert_eq!(run(&args(false)), ExitCode::SUCCESS);
        minutes.assert();
        assert!(
            !services.state_file().exists(),
            "the agenda state is cleared"
        );
        assert_eq!(run(&args(true)), ExitCode::SUCCESS);
    }

    #[test]
    fn no_meeting_that_day_or_no_minutes_fails() {
        let mut services = Services::new();
        services.meetbot_search(serde_json::json!([meeting("2026-06-23T17:00")]));
        assert_eq!(run(&args(false)), ExitCode::FAILURE);

        let mut services = Services::new();
        services.meetbot_search(serde_json::json!([meeting("2026-06-30T17:00")]));
        // The minutes are not there.
        assert_eq!(run(&args(false)), ExitCode::FAILURE);
        drop(services);
    }

    #[test]
    fn an_unreachable_tracker_leaves_the_summary_to_the_minutes() {
        let mut services = Services::new();
        services.meetbot_search(serde_json::json!([meeting("2026-06-30T17:00")]));
        services.serve("/m/2026-06-30/fesco.2026-06-30-17.00.txt", MINUTES);
        services
            .server
            .mock("GET", "/api/v1/repos/fesco/tickets/issues")
            .match_query(mockito::Matcher::Any)
            .with_status(500)
            .create();
        let (voted, concluded) = pending_announcements(&args(true), args(true).date.unwrap());
        assert!(voted.is_empty() && concluded.is_empty());
        assert_eq!(run(&args(true)), ExitCode::SUCCESS);
    }

    #[test]
    fn decided_tickets_and_concluded_votes_are_listed_with_the_summary() {
        let mut services = Services::new();
        services.meetbot_search(serde_json::json!([meeting("2026-06-30T17:00")]));
        services.serve("/m/2026-06-30/fesco.2026-06-30-17.00.txt", MINUTES);
        let pending = serde_json::json!([crate::test_support::issue(
            3700,
            "Approve the thing",
            "2026-06-01T10:00:00Z"
        )]);
        services.tracker_label(sources::PENDING_LABEL, &pending.to_string());
        services.tracker(
            "issues/3700/comments",
            r#"[{"id": 1, "body": "APPROVED (+6, 0, -0)"}]"#,
        );
        services.open_vote();
        // erin, whose comment is unclear, is not a member here.
        services.fesco(&["alice", "bob", "carol", "dave", "frank"]);
        let args = args(false);
        let (voted, concluded) = pending_announcements(&args, args.date.unwrap());
        assert_eq!(voted.len(), 1, "{voted:?}");
        assert_eq!(voted[0].decision.as_deref(), Some("APPROVED (+6, 0, -0)"));
        // The vote on #3685 has run its week; off a terminal it is
        // listed, not taken.
        assert_eq!(concluded.len(), 1, "{concluded:?}");
        assert_eq!(concluded[0].number, 3685);
        assert_eq!(run(&args), ExitCode::SUCCESS);
    }
}
