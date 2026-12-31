// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Thin wrapper around [`sandogasa_jira`] for the Red Hat JIRA
//! (`https://redhat.atlassian.net`).
//! Loads the credentials from config if present; otherwise falls
//! back to anonymous access (which works for public issues).
//!
//! Also owns the blocking wrappers every subcommand uses to look
//! up an issue from synchronous code.

use sandogasa_config::jira_login::{self, FileToken, FromEnv, Login};

use crate::utils::Check;

/// The command that sets up the Jira login, as a warning names it.
const SET_UP: &str = "cpu-sig-tracker config";

/// Build a JIRA client, loading optional credentials from the
/// environment (`JIRA_EMAIL` and `JIRA_TOKEN`) or the local config.
/// Base URL comes from [`crate::utils::jira_base`] so tests can
/// point it at a mock server.
pub async fn client() -> Result<sandogasa_jira::JiraClient, String> {
    let (email, token) = credentials();
    with_credentials(email, token).await
}

/// Whether [`client`] has credentials to log in with, so a search that
/// finds nothing can say whom it searched as.
pub fn logged_in() -> bool {
    credentials().1.is_some()
}

/// The login, as `cbspkg` reads it: `JIRA_EMAIL`, else the config's
/// email (or the one the sandogasa tools share, #259); `JIRA_TOKEN`,
/// else the keyring's token for that email (#79), else the file's. An
/// empty variable counts as unset.
///
/// Red Hat's Jira, on Atlassian Cloud, takes a token only with the
/// email of its account, so there [`jira_login::cloud`] decides:
/// `JIRA_TOKEN` counts only beside `JIRA_EMAIL`, the file's token only
/// for the email saved with it, and with no email there is no token
/// (#478). What that leaves out is in [`Login::unused`].
fn login() -> Login {
    let env = FromEnv::read();
    let jira = crate::config::load().ok().and_then(|c| c.jira);
    let site = crate::utils::jira_base();
    if jira_login::on_cloud(&site) {
        // The email the file's token was saved with: the tool's own,
        // or the shared one once `config` has moved it there.
        let saved = sandogasa_config::identity::resolve(
            &sandogasa_config::identity::JIRA_EMAIL,
            &crate::config::jira_host(),
            jira.as_ref().and_then(|j| j.email.as_deref()).unwrap_or(""),
        );
        return jira_login::cloud(
            crate::secrets::keyring(),
            &site,
            &env,
            saved.as_deref(),
            FileToken::read(&crate::config::config_file(), &site).as_ref(),
        );
    }
    // A self-hosted Jira takes a personal access token alone.
    let email = env
        .email()
        .map(str::to_string)
        .or_else(|| crate::config::jira_email(jira.as_ref()));
    if let Some(token) = env.token() {
        return Login::new(email, Some(token.to_string()));
    }
    if jira.is_none() && email.is_none() {
        return Login::new(None, None);
    }
    let token = sandogasa_config::secret::resolve(
        crate::secrets::keyring(),
        None,
        &crate::secrets::jira(email.as_deref()),
        jira.as_ref().map(|j| j.access_token.as_str()),
    );
    Login::new(email, token)
}

/// The command that gives the tool a login: a plain `config` leaves a
/// Jira that was turned off for it as it is.
fn set_up() -> &'static str {
    let jira = crate::config::load().ok().and_then(|c| c.jira);
    match jira.is_some_and(|j| j.access_token == sandogasa_config::secret::OFF) {
        true => "cpu-sig-tracker config --all",
        false => SET_UP,
    }
}

/// The email and token [`client`] logs in with. A token [`login`]
/// found and left unused is warned about, once in a run however often
/// the login is read.
fn credentials() -> (Option<String>, Option<String>) {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let login = login();
    if !login.unused.is_empty() {
        WARNED.call_once(|| {
            for warning in login.warnings(&crate::utils::jira_base(), Some(set_up())) {
                eprintln!("warning: {warning}");
            }
        });
    }
    (login.email, login.token)
}

/// A client for [`crate::utils::jira_base`] logged in with `email` and
/// `token`, the way [`sandogasa_jira::JiraClient::for_site`] does: an
/// Atlassian Cloud token through the site's gateway, a self-hosted
/// token as a bearer, or anonymously.
pub async fn with_credentials(
    email: Option<String>,
    token: Option<String>,
) -> Result<sandogasa_jira::JiraClient, String> {
    sandogasa_jira::JiraClient::for_site(&crate::utils::jira_base(), email, token).await
}

