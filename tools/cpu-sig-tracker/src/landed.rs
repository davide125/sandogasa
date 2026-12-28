// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether a Proposed Update's change has reached stock: the one answer
//! `untag` and `retire` both act on.
//!
//! `untag` removes the SIG's build because stock carries the change;
//! `retire` closes the tracking issue as landed for the same reason. If
//! each worked it out for itself, one could act on evidence the other
//! refuses: `untag` judged by Jira alone while `retire` also read stock's
//! history, so PackageKit's c10s update, fixed in stock by Red Hat's own
//! commit but with its RHEL issue closed `Not a Bug`, could be retired
//! but not untagged. So both call [`landed`], and a test holds their
//! checks to it.

use crate::gitlab;
use crate::patches::{Comparison, PatchFile};
use crate::ping::{evidence_tokens, find_evidence_commit};
use crate::replacing::Replacing;
use crate::status::{parse_mr_line, scan_mr_url_in_body};

/// What is known about whether the change reached stock, and the MR it
/// was proposed in.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Landed {
    /// The upstream MR the tracking issue names, and its state as GitLab
    /// reports it (`None` when it could not be read).
    pub mr_url: Option<String>,
    pub mr_state: Option<String>,
    /// The MR's title, when it could be read.
    pub mr_title: Option<String>,
    /// What says the change is in stock, when something does.
    pub by: Option<String>,
    /// Why it does not count as landed although something might have
    /// suggested it: stock lacks a patch the update adds, or has them
    /// but not yet in a build past the SIG's.
    pub doubt: Option<String>,
    /// The update's patches against stock's, when it adds any.
    pub patches: Option<Comparison>,
    /// When the change landed, by the evidence that decided it (#92),
    /// and that evidence in a few words: the stock commit that added the
    /// matched patch, the stock commit naming the change, the MR's
    /// merge, or Jira's resolution when only Jira decided.
    pub on: Option<chrono::NaiveDate>,
    pub summary: Option<String>,
    /// The merge requests linked when the MR was closed unmerged,
    /// looked for only when nothing says the change is in stock. A
    /// link is a person's statement, so it is a doubt to settle, never
    /// what the change landed by.
    pub replacing: Replacing,
    /// The RHEL issues named by the stock commit that names the change.
    pub stock_keys: Vec<String>,
}

/// What [`landed_by`] decided: what says the change is in stock, what
/// keeps it from counting, and when it landed, by the same evidence.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Decision {
    pub by: Option<String>,
    pub doubt: Option<String>,
    pub on: Option<chrono::NaiveDate>,
    pub summary: Option<String>,
}

/// What Jira says, as [`landed`] weighs it: every RHEL issue fixed
/// (described), and when the last was resolved.
#[derive(Debug, Default, Clone, Copy)]
pub struct JiraFacts<'a> {
    pub fixed: Option<&'a str>,
    pub on: Option<chrono::NaiveDate>,
}

/// A dated piece of evidence: when, and what in a few words.
#[derive(Debug, Clone)]
pub struct Dated {
    pub on: Option<chrono::NaiveDate>,
    pub summary: String,
}

/// The facts [`landed_by`] decides on.
#[derive(Debug, Default, Clone)]
pub struct Evidence<'a> {
    pub mr_state: Option<&'a str>,
    /// The update's patches against stock's; `None` when it adds none
    /// (a spec-only change) or they could not be read.
    pub patches: Option<&'a Comparison>,
    /// The SIG's build and stock's, as NVRs.
    pub sig_nvr: Option<&'a str>,
    pub stock_nvr: Option<&'a str>,
    /// A commit on stock's branch naming the change, described, and the
    /// same commit dated.
    pub stock_commit: Option<String>,
    pub stock_commit_dated: Option<Dated>,
    /// The stock commit that added the patch the update's first patch
    /// matched, dated.
    pub patch_added: Option<Dated>,
    /// When the MR merged.
    pub merged_on: Option<chrono::NaiveDate>,
    /// Every RHEL issue fixed (#87), described; `None` otherwise; and
    /// when the last was resolved.
    pub jira_fixed: Option<&'a str>,
    pub jira_on: Option<chrono::NaiveDate>,
}

