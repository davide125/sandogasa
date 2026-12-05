// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How urgent a tracking issue's update is, as the issue records it
//! (#98): the CVEs it fixes, each with its severity and a link to the
//! page listing its advisories, and a `priority::` label from the
//! priority Red Hat set on the RHEL issues. `file-issue` records both,
//! and `status --refresh` fills them in on issues filed without them.

use sandogasa_cbs::tracking_body::UNRATED;
pub use sandogasa_cbs::tracking_body::{
    CVE_LINE, FoundCves, NOT_FIXED_LINE, cves_in, not_fixed_line, sort_cves, update_cves,
};
use sandogasa_cve::severity::Rating;

/// The scope of the priority labels: `priority::major`.
pub const PRIORITY_SCOPE: &str = "priority::";

/// Jira's priorities, most urgent first. `Undefined` is not one.
const PRIORITIES: [&str; 5] = ["Blocker", "Critical", "Major", "Normal", "Minor"];

/// CVE lines in the order [`sort_cves`] gives the CVEs they name.
pub fn sort_cve_lines(lines: &mut [&str]) {
    let mut keyed: Vec<(String, &str)> = lines
        .iter()
        .map(|l| {
            (
                parse_cve_lines(l).into_iter().next().unwrap_or_default(),
                *l,
            )
        })
        .collect();
    let mut ids: Vec<String> = keyed.iter().map(|(id, _)| id.clone()).collect();
    sort_cves(&mut ids);
    keyed.sort_by_key(|(id, _)| ids.iter().position(|i| i == id));
    for (slot, (_, line)) in lines.iter_mut().zip(keyed) {
        *slot = line;
    }
}

/// What [`settle_cves`] decided.
#[derive(Debug, Default, PartialEq)]
pub struct Settled {
    /// The CVEs the update fixes, sorted.
    pub cves: Vec<String>,
    /// The unsure CVEs asked about and not taken, sorted, for a
    /// [`not_fixed_line`].
    pub declined: Vec<String>,
    /// The unsure CVEs left out without an answer, because there was no
    /// terminal to ask at or the question could not be read: neither
    /// fixed nor declined.
    pub left_out: Vec<String>,
}

impl Settled {
    /// Warn that [`Settled::left_out`] were left out, if any were.
    pub fn warn_left_out(&self) {
        if !self.left_out.is_empty() {
            eprintln!(
                "warning: left out {}: named only in the merge request's \
                 description, and not asked about in this run",
                self.left_out.join(", ")
            );
        }
    }
}

/// The CVEs to record: the certain ones, and the unsure ones `ask`
/// takes. Unsure ones in `declined_before` (an earlier answer, from the
/// issue's [`NOT_FIXED_LINE`]) are left out without asking. `ask` gets
/// the question, which lists the rest, and one entry per CVE, and
/// returns the positions of those it takes, or `None` when it could
/// not ask ([`ask_at_terminal`]). Without `interactive`, or when `ask`
/// could not ask, they are [`Settled::left_out`].
pub fn settle_cves(
    found: FoundCves,
    declined_before: &[String],
    interactive: bool,
    ask: impl FnOnce(&str, &[String]) -> Option<Vec<usize>>,
) -> Settled {
    let cves = found.certain;
    let unsure: Vec<(String, String)> = found
        .unsure
        .into_iter()
        .filter(|(id, _)| !declined_before.contains(id))
        .collect();
    let left_out = |cves, unsure: Vec<(String, String)>| Settled {
        cves,
        declined: Vec::new(),
        left_out: unsure.into_iter().map(|(id, _)| id).collect(),
    };
    if unsure.is_empty() || !interactive {
        return left_out(cves, unsure);
    }
    let items: Vec<String> = unsure
        .iter()
        .map(|(id, line)| format!("  {id}: {line}"))
        .collect();
    let question = format!(
        "The merge request's description names CVEs found nowhere else:\n{}\n\
         Does the update fix them?",
        items.join("\n")
    );
    let Some(taken) = ask(&question, &items) else {
        return left_out(cves, unsure);
    };
    let mut settled = Settled {
        cves,
        ..Default::default()
    };
    for (i, (id, _)) in unsure.into_iter().enumerate() {
        if taken.contains(&i) {
            settled.cves.push(id);
        } else {
            settled.declined.push(id);
        }
    }
    sort_cves(&mut settled.cves);
    settled
}