/// Who the credentials belong to, blocking on the shared runtime;
/// `Err` carries the failure rendered for a message, with a 401
/// named as a rejected token.
pub fn whoami(email: Option<String>, token: String) -> Result<sandogasa_jira::Myself, String> {
    sandogasa_cli::block_on(async {
        with_credentials(email, Some(token))
            .await?
            .myself()
            .await
            .map_err(|e| {
                if e.status().is_some_and(|s| s.as_u16() == 401) {
                    "JIRA rejected the credentials (401; a scoped token needs read:jira-user)"
                        .to_string()
                } else {
                    e.to_string()
                }
            })
    })
    .and_then(|r| r)
}

/// Why a [`fetch`] failed, with the underlying error rendered to
/// a string so callers can word their own messages.
pub enum FetchError {
    /// The one-shot tokio runtime could not be created.
    Runtime(String),
    /// The HTTP lookup itself failed.
    Lookup(String),
}

/// Fetch a JIRA issue by key, blocking on the shared runtime.
/// `Ok(None)` means JIRA answered but the issue is not visible
/// (private or missing).
pub fn fetch(key: &str, verbose: bool) -> Result<Option<sandogasa_jira::Issue>, FetchError> {
    if verbose {
        eprintln!("[cpu-sig-tracker] fetching JIRA {key}");
    }
    sandogasa_cli::runtime::runtime()
        .map_err(FetchError::Runtime)?
        .block_on(async {
            client()
                .await
                .map_err(FetchError::Lookup)?
                .issue(key)
                .await
                .map_err(|e| FetchError::Lookup(e.to_string()))
        })
}

/// Warn-and-continue variant of [`fetch`]: prints a warning on
/// stderr and returns `None` on any failure.
pub fn fetch_or_warn(key: &str, verbose: bool) -> Option<sandogasa_jira::Issue> {
    match fetch(key, verbose) {
        Ok(Some(issue)) => Some(issue),
        Ok(None) => {
            eprintln!("warning: JIRA {key} not found or not visible");
            None
        }
        Err(FetchError::Runtime(e)) => {
            eprintln!("warning: could not start tokio runtime for JIRA lookup: {e}");
            None
        }
        Err(FetchError::Lookup(e)) => {
            eprintln!("warning: JIRA {key} lookup failed: {e}");
            None
        }
    }
}

/// How many restricted issues' neighbors are looked for at once.
const RESTRICTED_JOBS: usize = 4;

/// A RHEL issue this account cannot read, and when it was filed, by the
/// nearest issues it can ([`sandogasa_jira::JiraClient::filed_between`]).
///
/// Displayed as `RHEL-300046 (restricted, filed between 2026-11-03
/// 17:21 and 18:58 UTC)`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Restricted {
    pub key: String,
    /// RFC 3339, UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filed_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filed_before: Option<String>,
    #[serde(skip)]
    filed: Option<sandogasa_jira::FiledBetween>,
}

impl Restricted {
    pub fn new(key: String, filed: Option<sandogasa_jira::FiledBetween>) -> Self {
        let text = |t: Option<chrono::DateTime<chrono::Utc>>| {
            t.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        };
        Restricted {
            key,
            filed_after: text(filed.and_then(|f| f.after)),
            filed_before: text(filed.and_then(|f| f.before)),
            filed,
        }
    }
}

impl std::fmt::Display for Restricted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.filed {
            Some(when) => write!(f, "{} (restricted, filed {when})", self.key),
            None => write!(f, "{} (restricted)", self.key),
        }
    }
}