/// What says a change is in stock, and what keeps it from counting,
/// in order of strength:
///
/// 1. the SIG's MR merged;
/// 2. the patches the update adds: all carried by stock, in a build at
///    or past the SIG's, is landed; any missing is *not*, whatever
///    Jira or stock's commit messages say (blktrace's Jira read Done
///    with nothing in stock);
/// 3. only when the update adds no patches to compare: a stock commit
///    naming the change, then every RHEL issue fixed.
pub fn landed_by(e: &Evidence) -> Decision {
    if e.mr_state == Some("merged") {
        return Decision {
            by: Some("MR merged".to_string()),
            on: e.merged_on,
            summary: Some("the SIG's MR merged".to_string()),
            ..Default::default()
        };
    }
    match e.patches {
        Some(c) if c.all_carried() => {
            let carried: Vec<String> = c
                .matched
                .iter()
                .map(|(ours, theirs, how)| format!("{ours} as {theirs} ({how})"))
                .collect();
            if stock_at_or_past(e.stock_nvr, e.sig_nvr) {
                Decision {
                    by: Some(format!(
                        "stock {} carries every patch the update adds: {}",
                        e.stock_nvr.unwrap_or("?"),
                        carried.join("; ")
                    )),
                    on: e.patch_added.as_ref().and_then(|d| d.on),
                    summary: e.patch_added.as_ref().map(|d| d.summary.clone()),
                    ..Default::default()
                }
            } else {
                Decision {
                    doubt: Some(format!(
                        "stock carries every patch the update adds, but its build ({}) is not \
                         yet past the SIG's ({}): wait for it",
                        e.stock_nvr.unwrap_or("unknown"),
                        e.sig_nvr.unwrap_or("unknown")
                    )),
                    ..Default::default()
                }
            }
        }
        Some(c) => {
            let also = match (&e.stock_commit, e.jira_fixed) {
                (_, Some(j)) => format!(", though {j}"),
                (Some(s), None) => format!(", though {s}"),
                (None, None) => String::new(),
            };
            Decision {
                doubt: Some(format!(
                    "stock does not carry {} of the patches the update adds{also}",
                    c.missing.join(", ")
                )),
                ..Default::default()
            }
        }
        None => match (&e.stock_commit, e.jira_fixed) {
            (Some(s), _) => Decision {
                by: Some(s.clone()),
                on: e.stock_commit_dated.as_ref().and_then(|d| d.on),
                summary: e.stock_commit_dated.as_ref().map(|d| d.summary.clone()),
                ..Default::default()
            },
            (None, Some(j)) => Decision {
                by: Some(format!("RHEL issue fixed: {j}")),
                on: e.jira_on,
                summary: Some(format!("RHEL issue fixed: {j}")),
                ..Default::default()
            },
            (None, None) => Decision::default(),
        },
    }
}

/// The RHEL issues' state as `untag` and `retire` both print it:
/// context, not a check, since stock's evidence decides (#89, #92).
pub fn jira_note(detail: &str) -> String {
    format!("JIRA (for the record): {detail}")
}

/// What Jira recorded, set beside the evidence so its dates are not
/// mistaken for when the change landed: the SIG's issue can be closed
/// months after the fix reached stock (RHEL-170526 was closed `Not a
/// Bug` on 2026-10-23, the fix in stock since 2026-04-27). Its verdict
/// when it shows no fix, or its date when that differs from the
/// evidence's; `None` when they agree.
pub fn jira_disagreement(
    keys: &[String],
    jira_fixed: bool,
    resolution: Option<&str>,
    resolved_on: Option<chrono::NaiveDate>,
    landed_on: Option<chrono::NaiveDate>,
) -> Option<String> {
    let keys = keys.join(", ");
    let when = resolved_on.map(|d| format!(" on {d}")).unwrap_or_default();
    if !jira_fixed {
        return resolution.map(|r| format!("Jira closed {keys} as {r}{when}"));
    }
    match (resolved_on, landed_on) {
        (Some(j), Some(l)) if j != l => Some(format!("Jira marked {keys} fixed on {j}")),
        _ => None,
    }
}