/// The `ask` for [`settle_cves`] at a terminal: all, none (the default)
/// or each in turn, after `heading` when there is one. `None` when the
/// answer could not be read.
pub fn ask_at_terminal(
    heading: Option<String>,
) -> impl FnOnce(&str, &[String]) -> Option<Vec<usize>> {
    move |question, items| {
        let question = match heading {
            Some(h) => format!("{h}:\n{question}"),
            None => question.to_string(),
        };
        sandogasa_cli::confirm_each(&question, "Does it fix this one?", items, false).ok()
    }
}

/// The CVEs a body's [`NOT_FIXED_LINE`] names.
pub fn parse_not_fixed(body: &str) -> Vec<String> {
    cves_in(
        body.lines()
            .filter(|l| l.trim_start().starts_with(NOT_FIXED_LINE)),
    )
}

/// `body` without its [`NOT_FIXED_LINE`], for reading the CVEs the
/// update fixes from the rest.
pub fn without_not_fixed(body: &str) -> String {
    body.lines()
        .filter(|l| !l.trim_start().starts_with(NOT_FIXED_LINE))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The label for the most urgent of `priorities` (Jira's names):
/// `priority::critical`. `None` when none is a priority Jira ranks.
pub fn priority_label<'a>(priorities: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let rank = |p: &str| {
        PRIORITIES
            .iter()
            .position(|k| k.eq_ignore_ascii_case(p.trim()))
    };
    priorities
        .into_iter()
        .filter_map(rank)
        .min()
        .map(|i| format!("{PRIORITY_SCOPE}{}", PRIORITIES[i].to_ascii_lowercase()))
}

/// A body's line for `cve`: its severity by the first of `ratings` (Red
/// Hat's, when it rated it), linking Red Hat's page for it, which lists
/// the advisories that fix it, and NVD's.
pub fn cve_line(cve: &str, ratings: &[Rating]) -> String {
    sandogasa_cbs::tracking_body::cve_line(cve, ratings.first().map(|r| (r.level.as_str(), r)))
}

/// The priority label for the most severe CVE `text`'s CVE lines rate
/// (`— high (Red Hat: Important …)` is `priority::major`), the way
/// `jira` sets a RHEL issue's priority from it: for an update with no
/// RHEL issue to take a priority from, as a fix taken from another
/// distribution has. `None` when no line is rated.
pub fn cve_priority_label(text: &str) -> Option<String> {
    let level = text
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix(CVE_LINE))
        .filter_map(|rest| {
            let (_, rated) = rest.split_once(" — ")?;
            sandogasa_cve::severity::Level::parse(rated.split_whitespace().next()?)
        })
        .max()?;
    priority_label([crate::jira_issue::priority_for(level)])
}

/// The CVEs a body's CVE lines name.
pub fn parse_cve_lines(body: &str) -> Vec<String> {
    cves_in(
        body.lines()
            .filter(|l| l.trim_start().starts_with(CVE_LINE)),
    )
}

/// The CVE lines for `cves`, each rated by Red Hat, NVD, cve.org and
/// GitHub (what `jira` rates a CVE by), asking NVD through `nvd` so its
/// pace holds across calls.
pub fn rated_cve_lines(
    cves: &[String],
    nvd: &mut crate::jira_issue::Nvd,
    verbose: bool,
) -> Vec<String> {
    let Ok(runtime) = sandogasa_cli::runtime::runtime() else {
        return cves.iter().map(|c| cve_line(c, &[])).collect();
    };
    let names: Vec<&str> = cves.iter().map(String::as_str).collect();
    let ratings = runtime.block_on(crate::jira_issue::cves_ratings(&names, nvd, verbose));
    cves.iter()
        .zip(ratings)
        .map(|(cve, ratings)| cve_line(cve, &ratings))
        .collect()
}

/// A body's CVE lines with each one not rated yet rated again by
/// `rate` (given the CVEs, it returns their lines, as
/// [`rated_cve_lines`] does), the others as they are, sorted as
/// file-issue writes them. `None` when no line is unrated, or none of
/// the unrated ones has a rating yet, so the body is only rewritten
/// when a line changes.
pub fn rerated_cve_lines(
    body: &str,
    rate: impl FnOnce(&[String]) -> Vec<String>,
) -> Option<Vec<String>> {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(CVE_LINE))
        .collect();
    let unrated = cves_in(lines.iter().copied().filter(|l| l.contains(UNRATED)));
    if unrated.is_empty() {
        return None;
    }
    let rerated: Vec<String> = rate(&unrated)
        .into_iter()
        .filter(|l| !l.contains(UNRATED))
        .collect();
    if rerated.is_empty() {
        return None;
    }
    let mut out: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| {
            let cve = cves_in([*l]);
            !rerated.iter().any(|r| cves_in([r.as_str()]) == cve)
        })
        .collect();
    out.extend(rerated.iter().map(String::as_str));
    sort_cve_lines(&mut out);
    Some(out.iter().map(|l| l.to_string()).collect())
}