/// The RHEL issues `text` names, each once, in order. One or two
/// digits are a release (`RHEL-10`, `RHEL-9.6`), not an issue.
pub fn rhel_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for (i, _) in text.match_indices("RHEL-") {
        let digits: String = text[i + 5..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let key = format!("RHEL-{digits}");
        if digits.len() > 2 && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Those of `keys` this account cannot read, with when each was filed.
/// One query finds those that can be read; the others are asked for one
/// by one, as an issue moved to another project answers the query under
/// its new key. None, with a warning, when Jira cannot be asked.
pub fn restricted(keys: &[String], verbose: bool) -> Vec<Restricted> {
    if keys.is_empty() {
        return Vec::new();
    }
    if verbose {
        eprintln!(
            "[cpu-sig-tracker] looking for restricted issues among {}",
            keys.join(", ")
        );
    }
    sandogasa_cli::block_on(find_restricted(keys.to_vec()))
        .and_then(|r| r)
        .unwrap_or_else(|e| {
            eprintln!("warning: cannot tell which RHEL issues are restricted: {e}");
            Vec::new()
        })
}

async fn find_restricted(keys: Vec<String>) -> Result<Vec<Restricted>, String> {
    let client = std::sync::Arc::new(client().await?);
    let readable: Vec<String> = client
        .search(
            &format!("key in ({})", keys.join(", ")),
            &["status", "summary"],
            keys.len(),
        )
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|i| i.key)
        .collect();
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(RESTRICTED_JOBS));
    let tasks: Vec<_> = keys
        .into_iter()
        .filter(|k| !readable.contains(k))
        .map(|key| {
            let (client, permits) = (client.clone(), permits.clone());
            tokio::spawn(async move {
                let _permit = permits.acquire_owned().await;
                match client.issue(&key).await {
                    Ok(None) => {}
                    Ok(Some(_)) => return None,
                    Err(e) => {
                        eprintln!("warning: cannot tell whether {key} is restricted: {e}");
                        return None;
                    }
                }
                let filed = client.filed_between(&key).await.unwrap_or_else(|e| {
                    eprintln!("warning: cannot estimate when {key} was filed: {e}");
                    None
                });
                Some(Restricted::new(key, filed))
            })
        })
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for task in tasks {
        out.extend(task.await.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Outcome of the JIRA-resolved precondition check, plus details
/// extracted from the fetch for use downstream (resolution name
/// → GitLab status, resolution date → due_date).
pub struct JiraCheck {
    pub check: Check,
    pub resolution_name: Option<String>,
    pub resolution_date: Option<chrono::NaiveDate>,
    /// Whether Jira shows a fix ([`Verdict::Fixed`]), the one thing
    /// that says the change reached RHEL.
    pub fixed: bool,
    /// Whether Red Hat said no ([`Verdict::Declined`]).
    pub declined: bool,
    /// Whether the issue was closed with no sign of a fix
    /// ([`Verdict::Unverified`]): no answer, rather than a no.
    pub unanswered: bool,
}

/// What a RHEL issue's resolution says about the change it asks for
/// (#87). Only [`Verdict::Fixed`] means the fix shipped: an issue can
/// be closed `Done` for inactivity, with nothing fixed.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Still open, in this status.
    Open(String),
    /// A resolution meaning fixed, with the releases the fix is in.
    Fixed {
        resolution: String,
        fix_versions: Vec<String>,
    },
    /// Closed with a resolution meaning fixed, but no fix version:
    /// nothing says a fix was planned for any release, as for an issue
    /// closed because nobody worked on it.
    Unverified(String),
    /// Closed without a fix: `Won't Do`, `Not a Bug`, `Obsolete`, ….
    Declined(String),
    /// Closed as a duplicate, of the issue named when it is visible; the
    /// duplicated issue's verdict is what counts.
    Duplicate(Option<String>),
}

/// The resolutions Red Hat's Jira uses for a fix.
fn means_fixed(resolution: &str) -> bool {
    matches!(
        resolution,
        "Done"
            | "Done-Errata"
            | "Errata"
            | "Fixed"
            | "Resolved"
            | "Current Release"
            | "Next Release"
    )
}

/// An issue's [`Verdict`], from its status, resolution, fix versions
/// and links.
pub fn verdict_of(issue: &sandogasa_jira::Issue) -> Verdict {
    match issue.resolution() {
        None => Verdict::Open(issue.status().to_string()),
        Some("Duplicate") => Verdict::Duplicate(issue.duplicate_of().map(str::to_string)),
        Some(r) if means_fixed(r) => {
            let fix_versions: Vec<String> = issue
                .fix_versions()
                .into_iter()
                .map(str::to_string)
                .collect();
            // `Done-Errata` names the erratum that shipped the fix, so it
            // stands on its own (RHEL-170528, PackageKit c9s, has no fix
            // version); a plain `Done` needs one to be told apart from
            // an issue closed for inactivity.
            if fix_versions.is_empty() && r != "Done-Errata" {
                Verdict::Unverified(r.to_string())
            } else {
                Verdict::Fixed {
                    resolution: r.to_string(),
                    fix_versions,
                }
            }
        }
        Some(r) => Verdict::Declined(r.to_string()),
    }
}

/// How a check reports `key`'s verdict: passed only for a fix.
pub fn verdict_check(key: &str, verdict: &Verdict) -> Check {
    match verdict {
        Verdict::Fixed {
            resolution,
            fix_versions,
        } if fix_versions.is_empty() => Check::Pass(format!("{key} — {resolution}")),
        Verdict::Fixed {
            resolution,
            fix_versions,
        } => Check::Pass(format!(
            "{key} — {resolution}, fixed in {}",
            fix_versions.join(", ")
        )),
        Verdict::Open(status) => Check::Fail(format!("{key} is {status} (not resolved)")),
        Verdict::Unverified(resolution) => Check::Fail(format!(
            "{key} was closed {resolution} without a fix version: nothing says a fix \
             shipped (closed for inactivity?); check stock for the change"
        )),
        Verdict::Declined(resolution) => {
            Check::Fail(format!("{key} was closed {resolution}: not fixed in RHEL"))
        }
        Verdict::Duplicate(Some(of)) => {
            Check::Skipped(format!("{key} duplicates {of}, which could not be read"))
        }
        Verdict::Duplicate(None) => Check::Skipped(format!(
            "{key} is a duplicate of an issue this account cannot see"
        )),
    }
}

/// Whether every RHEL issue an update resolves is resolved (#86):
/// [`check_resolved`] for each, combined by [`combine_checks`]. No
/// keys is `Skipped`, as for one missing key.
pub fn check_all_resolved(keys: &[String], verbose: bool) -> JiraCheck {
    if keys.is_empty() {
        return check_resolved(None, verbose);
    }
    combine_checks(
        keys.iter()
            .map(|k| check_resolved(Some(k), verbose))
            .collect(),
    )
}

/// Several issues' checks as one: a failure if any is unresolved (the
/// failures named), skipped if any could not be read, passed only when
/// all are resolved. The resolution is a fix only when every one is
/// (otherwise the first that is not, so the work item reads Won't do
/// rather than Done for an update partly declined), and the date the
/// latest, when the last of them was resolved.
pub fn combine_checks(checks: Vec<JiraCheck>) -> JiraCheck {
    if checks.len() == 1 {
        return checks.into_iter().next().expect("one check");
    }
    let details = |pick: fn(&Check) -> bool| -> String {
        checks
            .iter()
            .filter(|c| pick(&c.check))
            .map(|c| c.check.detail().to_string())
            .collect::<Vec<_>>()
            .join("; ")
    };
    let check = if checks.iter().any(|c| matches!(c.check, Check::Fail(_))) {
        Check::Fail(details(|c| matches!(c, Check::Fail(_))))
    } else if checks.iter().any(|c| matches!(c.check, Check::Skipped(_))) {
        Check::Skipped(details(|c| matches!(c, Check::Skipped(_))))
    } else {
        Check::Pass(details(|_| true))
    };
    let resolved = matches!(check, Check::Pass(_));
    let is_fix = |r: &str| matches!(r, "Done" | "Fixed" | "Resolved");
    let resolution_name = resolved
        .then(|| {
            checks
                .iter()
                .filter_map(|c| c.resolution_name.clone())
                .find(|r| !is_fix(r))
                .or_else(|| checks.iter().find_map(|c| c.resolution_name.clone()))
        })
        .flatten();
    let resolution_date = resolved
        .then(|| checks.iter().filter_map(|c| c.resolution_date).max())
        .flatten();
    JiraCheck {
        check,
        resolution_name,
        resolution_date,
        fixed: checks.iter().all(|c| c.fixed),
        declined: checks.iter().all(|c| c.declined),
        unanswered: checks.iter().all(|c| c.unanswered),
    }
}

/// Check whether the JIRA issue behind `jira_key` is resolved.
/// A missing key or a failed fetch is `Skipped`; an unresolved
/// issue is `Fail`.
pub fn check_resolved(jira_key: Option<&str>, verbose: bool) -> JiraCheck {
    fn skipped(detail: String) -> JiraCheck {
        JiraCheck {
            check: Check::Skipped(detail),
            resolution_name: None,
            resolution_date: None,
            fixed: false,
            declined: false,
            unanswered: false,
        }
    }
    let Some(key) = jira_key else {
        return skipped("no JIRA key found in issue body".to_string());
    };
    let issue = match fetch(key, verbose) {
        Ok(Some(issue)) => issue,
        Ok(None) => return skipped(format!("JIRA {key} not visible")),
        Err(FetchError::Runtime(e)) => return skipped(format!("tokio runtime init failed: {e}")),
        Err(FetchError::Lookup(e)) => return skipped(format!("JIRA {key} fetch failed: {e}")),
    };
    // A duplicate stands or falls with the issue it duplicates, one
    // link deep, when that one is visible.
    let (judged, verdict) = match verdict_of(&issue) {
        Verdict::Duplicate(Some(of)) => match fetch(&of, verbose) {
            Ok(Some(original)) => {
                let v = verdict_of(&original);
                let check = verdict_check(&of, &v);
                let check = match check {
                    Check::Pass(d) => Check::Pass(format!("{key} duplicates {d}")),
                    Check::Fail(d) => Check::Fail(format!("{key} duplicates {d}")),
                    Check::Skipped(d) => Check::Skipped(format!("{key} duplicates {d}")),
                };
                return JiraCheck {
                    fixed: matches!(v, Verdict::Fixed { .. }),
                    declined: matches!(v, Verdict::Declined(_)),
                    unanswered: matches!(v, Verdict::Unverified(_)),
                    resolution_name: original.resolution().map(str::to_string),
                    resolution_date: original.resolution_date(),
                    check,
                };
            }
            _ => (&issue, Verdict::Duplicate(Some(of))),
        },
        v => (&issue, v),
    };
    JiraCheck {
        check: verdict_check(key, &verdict),
        fixed: matches!(verdict, Verdict::Fixed { .. }),
        declined: matches!(verdict, Verdict::Declined(_)),
        unanswered: matches!(verdict, Verdict::Unverified(_)),
        resolution_name: judged.resolution().map(str::to_string),
        resolution_date: judged.resolution_date(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(check: Check, resolution: Option<&str>, day: Option<u32>) -> JiraCheck {
        JiraCheck {
            fixed: matches!(check, Check::Pass(_)),
            declined: false,
            unanswered: false,
            check,
            resolution_name: resolution.map(str::to_string),
            resolution_date: day.and_then(|d| chrono::NaiveDate::from_ymd_opt(2026, 12, d)),
        }
    }

    /// An issue as Jira answers for it.
    fn issue(
        resolution: Option<&str>,
        fix_versions: &[&str],
        links: serde_json::Value,
    ) -> sandogasa_jira::Issue {
        serde_json::from_value(serde_json::json!({
            "key": "RHEL-1",
            "fields": {
                "summary": "s",
                "status": {"name": if resolution.is_some() { "Closed" } else { "New" }},
                "resolution": resolution.map(|r| serde_json::json!({"name": r})),
                "fixVersions": fix_versions.iter().map(|v| serde_json::json!({"name": v})).collect::<Vec<_>>(),
                "issuelinks": links,
            }
        }))
        .unwrap()
    }

    #[test]
    fn only_a_resolution_with_a_fix_version_is_a_fix() {
        let none = serde_json::json!([]);
        // RHEL-186589: worked, Done in rhel-10.3.
        assert_eq!(
            verdict_of(&issue(Some("Done"), &["rhel-10.3"], none.clone())),
            Verdict::Fixed {
                resolution: "Done".into(),
                fix_versions: vec!["rhel-10.3".into()],
            }
        );
        // RHEL-123605/123606 (blktrace): New -> Closed Done, no version.
        let blktrace = verdict_of(&issue(Some("Done"), &[], none.clone()));
        assert_eq!(blktrace, Verdict::Unverified("Done".into()));
        assert!(matches!(
            verdict_check("RHEL-123606", &blktrace),
            Check::Fail(d) if d.contains("without a fix version")
        ));
        // RHEL-170528 (PackageKit c9s): Done-Errata names the erratum.
        assert_eq!(
            verdict_of(&issue(Some("Done-Errata"), &[], none.clone())),
            Verdict::Fixed {
                resolution: "Done-Errata".into(),
                fix_versions: vec![],
            }
        );
        // RHEL-170526 (PackageKit c10s): Not a Bug.
        assert_eq!(
            verdict_of(&issue(Some("Not a Bug"), &[], none.clone())),
            Verdict::Declined("Not a Bug".into())
        );
        // RHEL-83280 (freetype): a duplicate of a restricted issue.
        assert_eq!(
            verdict_of(&issue(Some("Duplicate"), &[], none.clone())),
            Verdict::Duplicate(None)
        );
        assert_eq!(
            verdict_of(&issue(
                Some("Duplicate"),
                &[],
                serde_json::json!([{"type": {"name": "Duplicate"}, "outwardIssue": {"key": "RHEL-2"}}])
            )),
            Verdict::Duplicate(Some("RHEL-2".into()))
        );
        assert_eq!(
            verdict_of(&issue(None, &[], none)),
            Verdict::Open("New".into())
        );
        assert!(matches!(
            verdict_check("RHEL-1", &Verdict::Duplicate(None)),
            Check::Skipped(_)
        ));
    }

    #[test]
    fn several_issues_pass_only_when_every_one_is_resolved() {
        let done = |key: &str, day| {
            checked(
                Check::Pass(format!("{key} — Closed (Done)")),
                Some("Done"),
                Some(day),
            )
        };
        let all = combine_checks(vec![done("RHEL-1", 1), done("RHEL-2", 9)]);
        assert!(
            matches!(&all.check, Check::Pass(d) if d.contains("RHEL-1") && d.contains("RHEL-2"))
        );
        assert_eq!(all.resolution_name.as_deref(), Some("Done"));
        assert_eq!(
            all.resolution_date,
            chrono::NaiveDate::from_ymd_opt(2026, 12, 9)
        );

        // One still open: the update is not resolved, and says which.
        let one_open = combine_checks(vec![
            done("RHEL-1", 1),
            checked(
                Check::Fail("RHEL-2 is New (not resolved)".into()),
                None,
                None,
            ),
        ]);
        assert!(matches!(&one_open.check, Check::Fail(d) if d == "RHEL-2 is New (not resolved)"));
        assert_eq!(one_open.resolution_date, None);

        // One declined: resolved, but not as a fix.
        let declined = combine_checks(vec![
            done("RHEL-1", 1),
            checked(
                Check::Pass("RHEL-2 — Closed (Won't Do)".into()),
                Some("Won't Do"),
                Some(3),
            ),
        ]);
        assert_eq!(declined.resolution_name.as_deref(), Some("Won't Do"));

        // One unreadable: neither passed nor failed.
        let unread = combine_checks(vec![
            done("RHEL-1", 1),
            checked(Check::Skipped("JIRA RHEL-2 not visible".into()), None, None),
        ]);
        assert!(matches!(unread.check, Check::Skipped(_)));
    }

    /// The login, as `cbspkg` reads it: the shared email with the
    /// keyring's token, each overridden by its variable, an empty one
    /// counting as unset.
    #[test]
    #[serial_test::serial]
    fn the_login_is_the_shared_one_each_part_overridden_by_its_variable() {
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_JIRA_BASE", "https://jira.login.test"),
            ("JIRA_TOKEN", ""),
            ("JIRA_EMAIL", ""),
        ]);
        assert_eq!(credentials(), (None, None));
        assert!(!logged_in());
        std::fs::create_dir_all(dir.path().join("sandogasa")).unwrap();
        std::fs::write(
            dir.path().join("sandogasa/config.toml"),
            "[jira.\"jira.login.test\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        let entry = crate::secrets::jira(Some("me@example.com"));
        crate::secrets::keyring()
            .store(&entry, "in-keyring")
            .unwrap();
        // Cleared however the test ends, so no later test logs in.
        struct Cleared(sandogasa_config::secret::SecretRef);
        impl Drop for Cleared {
            fn drop(&mut self) {
                let _ = crate::secrets::keyring().clear(&self.0);
            }
        }
        let _cleared = Cleared(entry.clone());
        assert_eq!(
            credentials(),
            (Some("me@example.com".into()), Some("in-keyring".into()))
        );
        {
            // A token alone keeps the shared email.
            let _token = crate::test_support::EnvGuard::new(&[("JIRA_TOKEN", "in-env")]);
            assert_eq!(
                credentials(),
                (Some("me@example.com".into()), Some("in-env".into()))
            );
        }
        let _email = crate::test_support::EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
        assert_eq!(credentials().0.as_deref(), Some("ci@example.com"));
    }

    /// Red Hat's Jira takes a token only with the email of its account,
    /// so one found without that email is left unused: paired with
    /// another account's, the login is refused as if the token had
    /// expired (#478).
    #[test]
    #[serial_test::serial]
    fn on_red_hats_jira_a_token_goes_only_with_its_accounts_email() {
        use crate::test_support::EnvGuard;
        use sandogasa_config::jira_login::Unused;
        let dir = tempfile::tempdir().unwrap();
        let _env = EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_JIRA_BASE", sandogasa_jira::SITE),
            ("JIRA_TOKEN", ""),
            ("JIRA_EMAIL", ""),
        ]);
        let keyring = crate::secrets::keyring();
        let entry = crate::secrets::jira(Some("ci@example.com"));
        keyring.clear(&crate::secrets::jira(None)).unwrap();
        // The tool's own file, as `config` writes it without a keyring.
        let own = dir.path().join("cpu-sig-tracker/config.toml");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(
            &own,
            "[jira]\nemail = \"me@example.com\"\naccess_token = \"in-file\"\n",
        )
        .unwrap();
        let mine = (
            Some("me@example.com".to_string()),
            Some("in-file".to_string()),
        );
        assert_eq!(credentials(), mine);
        assert!(login().unused.is_empty());
        {
            // JIRA_TOKEN alone may be another Jira's: the saved login
            // is the one used.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "elsewhere")]);
            assert_eq!(credentials(), mine);
            assert_eq!(login().unused, [Unused::EnvToken]);
        }
        {
            // JIRA_EMAIL alone names another account than the one the
            // file's token was saved for.
            let _email = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
            let found = login();
            assert_eq!(found.email.as_deref(), Some("ci@example.com"));
            assert_eq!(found.token, None);
            assert_eq!(
                found.unused,
                [Unused::FileToken {
                    saved: "me@example.com".into(),
                    used: "ci@example.com".into(),
                    from_env: true,
                }]
            );
            assert!(!logged_in());
            // That account's own token, in the keyring, is its login.
            keyring.store(&entry, "in-keyring").unwrap();
            assert_eq!(login().token.as_deref(), Some("in-keyring"));
            assert!(login().unused.is_empty());
            keyring.clear(&entry).unwrap();
            // And the two variables together are one.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "given")]);
            assert_eq!(
                credentials(),
                (Some("ci@example.com".into()), Some("given".into()))
            );
            assert!(login().unused.is_empty());
        }
        // `config` alone would leave a Jira turned off as it is.
        assert_eq!(set_up(), "cpu-sig-tracker config");
        std::fs::write(&own, "[jira]\naccess_token = \"-\"\n").unwrap();
        assert_eq!(set_up(), "cpu-sig-tracker config --all");
        // A token with no email saved is nobody's: sent alone, such a
        // site would answer 403.
        std::fs::write(&own, "[jira]\naccess_token = \"in-file\"\n").unwrap();
        assert_eq!(credentials(), (None, None));
        assert_eq!(login().unused, [Unused::FileTokenAlone]);
        // Once `config` has moved the email to the file the tools
        // share, that is the one the token was saved with.
        std::fs::create_dir_all(dir.path().join("sandogasa")).unwrap();
        std::fs::write(
            dir.path().join("sandogasa/config.toml"),
            "[jira.\"redhat.atlassian.net\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        assert_eq!(credentials(), mine);
        assert!(login().unused.is_empty());
        let _email = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
        assert_eq!(credentials(), (Some("ci@example.com".into()), None));
    }

    /// Against a Jira that knows the token: who it is, an issue that is
    /// not there, one that fails, and a token it refuses.
    #[test]
    #[serial_test::serial]
    fn lookups_against_jira_say_what_went_wrong() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("GET"))
                .and(path("/rest/api/2/myself"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"displayName": "Me"})),
                )
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/RHEL-404"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/issue/RHEL-500"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&server)
                .await;
        });
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
            ("JIRA_TOKEN", "pat"),
            ("JIRA_EMAIL", ""),
        ]);
        assert_eq!(whoami(None, "pat".into()).unwrap().display_name, "Me");
        assert!(fetch_or_warn("RHEL-404", true).is_none());
        assert!(fetch_or_warn("RHEL-500", false).is_none());
        let skipped = |c: JiraCheck| match c.check {
            Check::Skipped(d) => d,
            _ => panic!("expected a skip"),
        };
        assert_eq!(
            skipped(check_resolved(None, false)),
            "no JIRA key found in issue body"
        );
        assert_eq!(
            skipped(check_resolved(Some("RHEL-404"), false)),
            "JIRA RHEL-404 not visible"
        );
        assert!(skipped(check_resolved(Some("RHEL-500"), false)).contains("RHEL-500 fetch failed"));

        // A refused token is named as one.
        rt.block_on(async {
            server.reset().await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/myself"))
                .respond_with(ResponseTemplate::new(401))
                .mount(&server)
                .await;
        });
        let err = whoami(None, "pat".into()).unwrap_err();
        assert!(err.contains("rejected the credentials (401"), "{err}");
    }

    #[test]
    fn rhel_issues_are_read_from_a_commit_message() {
        assert_eq!(
            rhel_keys(
                "update\n\nResolves: RHEL-327702, RHEL-313534,RHEL-327702\nRHEL-x, RHEL-10, RHEL-9.6"
            ),
            ["RHEL-327702", "RHEL-313534"]
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_restricted_issue_is_dated_by_the_issues_around_it() {
        use wiremock::matchers::{method, query_param, query_param_contains};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let issue = |key: &str, created: &str| {
            serde_json::json!({"key": key, "fields":
                {"summary": "", "status": {"name": ""}, "created": created}})
        };
        let answer = |issues: Vec<serde_json::Value>| {
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"issues": issues, "isLast": true}))
        };
        rt.block_on(async {
            Mock::given(method("GET"))
                .and(query_param("jql", "key in (RHEL-300037, RHEL-300046)"))
                .respond_with(answer(vec![issue("RHEL-300037", "")]))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(query_param_contains("jql", "RHEL-300045"))
                .respond_with(answer(vec![
                    issue("RHEL-300037", "2026-11-03T17:21:00.491+0000"),
                    issue("RHEL-300068", "2026-11-03T18:58:24.991+0000"),
                ]))
                .expect(1)
                .mount(&server)
                .await;
        });
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvGuard::new(&[
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
            ("XDG_CONFIG_HOME", &dir.path().to_string_lossy()),
            ("JIRA_EMAIL", ""),
            ("JIRA_TOKEN", ""),
        ]);
        let keys = |k: &[&str]| k.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        let found = restricted(&keys(&["RHEL-300037", "RHEL-300046"]), true);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].to_string(),
            "RHEL-300046 (restricted, filed between 2026-11-03 17:21 and 18:58 UTC)"
        );
        assert_eq!(
            serde_json::to_value(&found[0]).unwrap(),
            serde_json::json!({"key": "RHEL-300046",
                "filed_after": "2026-11-03T17:21:00Z", "filed_before": "2026-11-03T18:58:24Z"})
        );
        assert_eq!(
            Restricted::new("RHEL-1".into(), None).to_string(),
            "RHEL-1 (restricted)"
        );
        // One moved away can be read, one whose neighbors cannot be
        // asked for is listed undated, and one Jira fails on is not.
        rt.block_on(async {
            for (key, answer) in [
                (
                    "RHEL-400",
                    ResponseTemplate::new(200).set_body_json(issue("OTHER-1", "")),
                ),
                ("RHEL-600", ResponseTemplate::new(400)),
            ] {
                Mock::given(method("GET"))
                    .and(wiremock::matchers::path(format!("/rest/api/2/issue/{key}")))
                    .respond_with(answer)
                    .mount(&server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(query_param("jql", "key in (RHEL-400, RHEL-500, RHEL-600)"))
                .respond_with(answer(vec![issue("OTHER-1", "")]))
                .mount(&server)
                .await;
        });
        assert_eq!(
            restricted(&keys(&["RHEL-400", "RHEL-500", "RHEL-600"]), true),
            [Restricted::new("RHEL-500".into(), None)]
        );
        // Nothing to ask, and a query Jira refuses.
        assert!(restricted(&[], true).is_empty());
        assert!(restricted(&keys(&["RHEL-9"]), true).is_empty());
    }
}