/// The `- **Stock fix**:` line `retire` records for a change the
/// evidence shows in stock: the build, when it landed and by what, and
/// what Jira says when it disagrees.
pub fn stock_fix_line(
    stock_nvr: &str,
    on: chrono::NaiveDate,
    summary: &str,
    disagreement: Option<&str>,
) -> String {
    let also = disagreement.map(|d| format!("; {d}")).unwrap_or_default();
    format!("- **Stock fix**: {stock_nvr} — in stock on {on} ({summary}){also}")
}

/// The day a `- **Stock fix**:` line says the change was in stock.
pub fn stock_fix_on(body: &str) -> Option<chrono::NaiveDate> {
    let (_, note) = crate::utils::parse_stock_fix_line(body)?;
    let rest = note.split_once("in stock on ")?.1;
    chrono::NaiveDate::parse_from_str(rest.get(..10)?, "%Y-%m-%d").ok()
}

/// A commit's date, from GitLab's RFC 3339 `committed_date`.
fn commit_day(c: &sandogasa_gitlab::RepoCommit) -> Option<chrono::NaiveDate> {
    crate::utils::parse_iso_date(c.committed_date.as_deref()?)
}

/// Whether stock's build is at or past the SIG's, the SIG's `~proposed`
/// sorting below the same version-release without it. A SIG build no
/// longer tagged leaves stock's alone to go by.
fn stock_at_or_past(stock: Option<&str>, sig: Option<&str>) -> bool {
    use std::cmp::Ordering;
    let vr = |nvr: &str| crate::status::vr_of_nvr(nvr);
    match (stock.and_then(vr), sig.map(vr)) {
        (Some(_), None) => true,
        (Some(s), Some(Some(g))) => sandogasa_rpmvercmp::compare_evr(&s, &g) != Ordering::Less,
        _ => false,
    }
}