/// The label changes that make `labels` carry `want` as their only
/// priority: `(add, remove)`, both empty when they already do.
pub fn priority_change(labels: &[String], want: &str) -> (Vec<String>, Vec<String>) {
    let remove: Vec<String> = labels
        .iter()
        .filter(|l| l.starts_with(PRIORITY_SCOPE) && l.as_str() != want)
        .cloned()
        .collect();
    let add = if labels.iter().any(|l| l == want) {
        Vec::new()
    } else {
        vec![want.to_string()]
    };
    (add, remove)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_cve::severity::Level;

    /// #241: zstd's issues, filed the day CVE-2026-124851 was
    /// published, said "not rated yet" for good.
    #[test]
    fn unrated_cve_lines_are_rated_again_and_the_rest_kept() {
        let rated = |cve: &str| {
            cve_line(
                cve,
                &[sandogasa_cve::severity::Rating {
                    level: Level::High,
                    source: "cve.org".to_string(),
                    detail: "CVSS 3.1 7.5 high (CISA-ADP)".to_string(),
                }],
            )
        };
        let body = format!(
            "- **MR**: x\n{}\n{}\n- **Release**: c10s\n",
            cve_line("CVE-2026-124851", &[]),
            rated("CVE-2026-1000"),
        );
        let mut asked = Vec::new();
        let lines = rerated_cve_lines(&body, |cves| {
            asked = cves.to_vec();
            cves.iter().map(|c| rated(c)).collect()
        })
        .expect("a line rated");
        // Only the unrated CVE is asked about; the lines are sorted.
        assert_eq!(asked, ["CVE-2026-124851"]);
        assert_eq!(lines, [rated("CVE-2026-1000"), rated("CVE-2026-124851")]);
        assert_eq!(
            cve_priority_label(&lines.join("\n")).as_deref(),
            Some("priority::major")
        );

        // Still unrated everywhere: the body is left as it is.
        assert!(
            rerated_cve_lines(&body, |cves| cves
                .iter()
                .map(|c| cve_line(c, &[]))
                .collect())
            .is_none()
        );
        // Nothing unrated: nothing is asked.
        let all_rated = format!("{}\n", rated("CVE-2026-1000"));
        assert!(rerated_cve_lines(&all_rated, |_| panic!("nothing to rate")).is_none());
    }

    #[test]
    fn a_cve_lines_severity_names_the_priority_label() {
        let line = |cve: &str, rated: &str| {
            format!(
                "- **CVE**: [{cve}](https://access.redhat.com/security/cve/{cve}) — {rated}; [NVD](x)"
            )
        };
        let body = format!(
            "{}\n{}\n- **Release**: c9s\n",
            line("CVE-2026-1", "medium (Red Hat: Moderate)"),
            line("CVE-2026-2", "high (Red Hat: Important (CVSS 3: 7.8))"),
        );
        assert_eq!(
            cve_priority_label(&body).as_deref(),
            Some("priority::major")
        );
        assert_eq!(
            cve_priority_label(&line("CVE-2026-3", "critical (NVD: 9.8)")).as_deref(),
            Some("priority::critical")
        );
        assert_eq!(
            cve_priority_label(&line("CVE-2026-4", "not rated yet")),
            None
        );
        assert_eq!(cve_priority_label("- **Release**: c9s"), None);
    }

    #[test]
    fn the_most_urgent_jira_priority_names_the_label() {
        assert_eq!(
            priority_label(["Normal", "Critical", "Major"]).as_deref(),
            Some("priority::critical")
        );
        assert_eq!(
            priority_label(["major"]).as_deref(),
            Some("priority::major")
        );
        assert_eq!(priority_label(["Undefined"]), None);
        assert_eq!(priority_label([]), None);
    }

    #[test]
    fn a_cve_line_gives_the_severity_and_links_the_advisories() {
        let ratings = [Rating {
            level: Level::High,
            source: "Red Hat".into(),
            detail: "Important (CVSS 3: 7.5)".into(),
        }];
        let line = cve_line("CVE-2026-119741", &ratings);
        assert_eq!(
            line,
            "- **CVE**: [CVE-2026-119741](https://access.redhat.com/security/cve/CVE-2026-119741) \
             — high (Red Hat: Important (CVSS 3: 7.5)); \
             [NVD](https://nvd.nist.gov/vuln/detail/CVE-2026-119741)"
        );
        assert!(cve_line("CVE-2026-1", &[]).contains("— not rated yet;"));
        let body = format!("- **MR**: x\n{line}\n- **Release**: c10s\n");
        assert_eq!(parse_cve_lines(&body), ["CVE-2026-119741"]);
        // A CVE named elsewhere in the body is not a CVE line.
        assert!(parse_cve_lines("Fixes CVE-2026-2.\n").is_empty());
    }

    #[test]
    fn an_unsure_cve_is_kept_only_when_taken() {
        let found = || FoundCves {
            certain: vec!["CVE-2026-5005".into()],
            unsure: vec![
                ("CVE-2026-1001".into(), "regressed by CVE-2026-1001".into()),
                ("CVE-2026-9009".into(), "see CVE-2026-9009".into()),
            ],
        };
        let mut asked = None;
        let settled = settle_cves(found(), &[], true, |q, items| {
            asked = Some((q.to_string(), items.to_vec()));
            Some(vec![0])
        });
        assert_eq!(settled.cves, ["CVE-2026-1001", "CVE-2026-5005"]);
        assert_eq!(settled.declined, ["CVE-2026-9009"]);
        assert!(settled.left_out.is_empty());
        let (q, items) = asked.unwrap();
        assert!(q.contains("  CVE-2026-1001: regressed by CVE-2026-1001\n"));
        assert!(q.ends_with("Does the update fix them?"));
        assert_eq!(items[1], "  CVE-2026-9009: see CVE-2026-9009");
        // One declined before is not asked about again.
        let settled = settle_cves(found(), &["CVE-2026-9009".into()], true, |_, items| {
            assert_eq!(items, ["  CVE-2026-1001: regressed by CVE-2026-1001"]);
            Some(vec![])
        });
        assert_eq!(settled.cves, ["CVE-2026-5005"]);
        assert_eq!(settled.declined, ["CVE-2026-1001"]);
        // Every one declined before: nothing asked.
        let before = ["CVE-2026-1001".to_string(), "CVE-2026-9009".to_string()];
        let settled = settle_cves(found(), &before, true, |_, _| panic!("asked"));
        assert_eq!(
            settled,
            Settled {
                cves: vec!["CVE-2026-5005".into()],
                ..Default::default()
            }
        );
        // Without a terminal nothing is asked, and the unsure ones are
        // left out, not declined.
        let settled = settle_cves(found(), &[], false, |_, _| panic!("asked"));
        assert_eq!(settled.cves, ["CVE-2026-5005"]);
        assert!(settled.declined.is_empty());
        assert_eq!(settled.left_out, ["CVE-2026-1001", "CVE-2026-9009"]);
        // Nor is a question that could not be answered a "no".
        let settled = settle_cves(found(), &[], true, |_, _| None);
        assert!(settled.declined.is_empty());
        assert_eq!(settled.left_out, ["CVE-2026-1001", "CVE-2026-9009"]);
    }

    #[test]
    fn the_not_fixed_line_round_trips_and_hides_its_cves() {
        let line = not_fixed_line(&["CVE-2025-9009".into(), "CVE-2026-1001".into()]);
        assert_eq!(line, "- **Not fixed here**: CVE-2025-9009, CVE-2026-1001");
        let body = format!("- **CVE**: CVE-2026-5005\n{line}\n- **Release**: c10s\n");
        assert_eq!(parse_not_fixed(&body), ["CVE-2025-9009", "CVE-2026-1001"]);
        assert_eq!(
            cves_in([without_not_fixed(&body).as_str()]),
            ["CVE-2026-5005"]
        );
        // Its CVEs are not CVE lines.
        assert_eq!(parse_cve_lines(&body), ["CVE-2026-5005"]);
    }

    #[test]
    fn cve_lines_sort_by_the_cve_they_name() {
        let a = cve_line("CVE-2026-114466", &[]);
        let b = cve_line("CVE-2026-105437", &[]);
        let c = cve_line("CVE-2025-1234", &[]);
        let mut lines = vec![a.as_str(), b.as_str(), c.as_str()];
        sort_cve_lines(&mut lines);
        assert_eq!(lines, [c.as_str(), b.as_str(), a.as_str()]);
    }

    #[test]
    fn a_priority_label_replaces_another_and_is_left_alone_when_right() {
        let labels: Vec<String> = ["c10s", "priority::normal", "security"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            priority_change(&labels, "priority::major"),
            (
                vec!["priority::major".to_string()],
                vec!["priority::normal".to_string()]
            )
        );
        let right: Vec<String> = ["priority::major"].map(String::from).to_vec();
        assert_eq!(priority_change(&right, "priority::major"), (vec![], vec![]));
    }
}