/// Whether the change of the tracking `issue` reached stock's `release`
/// branch of `package`, the SIG's build being `sig_nvr` and stock's
/// `stock_nvr`: the MR it names is read, its added patches compared
/// with stock's, and stock's history searched for a commit naming the
/// change; then `jira_fixed`. A lookup that fails counts as no
/// evidence, and stops a comparison rather than deciding it.
pub fn landed(
    issue: &gitlab::Issue,
    package: &str,
    release: &str,
    sig_nvr: Option<&str>,
    stock_nvr: Option<&str>,
    jira: JiraFacts,
    verbose: bool,
) -> Landed {
    let JiraFacts {
        fixed: jira_fixed,
        on: jira_on,
    } = jira;
    let base = crate::utils::gitlab_base();
    let body = issue.description.as_deref().unwrap_or("");
    let mr_url = parse_mr_line(body)
        .map(|(u, _)| u)
        .or_else(|| scan_mr_url_in_body(body));
    let stock_project = format!("redhat/centos-stream/rpms/{package}");
    let mut mr_state = None;
    let mut mr_title = String::new();
    let mut mr_branch = String::new();
    let mut merged_on = None;
    let mut patches = None;
    let mut upstream = None;
    let mut source = None;
    if let Some(url) = &mr_url {
        match gitlab::parse_mr_url(url) {
            Ok((_, project, iid)) => match gitlab::reader(&base, &project) {
                Ok(client) => {
                    match client.merge_request(iid) {
                        Ok(mr) => {
                            mr_state = Some(mr.state.clone());
                            mr_title = mr.title.clone();
                            mr_branch = mr.source_branch.clone();
                            merged_on = mr
                                .merged_at
                                .as_deref()
                                .and_then(crate::utils::parse_iso_date);
                            upstream = Some(mr);
                        }
                        Err(e) if verbose => eprintln!("[cpu-sig-tracker] cannot read {url}: {e}"),
                        Err(_) => {}
                    }
                    patches =
                        compare_patches(&client, iid, &base, &stock_project, release, verbose);
                    source = Some((client, project));
                }
                Err(e) if verbose => eprintln!("[cpu-sig-tracker] cannot read {url}: {e}"),
                Err(_) => {}
            },
            Err(e) if verbose => eprintln!("[cpu-sig-tracker] {url}: {e}"),
            Err(_) => {}
        }
    }
    let mut stock_keys = Vec::new();
    let (stock_commit, stock_commit_dated) = if mr_state.as_deref() == Some("merged") {
        (None, None)
    } else {
        let tokens = evidence_tokens(body, &issue.title, &mr_title, &mr_branch);
        match gitlab::reader(&base, &stock_project).and_then(|c| c.branch_commits(release)) {
            Ok(commits) => match find_evidence_commit(&commits, &tokens) {
                Some((c, token)) => {
                    let short = &c.id[..c.id.len().min(8)];
                    stock_keys = crate::jira::rhel_keys(&c.message);
                    (
                        Some(format!(
                            "stock commit {short} ({}) names {token}",
                            c.title.trim()
                        )),
                        Some(Dated {
                            on: commit_day(c),
                            summary: format!("stock commit {short} names {token}"),
                        }),
                    )
                }
                None => (None, None),
            },
            Err(e) => {
                if verbose {
                    eprintln!("[cpu-sig-tracker] cannot read stock history: {e}");
                }
                (None, None)
            }
        }
    };
    // When stock got the matched patch: the oldest commit touching it.
    let patch_added = patches
        .as_ref()
        .filter(|c| c.all_carried())
        .and_then(|c| c.matched.first())
        .and_then(|(_, theirs, _)| {
            let commits = gitlab::reader(&base, &stock_project)
                .and_then(|c| c.path_commits(release, theirs))
                .ok()?;
            let first = commits.last()?;
            Some(Dated {
                on: commit_day(first),
                summary: format!(
                    "stock commit {} added {theirs}",
                    &first.id[..first.id.len().min(8)]
                ),
            })
        });
    let d = landed_by(&Evidence {
        mr_state: mr_state.as_deref(),
        patches: patches.as_ref(),
        sig_nvr,
        stock_nvr,
        stock_commit,
        stock_commit_dated,
        patch_added,
        merged_on,
        jira_fixed,
        jira_on,
    });
    let replacing = match (&upstream, &source) {
        (Some(mr), Some((client, project))) if d.by.is_none() => {
            crate::replacing::find(client, project, mr, None)
        }
        _ => Replacing::default(),
    };
    Landed {
        mr_url,
        mr_title: (!mr_title.is_empty()).then_some(mr_title),
        mr_state,
        by: d.by,
        doubt: with_replacing(d.doubt, &replacing),
        patches,
        on: d.on,
        summary: d.summary,
        replacing,
        stock_keys,
    }
}

/// `doubt` with what was linked when the MR was closed, for a person to
/// check.
fn with_replacing(doubt: Option<String>, replacing: &Replacing) -> Option<String> {
    let Some(linked) = replacing.describe() else {
        return doubt;
    };
    let linked = match replacing.merged() {
        Some(_) => format!("{linked}: check that it carries the change"),
        None => linked,
    };
    Some(match doubt {
        Some(d) => format!("{d}; {linked}"),
        None => format!("nothing in stock names the change, but {linked}"),
    })
}

/// The patches merge request `iid` adds against those on stock's
/// `release` branch; `None` when it adds none, or either side cannot be
/// read.
fn compare_patches(
    mr_project: &gitlab::Client,
    iid: u64,
    base: &str,
    stock_project: &str,
    release: &str,
    verbose: bool,
) -> Option<Comparison> {
    let diffs = mr_project
        .merge_request_diffs(iid)
        .map_err(|e| {
            if verbose {
                eprintln!("[cpu-sig-tracker] cannot read the MR's changes: {e}");
            }
        })
        .ok()?;
    let ours = crate::patches::added_patches(&diffs);
    let our_spec = crate::patches::added_spec_shas(&diffs);
    if ours.is_empty() && our_spec.is_empty() {
        return None;
    }
    let stock = gitlab::reader(base, stock_project).ok()?;
    let tree = stock.tree(release).ok()?;
    let mut stock_patches = Vec::new();
    let mut stock_spec = Vec::new();
    for entry in tree.iter().filter(|e| e.kind == "blob") {
        if entry.name.ends_with(".patch") {
            let text = stock.raw_file(&entry.path, release).ok()??;
            stock_patches.push(PatchFile {
                name: entry.name.clone(),
                text,
            });
        } else if entry.name.ends_with(".spec") {
            let text = stock.raw_file(&entry.path, release).ok()??;
            stock_spec.extend(crate::patches::spec_patch_shas(&text));
        }
    }
    crate::patches::compare(&ours, &our_spec, &stock_patches, &stock_spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::Check;

    fn carried() -> Comparison {
        Comparison {
            matched: vec![(
                "PK_x.patch".into(),
                "0001-x.patch".into(),
                "upstream ac49526d".into(),
            )],
            missing: vec![],
        }
    }

    fn missing() -> Comparison {
        Comparison {
            matched: vec![],
            missing: vec!["fix.patch".into()],
        }
    }

    #[test]
    fn the_strongest_evidence_names_why_it_landed() {
        let stock_commit = || Some("stock commit 99e0f170 names CVE-2026-41651".to_string());
        let fixed = Some("RHEL-1 — Done, fixed in rhel-10.3");
        assert_eq!(
            landed_by(&Evidence {
                mr_state: Some("merged"),
                ..Default::default()
            })
            .by
            .as_deref(),
            Some("MR merged")
        );
        // PackageKit c10s: MR closed, RHEL issue Not a Bug, but stock's
        // build carries the patch under Red Hat's own name.
        let c = carried();
        let Decision { by, doubt, .. } = landed_by(&Evidence {
            mr_state: Some("closed"),
            patches: Some(&c),
            sig_nvr: Some("PackageKit-1.2.8-9~proposed.el10"),
            stock_nvr: Some("PackageKit-1.2.8-9.el10"),
            ..Default::default()
        });
        assert!(
            by.unwrap()
                .contains("PK_x.patch as 0001-x.patch (upstream ac49526d)")
        );
        assert_eq!(doubt, None);
        // Carried, but stock not yet built past the SIG: wait.
        let Decision { by, doubt, .. } = landed_by(&Evidence {
            patches: Some(&c),
            sig_nvr: Some("x-1.2-3~proposed.el10"),
            stock_nvr: Some("x-1.2-2.el10"),
            ..Default::default()
        });
        assert!(by.is_none() && doubt.unwrap().contains("not yet past"));
        // A patch missing in stock outweighs Jira and commit messages.
        let m = missing();
        let Decision { by, doubt, .. } = landed_by(&Evidence {
            patches: Some(&m),
            stock_commit: stock_commit(),
            jira_fixed: fixed,
            ..Default::default()
        });
        assert!(by.is_none());
        assert!(doubt.unwrap().contains("does not carry fix.patch"));
        // Nothing to compare (a spec-only change): the weaker evidence.
        assert_eq!(
            landed_by(&Evidence {
                stock_commit: stock_commit(),
                ..Default::default()
            })
            .by,
            stock_commit()
        );
        assert_eq!(
            landed_by(&Evidence {
                jira_fixed: fixed,
                ..Default::default()
            })
            .by
            .as_deref(),
            Some("RHEL issue fixed: RHEL-1 — Done, fixed in rhel-10.3")
        );
        // blktrace: nothing on record.
        assert_eq!(landed_by(&Evidence::default()), Decision::default());
    }

    fn day(m: u32, d: u32) -> Option<chrono::NaiveDate> {
        chrono::NaiveDate::from_ymd_opt(2026, m, d)
    }

    #[test]
    fn the_date_comes_from_the_evidence_that_decided() {
        let c = carried();
        // PackageKit c10s: stock's commit added the patch on 04-27; Jira
        // closed the SIG's issue on 10-23.
        let d = landed_by(&Evidence {
            patches: Some(&c),
            stock_nvr: Some("PackageKit-1.2.8-9.el10"),
            patch_added: Some(Dated {
                on: day(4, 27),
                summary: "stock commit 99e0f170 added 0001-x.patch".into(),
            }),
            jira_on: day(10, 23),
            ..Default::default()
        });
        assert_eq!(d.on, day(4, 27));
        assert_eq!(
            d.summary.as_deref(),
            Some("stock commit 99e0f170 added 0001-x.patch")
        );
        // Only Jira decided: its date.
        let d = landed_by(&Evidence {
            jira_fixed: Some("RHEL-1 — Done, fixed in rhel-10.3"),
            jira_on: day(6, 1),
            ..Default::default()
        });
        assert_eq!(d.on, day(6, 1));
        // The MR merged: its merge date.
        let d = landed_by(&Evidence {
            mr_state: Some("merged"),
            merged_on: day(3, 2),
            jira_on: day(9, 9),
            ..Default::default()
        });
        assert_eq!(d.on, day(3, 2));
    }

    #[test]
    fn jira_s_record_is_kept_beside_the_evidence() {
        let keys = ["RHEL-170526".to_string()];
        assert_eq!(
            jira_disagreement(&keys, false, Some("Not a Bug"), day(10, 23), day(4, 27)).as_deref(),
            Some("Jira closed RHEL-170526 as Not a Bug on 2026-10-23")
        );
        assert_eq!(
            jira_disagreement(&keys, true, Some("Done"), day(5, 1), day(4, 27)).as_deref(),
            Some("Jira marked RHEL-170526 fixed on 2026-05-01")
        );
        assert_eq!(
            jira_disagreement(&keys, true, Some("Done"), day(4, 27), day(4, 27)),
            None
        );
        let line = stock_fix_line(
            "PackageKit-1.2.8-9.el10",
            day(4, 27).unwrap(),
            "stock commit 99e0f170 added 0001-x.patch",
            Some("Jira closed RHEL-170526 as Not a Bug on 2026-10-23"),
        );
        assert_eq!(
            line,
            "- **Stock fix**: PackageKit-1.2.8-9.el10 — in stock on 2026-04-27 (stock commit \
             99e0f170 added 0001-x.patch); Jira closed RHEL-170526 as Not a Bug on 2026-10-23"
        );
        // A refresh reads the day back from the issue.
        let body = format!("- **Release**: c10s\n{line}\n");
        assert_eq!(stock_fix_on(&body), day(4, 27));
        // An operator's line carries the day it was verified, not a fix
        // date, and is left to Jira.
        assert_eq!(
            stock_fix_on("- **Stock fix**: x-1-1.el10 — verified by salimma on 2026-09-24\n"),
            None
        );
        assert_eq!(
            jira_note("RHEL-1 was closed Not a Bug: not fixed in RHEL"),
            "JIRA (for the record): RHEL-1 was closed Not a Bug: not fixed in RHEL"
        );
    }

    /// untag and retire act on the same answer: for every kind of
    /// evidence, or none, untag's precondition passes exactly when
    /// retire's check for "landed" does. A change to either side's
    /// judgment fails here until the other follows.
    #[test]
    fn untag_and_retire_agree_on_what_landed() {
        let (c, m) = (carried(), missing());
        let cases = [
            Evidence {
                mr_state: Some("merged"),
                ..Default::default()
            },
            Evidence {
                patches: Some(&c),
                stock_nvr: Some("x-1-2.el10"),
                sig_nvr: Some("x-1-2~proposed.el10"),
                ..Default::default()
            },
            Evidence {
                patches: Some(&c),
                stock_nvr: Some("x-1-1.el10"),
                sig_nvr: Some("x-1-2~proposed.el10"),
                ..Default::default()
            },
            Evidence {
                patches: Some(&m),
                jira_fixed: Some("RHEL-1"),
                ..Default::default()
            },
            Evidence {
                stock_commit: Some("stock commit names it".into()),
                ..Default::default()
            },
            Evidence {
                jira_fixed: Some("RHEL-1"),
                ..Default::default()
            },
            Evidence::default(),
        ];
        for e in cases {
            let Decision { by, doubt, .. } = landed_by(&e);
            let landed = Landed {
                by: by.clone(),
                doubt: doubt.clone(),
                ..Default::default()
            };
            let facts = crate::retire::RetireFacts {
                landed_by: by.clone(),
                landed_doubt: doubt,
                ..Default::default()
            };
            let untag = matches!(crate::untag::precondition(&landed), Check::Pass(_));
            let retire = matches!(
                crate::retire::reason_check(crate::retire::Reason::Landed, &facts),
                Check::Pass(_)
            );
            assert_eq!(untag, retire, "untag and retire disagree on {e:?}");
            assert_eq!(untag, by.is_some());
        }
    }

    #[test]
    #[serial_test::serial]
    fn an_open_mr_whose_patch_stock_carries_is_read_from_gitlab() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let ours = "/api/v4/projects/CentOS%2Fproposed_updates%2Frpms%2Fglib2";
        let stock = "/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2Fglib2";
        let get = |at: String, body: serde_json::Value| {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
        };
        rt.block_on(async {
            get(
                format!("{ours}/merge_requests/7"),
                serde_json::json!({
                    "iid": 7, "title": "Fix RHEL-1234", "state": "opened",
                    "web_url": "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/merge_requests/7",
                    "source_branch": "c10s-RHEL-1234", "target_branch": "c10s"
                }),
            )
            .mount(&server)
            .await;
            get(
                format!("{ours}/merge_requests/7/diffs"),
                serde_json::json!([{
                    "old_path": "fix.patch", "new_path": "fix.patch", "new_file": true,
                    "diff": "@@ -0,0 +1,4 @@\n+--- a/x.c\n++++ b/x.c\n+-old\n++new\n"
                }]),
            )
            .mount(&server)
            .await;
            get(
                format!("{stock}/repository/tree"),
                serde_json::json!([
                    {"name": "x-fix.patch", "path": "x-fix.patch", "type": "blob"},
                    {"name": "glib2.spec", "path": "glib2.spec", "type": "blob"},
                    {"name": "tests", "path": "tests", "type": "tree"}
                ]),
            )
            .mount(&server)
            .await;
            Mock::given(method("GET"))
                .and(path(format!("{stock}/repository/files/x-fix.patch/raw")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_string("--- a/x.c\n+++ b/x.c\n-old\n+new\n"),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("{stock}/repository/files/glib2.spec/raw")))
                .respond_with(ResponseTemplate::new(200).set_body_string("Name: glib2\n"))
                .mount(&server)
                .await;
            // The commit that added the patch, and the branch's history.
            Mock::given(method("GET"))
                .and(path(format!("{stock}/repository/commits")))
                .and(query_param("path", "x-fix.patch"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                    {"id": "feedbeef99", "title": "Add the fix", "committed_date": "2026-06-05T10:00:00Z"}
                ])))
                .mount(&server)
                .await;
            get(
                format!("{stock}/repository/commits"),
                serde_json::json!([
                    {"id": "c0ffee1234", "title": "Fix the overflow",
                     "message": "Fix the overflow\n\nResolves: RHEL-1234\n",
                     "committed_date": "2026-06-05T10:00:00Z"}
                ]),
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
        let issue: gitlab::Issue = serde_json::from_value(serde_json::json!({
            "iid": 5, "title": "glib2: fix RHEL-1234", "state": "opened",
            "description": "- **MR**: [Fix](https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/merge_requests/7)\n",
            "web_url": "https://gitlab.com/CentOS/proposed_updates/rpms/glib2/-/issues/5",
            "labels": ["c10s"], "assignees": []
        }))
        .unwrap();
        let l = landed(
            &issue,
            "glib2",
            "c10s",
            Some("glib2-2.80-2~proposed.el10"),
            Some("glib2-2.80-3.el10"),
            JiraFacts::default(),
            true,
        );
        assert_eq!(l.mr_state.as_deref(), Some("opened"));
        assert_eq!(l.mr_title.as_deref(), Some("Fix RHEL-1234"));
        assert_eq!(l.stock_keys, ["RHEL-1234"]);
        let patches = l.patches.as_ref().unwrap();
        assert!(patches.all_carried(), "{patches:?}");
        assert_eq!(patches.matched[0].1, "x-fix.patch");
        assert!(l.by.is_some(), "{l:?}");
        assert!(l.on.is_some(), "{l:?}");
    }

    #[test]
    fn a_link_from_the_closed_mr_is_a_doubt_to_settle_never_evidence() {
        let linked = |state: &str| Replacing {
            closed: "git!32".into(),
            opened_at: None,
            linked: vec![crate::replacing::LinkedMr {
                iid: 54,
                reference: "git!54".into(),
                url: String::new(),
                title: "Update to 2.56.1".into(),
                state: state.into(),
                merged_at: None,
            }],
        };
        let alone = with_replacing(None, &linked("merged")).unwrap();
        assert!(
            alone.starts_with("nothing in stock names the change, but git!54")
                && alone.ends_with("check that it carries the change"),
            "{alone}"
        );
        let open = with_replacing(None, &linked("opened")).unwrap();
        assert!(open.ends_with("linked when git!32 was closed"), "{open}");
        let missing = Some("stock does not carry fix.patch".to_string());
        assert!(
            with_replacing(missing.clone(), &linked("merged"))
                .unwrap()
                .starts_with("stock does not carry fix.patch; git!54")
        );
        assert_eq!(
            with_replacing(missing.clone(), &Replacing::default()),
            missing
        );
        // Shown, and neither `untag` nor `retire` passes on it.
        let l = Landed {
            doubt: Some(alone.clone()),
            ..Default::default()
        };
        assert!(matches!(crate::untag::precondition(&l), Check::Fail(why) if why == alone));
    }

    #[test]
    #[serial_test::serial]
    fn a_closed_mr_s_replacement_is_read_from_gitlab() {
        use crate::replacing::tests::{closing_note, git_32, git_54};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let stock = "/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2Fgit";
        for (at, body) in [
            ("merge_requests/32", git_32()),
            ("merge_requests/32/diffs", serde_json::json!([])),
            (
                "merge_requests/32/notes",
                serde_json::json!([closing_note()]),
            ),
            (
                "merge_requests",
                serde_json::json!([git_54("merged", "c10s")]),
            ),
            (
                "repository/commits",
                serde_json::json!([{"id": "c90406d8", "title": "update to 2.56.1"}]),
            ),
        ] {
            rt.block_on(
                Mock::given(method("GET"))
                    .and(path(format!("{stock}/{at}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(body))
                    .mount(&server),
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvGuard::new(&[
            ("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri()),
            ("GITLAB_TOKEN", "test-token"),
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
        ]);
        let issue: gitlab::Issue = serde_json::from_value(serde_json::json!({
            "iid": 1, "title": "git: 2.47.3 → 2.52.1", "state": "opened",
            "description": "- **MR**: [Update](https://gitlab.com/redhat/centos-stream/rpms/git/-/merge_requests/32)\n\
                            - **JIRA**: [RHEL-306261](https://issues.redhat.com/browse/RHEL-306261)\n",
            "web_url": "https://gitlab.com/CentOS/proposed_updates/rpms/git/-/issues/1",
            "labels": ["c10s"], "assignees": []
        }))
        .unwrap();
        let ask = |fixed| {
            let jira = JiraFacts { fixed, on: None };
            landed(&issue, "git", "c10s", None, None, jira, true)
        };
        let l = ask(None);
        assert_eq!(l.by, None);
        assert!(l.doubt.as_deref().unwrap().contains("git!54"), "{l:?}");
        assert_eq!(l.replacing.merged().map(|m| m.iid), Some(54));
        // Settled by Jira, it is not looked for.
        assert!(ask(Some("RHEL-306261 — Done-Errata")).replacing.is_empty());
    }
}
