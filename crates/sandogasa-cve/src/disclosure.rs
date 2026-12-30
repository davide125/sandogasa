// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether a CVE is public yet.
//!
//! An embargo ends with public disclosure, so that is what is asked,
//! from sources anyone can read, rather than whether a Jira issue can be
//! read anonymously, which says nothing either way: Red Hat Product
//! Security's CVE trackers stay restricted after the CVE is public
//! (RHEL-83109 answers 404), and an embargoed issue is unreadable to us
//! logged in or not. A CVE is public when Red Hat's security data has it
//! with a `public_date` that has passed, or, when Red Hat has no record,
//! cve.org has published one. cve.org is where a CVE is published, and
//! NVD copies its records from there, so NVD is asked only when cve.org
//! does not answer. A source that cannot be reached is not an answer:
//! [`record`] fails with which source and why, and the caller decides
//! what an unanswered question means for it.
//!
//! The sources are asked directly, not through [`crate::sources::Sources`],
//! which gives a 404 as `None`, the same as no answer: here an id that is
//! only reserved has to be told apart from a source that is down.

use std::fmt;

use chrono::{DateTime, Utc};

use crate::sources::Endpoints;

/// What the sources say of a CVE: the answer of [`record`]. It may gain
/// a state, so a `match` on it needs a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Record {
    /// Disclosed.
    Public,
    /// Known to Red Hat, with a disclosure date still to come, or none
    /// stated.
    Pending,
    /// No source has a record of it: an id that is reserved and not
    /// published yet, or one that was never assigned.
    Missing,
}

impl Record {
    /// Whether the CVE is public. Neither other state is: both leave
    /// its details out of what anyone can read.
    pub fn is_public(self) -> bool {
        self == Record::Public
    }
}

/// What went wrong asking one source about a CVE.
#[derive(Debug)]
#[non_exhaustive]
pub enum Failure {
    /// It could not be reached, after the retries.
    Unreachable(reqwest::Error),
    /// It answered, and the answer could not be read to its end.
    Unread(reqwest::Error),
    /// It answered with this HTTP status, which says nothing of the
    /// CVE: 503 from a source under load, 403 from one that refuses
    /// the client.
    Status(u16),
    /// It answered with this HTTP status and a body that is neither a
    /// record nor its own word that it has none: a proxy's page, a
    /// path that moved.
    NotAnAnswer(u16),
}

impl fmt::Display for Failure {
    /// What the source did, for a caller that names the source itself.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Unreachable(e) => write!(f, "could not be reached: {e}"),
            Failure::Unread(e) => write!(f, "sent an answer that could not be read: {e}"),
            Failure::Status(status) => write!(f, "answered HTTP {status}"),
            Failure::NotAnAnswer(status) => write!(
                f,
                "answered HTTP {status} with neither a record nor its word that it has none"
            ),
        }
    }
}

/// Why no source said whether a CVE is public: which were asked, and
/// what each failed at.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Red Hat's security data, whose record decides when it has one,
    /// gave no answer, so no other source was asked.
    RedHat {
        /// The CVE asked about.
        cve: String,
        why: Failure,
    },
    /// Red Hat has no record of the CVE, and neither cve.org nor NVD,
    /// asked in its place, gave an answer.
    CveOrgAndNvd {
        /// The CVE asked about.
        cve: String,
        cveorg: Failure,
        nvd: Failure,
    },
}

/// What the sources say of `cve`: Red Hat's record decides when there
/// is one, cve.org's otherwise, and NVD's when cve.org does not answer.
/// An error when no source can be reached, after the workspace's usual
/// retries: NVD in particular answers 503 under load. The sources are
/// asked at `endpoints`, which a test points at a local server.
pub async fn record(
    http: &reqwest::Client,
    cve: &str,
    endpoints: &Endpoints,
) -> Result<Record, Error> {
    record_with(http, cve, endpoints, &sandogasa_cli::retry::Policy::DEFAULT).await
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::RedHat { cve, why } => f.write_str(&told(&REDHAT, cve, why)),
            Error::CveOrgAndNvd { cve, cveorg, nvd } => write!(
                f,
                "{}, and {}",
                told(&CVEORG, cve, cveorg),
                told(&NVD_SOURCE, cve, nvd)
            ),
        }
    }
}

impl std::error::Error for Error {
    /// The request that failed, when one did: NVD's, or else cve.org's.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let failed = match self {
            Error::RedHat { why, .. } => request_of(why),
            Error::CveOrgAndNvd { cveorg, nvd, .. } => request_of(nvd).or(request_of(cveorg)),
        };
        failed.map(|e| e as &(dyn std::error::Error + 'static))
    }
}

/// NVD's API, the one [`Endpoints::nvd`] stands in for.
const NVD: &str = "https://services.nvd.nist.gov";

/// How a source is named in an error, and what its answer is called:
/// when it could not be read, and when it is no record.
struct Named {
    name: &'static str,
    answer: &'static str,
    its: &'static str,
}

const REDHAT: Named = Named {
    name: "Red Hat's security data",
    answer: "Red Hat's record of",
    its: "Red Hat's",
};

const CVEORG: Named = Named {
    name: "cve.org",
    answer: "cve.org's record of",
    its: "cve.org's",
};

const NVD_SOURCE: Named = Named {
    name: "NVD",
    answer: "NVD's answer for",
    its: "NVD's",
};

/// The request `failure` is the failure of, when it is one's.
fn request_of(failure: &Failure) -> Option<&reqwest::Error> {
    match failure {
        Failure::Unreachable(e) | Failure::Unread(e) => Some(e),
        _ => None,
    }
}

/// `failure`, of `source` asked about `cve`, in words.
fn told(source: &Named, cve: &str, failure: &Failure) -> String {
    let Named { name, answer, its } = source;
    match failure {
        Failure::Unreachable(e) => format!("cannot reach {name} for {cve}: {e}"),
        Failure::Unread(e) => format!("cannot read {answer} {cve}: {e}"),
        Failure::Status(status) => format!("{name} answered HTTP {status} for {cve}"),
        Failure::NotAnAnswer(200) => format!("{its} answer for {cve} is not a record"),
        Failure::NotAnAnswer(status) => {
            format!("{name} answered HTTP {status} for {cve} without saying it has no record")
        }
    }
}

/// What Red Hat's record for a CVE says, at `now`: public once its
/// `public_date` has passed. A record without one is taken as pending,
/// rather than guessed public. `None` for what is no record at all: a
/// proxy's page where the JSON object should be.
fn redhat_record(json: &str, now: DateTime<Utc>) -> Option<Record> {
    let record = serde_json::from_str::<serde_json::Value>(json).ok()?;
    let date = record
        .as_object()?
        .get("public_date")
        .and_then(|d| d.as_str().map(str::to_string))
        .and_then(|d| {
            DateTime::parse_from_rfc3339(&d)
                .ok()
                .map(|d| d.with_timezone(&Utc))
                .or_else(|| {
                    // `2026-10-28T00:00:00` without an offset is UTC.
                    chrono::NaiveDateTime::parse_from_str(&d, "%Y-%m-%dT%H:%M:%S")
                        .ok()
                        .map(|n| n.and_utc())
                })
        });
    Some(match date {
        Some(d) if d <= now => Record::Public,
        _ => Record::Pending,
    })
}

/// Whether `text`, sent with a 404, is Red Hat's word that it has no
/// record: the message `Not Found`. Its server sends that object as a
/// JSON string (`"{\"message\":\"Not Found\"}"`), and is taken at its
/// word without the quoting too. A proxy's page is not it, and nor is
/// the answer for a path the server does not have.
fn redhat_has_none(text: &str) -> bool {
    let parse = |t: &str| serde_json::from_str::<serde_json::Value>(t).ok();
    let said = match parse(text) {
        Some(serde_json::Value::String(inner)) => parse(&inner),
        said => said,
    };
    said.is_some_and(|v| v["message"] == "Not Found")
}

/// What cve.org's answer for a CVE says: published when it is a record,
/// whatever its state. A record its CNA has since rejected was
/// published all the same, and NVD's count includes it too.
fn cveorg_record(json: &str) -> Record {
    match crate::cveorg::parse(json) {
        Some(_) => Record::Public,
        None => Record::Missing,
    }
}

/// What an NVD `cves/2.0?cveId=` answer says: published when it has a
/// record, missing when it counts none. `None` for what does not say
/// how many it has, which is no answer of NVD's.
fn nvd_record(json: &str) -> Option<Record> {
    let total = serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .get("totalResults")?
        .as_u64()?;
    Some(match total {
        0 => Record::Missing,
        _ => Record::Public,
    })
}

/// What Red Hat's security data says of `cve`: its record's word, or
/// `None` when it has no record, which leaves the question to the
/// sources that publish CVEs.
async fn redhat_answer(
    http: &reqwest::Client,
    cve: &str,
    endpoints: &Endpoints,
    policy: &sandogasa_cli::retry::Policy,
) -> Result<Option<Record>, Failure> {
    let url = endpoints.rebase(&crate::severity::redhat_url(cve));
    let resp = sandogasa_cli::retry::send("Red Hat security data", policy, || http.get(&url))
        .await
        .map_err(Failure::Unreachable)?;
    match resp.status().as_u16() {
        200 => {
            let text = resp.text().await.map_err(Failure::Unread)?;
            match redhat_record(&text, Utc::now()) {
                Some(said) => Ok(Some(said)),
                None => Err(Failure::NotAnAnswer(200)),
            }
        }
        404 => match redhat_has_none(&resp.text().await.map_err(Failure::Unread)?) {
            true => Ok(None),
            false => Err(Failure::NotAnAnswer(404)),
        },
        other => Err(Failure::Status(other)),
    }
}

/// Whether cve.org has published `cve`: a record says it is public,
/// its 404 that it is missing. A failure when it gave neither answer,
/// which leaves the question to NVD.
async fn cveorg_answer(
    http: &reqwest::Client,
    cve: &str,
    endpoints: &Endpoints,
    policy: &sandogasa_cli::retry::Policy,
) -> Result<Record, Failure> {
    let url = endpoints.rebase(&crate::cveorg::record_url(cve));
    let resp = sandogasa_cli::retry::send("cve.org", policy, || http.get(&url))
        .await
        .map_err(Failure::Unreachable)?;
    match resp.status().as_u16() {
        200 => {
            let text = resp.text().await.map_err(Failure::Unread)?;
            match cveorg_record(&text) {
                Record::Missing => Err(Failure::NotAnAnswer(200)),
                said => Ok(said),
            }
        }
        // Only cve.org's own word that there is no record: a 404 from a
        // proxy or a moved path says nothing about the CVE.
        404 => {
            let text = resp.text().await.unwrap_or_default();
            let error = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string));
            match error.as_deref() {
                Some("CVE_RECORD_DNE") => Ok(Record::Missing),
                _ => Err(Failure::NotAnAnswer(404)),
            }
        }
        other => Err(Failure::Status(other)),
    }
}

/// Whether NVD has `cve`: public when it has a record, missing when it
/// has none.
async fn nvd_answer(
    http: &reqwest::Client,
    cve: &str,
    endpoints: &Endpoints,
    policy: &sandogasa_cli::retry::Policy,
) -> Result<Record, Failure> {
    let url = endpoints.rebase(&format!("{NVD}/rest/json/cves/2.0?cveId={cve}"));
    let resp = sandogasa_cli::retry::send("NVD", policy, || http.get(&url))
        .await
        .map_err(Failure::Unreachable)?;
    match resp.status().as_u16() {
        200 => {
            let text = resp.text().await.map_err(Failure::Unread)?;
            nvd_record(&text).ok_or(Failure::NotAnAnswer(200))
        }
        // NVD counts no records (`totalResults` 0) for a CVE it does not
        // have. Its 404 says something else is wrong: an id that is
        // none, a path that moved, or a proxy that answers for it.
        404 => Err(Failure::NotAnAnswer(404)),
        other => Err(Failure::Status(other)),
    }
}

/// [`record`] under `policy`.
async fn record_with(
    http: &reqwest::Client,
    cve: &str,
    endpoints: &Endpoints,
    policy: &sandogasa_cli::retry::Policy,
) -> Result<Record, Error> {
    let redhat = redhat_answer(http, cve, endpoints, policy)
        .await
        .map_err(|why| Error::RedHat {
            cve: cve.to_string(),
            why,
        })?;
    if let Some(said) = redhat {
        return Ok(said);
    }
    // cve.org next: a CVE is published there before NVD copies it, and
    // an id it has published nothing under is one NVD cannot have.
    let cveorg = match cveorg_answer(http, cve, endpoints, policy).await {
        Ok(said) => return Ok(said),
        Err(why) => why,
    };
    nvd_answer(http, cve, endpoints, policy)
        .await
        .map_err(|nvd| Error::CveOrgAndNvd {
            cve: cve.to_string(),
            cveorg,
            nvd,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    /// Red Hat's body for a CVE it has no record of, as its server sent
    /// it on 2026-12-30.
    const NOT_FOUND: &str = r#""{\"message\":\"Not Found\"}""#;

    #[test]
    fn red_hat_has_no_record_only_in_its_own_words() {
        assert!(redhat_has_none(NOT_FOUND));
        assert!(redhat_has_none(r#"{"message": "Not Found"}"#));
        for other in [
            // What it answers for a path it does not have.
            r#"{"status":404,"error":"Not Found","path":"(unknown)"}"#,
            r#"{"message": "Too busy"}"#,
            r#""Not Found""#,
            "<html>not found</html>",
            "",
        ] {
            assert!(!redhat_has_none(other), "{other}");
        }
    }

    #[test]
    fn red_hat_decides_by_the_disclosure_date() {
        let now = at("2026-11-09T12:00:00Z");
        assert_eq!(
            redhat_record(r#"{"public_date": "2026-10-28T00:00:00Z"}"#, now),
            Some(Record::Public)
        );
        assert_eq!(
            redhat_record(r#"{"public_date": "2026-10-28T00:00:00"}"#, now),
            Some(Record::Public)
        );
        assert_eq!(
            redhat_record(r#"{"public_date": "2026-12-01T00:00:00Z"}"#, now),
            Some(Record::Pending)
        );
        assert_eq!(
            redhat_record(r#"{"name": "CVE-1"}"#, now),
            Some(Record::Pending)
        );
        // What is no record says nothing of the CVE.
        for not_a_record in ["<html>busy</html>", "", "[]", "\"CVE-1\""] {
            assert_eq!(redhat_record(not_a_record, now), None, "{not_a_record}");
        }
    }

    #[test]
    fn cve_org_decides_by_whether_it_has_a_record() {
        let record = |state: &str| {
            format!(r#"{{"cveMetadata": {{"cveId": "CVE-2026-1", "state": "{state}"}}}}"#)
        };
        assert_eq!(cveorg_record(&record("PUBLISHED")), Record::Public);
        assert_eq!(cveorg_record(&record("REJECTED")), Record::Public);
        assert_eq!(
            cveorg_record(r#"{"error": "CVE_RECORD_DNE"}"#),
            Record::Missing
        );
    }

    /// A source that does not answer at all: the error carries the
    /// request that failed.
    #[test]
    fn a_source_that_cannot_be_reached_is_named_with_why() {
        use std::error::Error as _;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        // A local port nothing listens on, and that no server started
        // by a test is given.
        let nowhere = "http://127.0.0.1:1".to_string();
        let rt = tokio::runtime::Runtime::new().unwrap();
        sandogasa_cli::install_crypto_provider();
        let http = reqwest::Client::new();
        let policy = sandogasa_cli::retry::Policy::immediate(1);
        let everywhere = Endpoints::default()
            .with_redhat(nowhere.clone())
            .with_cveorg(nowhere.clone())
            .with_nvd(nowhere.clone());
        let e = rt
            .block_on(record_with(&http, "CVE-2026-1", &everywhere, &policy))
            .unwrap_err();
        assert!(
            matches!(
                &e,
                Error::RedHat {
                    why: Failure::Unreachable(_),
                    ..
                }
            ),
            "{e:?}"
        );
        assert!(
            e.to_string()
                .starts_with("cannot reach Red Hat's security data for CVE-2026-1: "),
            "{e}"
        );
        assert!(e.source().is_some());
        let Error::RedHat { why, .. } = &e else {
            unreachable!()
        };
        assert!(
            why.to_string().starts_with("could not be reached: "),
            "{why}"
        );
        // Red Hat has no record, and neither publisher is there.
        let redhat = rt.block_on(MockServer::start());
        rt.block_on(
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(404).set_body_string(NOT_FOUND))
                .mount(&redhat),
        );
        let publishers = Endpoints::default()
            .with_redhat(redhat.uri())
            .with_cveorg(nowhere.clone())
            .with_nvd(nowhere);
        let e = rt
            .block_on(record_with(&http, "CVE-2026-1", &publishers, &policy))
            .unwrap_err();
        assert!(
            matches!(
                &e,
                Error::CveOrgAndNvd {
                    cveorg: Failure::Unreachable(_),
                    nvd: Failure::Unreachable(_),
                    ..
                }
            ),
            "{e:?}"
        );
        let said = e.to_string();
        assert!(
            said.starts_with("cannot reach cve.org for CVE-2026-1: ")
                && said.contains(", and cannot reach NVD for CVE-2026-1: "),
            "{said}"
        );
        assert!(e.source().is_some());
    }

    #[test]
    fn only_a_public_record_is_public() {
        assert!(Record::Public.is_public());
        assert!(!Record::Pending.is_public());
        assert!(!Record::Missing.is_public());
    }

    #[test]
    fn nvd_decides_by_whether_it_has_a_record() {
        assert_eq!(
            nvd_record(r#"{"totalResults": 1, "vulnerabilities": []}"#),
            Some(Record::Public)
        );
        assert_eq!(nvd_record(r#"{"totalResults": 0}"#), Some(Record::Missing));
        // What does not say how many it has is no answer.
        for not_an_answer in ["<html>busy</html>", "", "{}", r#"{"totalResults": "x"}"#] {
            assert_eq!(nvd_record(not_an_answer), None, "{not_an_answer}");
        }
    }

    #[test]
    fn a_failure_says_what_the_source_did() {
        assert_eq!(Failure::Status(503).to_string(), "answered HTTP 503");
        assert_eq!(
            Failure::NotAnAnswer(404).to_string(),
            "answered HTTP 404 with neither a record nor its word that it has none"
        );
    }

    /// Red Hat first; cve.org for a CVE Red Hat has no record of; NVD
    /// only when cve.org does not answer; and a source that cannot
    /// answer is an error, not a "no".
    #[test]
    fn a_cve_is_public_by_red_hat_then_cve_org_then_nvd() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        let rh = |cve: &str| format!("/hydra/rest/securitydata/cve/{cve}.json");
        rt.block_on(async {
            for (cve, status, body) in [
                (
                    "CVE-2026-1",
                    200,
                    r#"{"public_date": "2026-01-01T00:00:00Z"}"#,
                ),
                (
                    "CVE-2026-2",
                    200,
                    r#"{"public_date": "2999-01-01T00:00:00Z"}"#,
                ),
                ("CVE-2026-3", 404, NOT_FOUND),
                ("CVE-2026-4", 404, NOT_FOUND),
                ("CVE-2026-5", 503, ""),
                ("CVE-2026-6", 404, NOT_FOUND),
                ("CVE-2026-7", 404, NOT_FOUND),
                ("CVE-2026-8", 404, NOT_FOUND),
                ("CVE-2026-9", 404, NOT_FOUND),
                ("CVE-2026-10", 404, NOT_FOUND),
                ("CVE-2026-11", 404, NOT_FOUND),
                ("CVE-2026-12", 404, NOT_FOUND),
                ("CVE-2026-13", 200, "<html>busy</html>"),
                ("CVE-2026-15", 404, "<html>not found</html>"),
                ("CVE-2026-16", 404, NOT_FOUND),
                ("CVE-2026-14", 404, NOT_FOUND),
            ] {
                Mock::given(method("GET"))
                    .and(path(rh(cve)))
                    .respond_with(ResponseTemplate::new(status).set_body_string(body))
                    .mount(&server)
                    .await;
            }
            let record = |cve: &str| {
                format!(r#"{{"cveMetadata": {{"cveId": "{cve}", "state": "PUBLISHED"}}}}"#)
            };
            for (cve, status, body) in [
                ("CVE-2026-3", 200, record("CVE-2026-3")),
                (
                    "CVE-2026-4",
                    404,
                    r#"{"error": "CVE_RECORD_DNE"}"#.to_string(),
                ),
                ("CVE-2026-6", 503, String::new()),
                ("CVE-2026-7", 503, String::new()),
                ("CVE-2026-8", 200, "<html>busy</html>".to_string()),
                ("CVE-2026-9", 503, String::new()),
                // Not cve.org's own answer: a proxy's, or a moved path's.
                ("CVE-2026-10", 404, "<html>not found</html>".to_string()),
                ("CVE-2026-11", 200, "<html>busy</html>".to_string()),
                ("CVE-2026-12", 404, "<html>not found</html>".to_string()),
                ("CVE-2026-14", 503, String::new()),
                ("CVE-2026-16", 503, String::new()),
            ] {
                Mock::given(method("GET"))
                    .and(path(format!("/api/cve/{cve}")))
                    .respond_with(ResponseTemplate::new(status).set_body_string(body))
                    .mount(&server)
                    .await;
            }
            // NVD is asked only for the CVEs cve.org gave no answer on:
            // nothing is mounted for the others. Nor is anything for
            // CVE-2026-16, and an unmounted path answers 404, as a
            // path that moved does.
            for (cve, status, total) in [
                ("CVE-2026-6", 200, 1),
                ("CVE-2026-7", 200, 0),
                ("CVE-2026-8", 200, 1),
                ("CVE-2026-9", 503, 0),
                ("CVE-2026-10", 200, 1),
                ("CVE-2026-11", 403, 0),
                ("CVE-2026-12", 403, 0),
            ] {
                Mock::given(method("GET"))
                    .and(path("/rest/json/cves/2.0"))
                    .and(query_param("cveId", cve))
                    .respond_with(
                        ResponseTemplate::new(status)
                            .set_body_string(format!(r#"{{"totalResults": {total}}}"#)),
                    )
                    .mount(&server)
                    .await;
            }
            // And a page in place of NVD's answer.
            Mock::given(method("GET"))
                .and(path("/rest/json/cves/2.0"))
                .and(query_param("cveId", "CVE-2026-14"))
                .respond_with(ResponseTemplate::new(200).set_body_string("<html>busy</html>"))
                .mount(&server)
                .await;
        });
        let endpoints = Endpoints::default()
            .with_redhat(server.uri())
            .with_cveorg(server.uri())
            .with_nvd(server.uri());
        sandogasa_cli::install_crypto_provider();
        let http = reqwest::Client::new();
        let policy = sandogasa_cli::retry::Policy::immediate(2);
        let asked = |cve: &str| rt.block_on(record_with(&http, cve, &endpoints, &policy));
        let said = |cve: &str| asked(cve).unwrap();
        assert_eq!(said("CVE-2026-1"), Record::Public);
        assert_eq!(said("CVE-2026-2"), Record::Pending, "disclosure to come");
        assert_eq!(
            said("CVE-2026-3"),
            Record::Public,
            "Red Hat has none, cve.org does"
        );
        assert_eq!(said("CVE-2026-4"), Record::Missing, "reserved, undisclosed");
        assert_eq!(
            said("CVE-2026-6"),
            Record::Public,
            "cve.org is down, NVD has it"
        );
        assert_eq!(
            said("CVE-2026-7"),
            Record::Missing,
            "cve.org is down, NVD has none"
        );
        assert_eq!(
            said("CVE-2026-8"),
            Record::Public,
            "cve.org's answer is not a record, NVD has one"
        );
        assert_eq!(
            said("CVE-2026-10"),
            Record::Public,
            "a 404 that is not cve.org's no-record answer, NVD has one"
        );
        // Unreachable is not an answer, and the error says which source
        // and why.
        let redhat = asked("CVE-2026-5").unwrap_err();
        assert!(
            matches!(&redhat, Error::RedHat { cve, why: Failure::Status(503) } if cve == "CVE-2026-5"),
            "{redhat:?}"
        );
        assert_eq!(
            redhat.to_string(),
            "Red Hat's security data answered HTTP 503 for CVE-2026-5"
        );
        let neither = asked("CVE-2026-9").unwrap_err();
        assert!(
            matches!(
                &neither,
                Error::CveOrgAndNvd {
                    cve,
                    cveorg: Failure::Status(503),
                    nvd: Failure::Status(503),
                } if cve == "CVE-2026-9"
            ),
            "{neither:?}"
        );
        assert_eq!(
            neither.to_string(),
            "cve.org answered HTTP 503 for CVE-2026-9, and NVD answered HTTP 503 for CVE-2026-9"
        );
        assert!(std::error::Error::source(&neither).is_none());
        // What cve.org said instead of an answer is told as that.
        let not_a_record = asked("CVE-2026-11").unwrap_err();
        assert!(
            matches!(
                &not_a_record,
                Error::CveOrgAndNvd {
                    cveorg: Failure::NotAnAnswer(200),
                    nvd: Failure::Status(403),
                    ..
                }
            ),
            "{not_a_record:?}"
        );
        assert_eq!(
            not_a_record.to_string(),
            "cve.org's answer for CVE-2026-11 is not a record, and NVD answered HTTP 403 for \
             CVE-2026-11"
        );
        // The same of Red Hat's and of NVD's: a page where the record
        // should be is not "pending", and not "no record".
        let redhat_page = asked("CVE-2026-13").unwrap_err();
        assert!(
            matches!(
                &redhat_page,
                Error::RedHat {
                    why: Failure::NotAnAnswer(200),
                    ..
                }
            ),
            "{redhat_page:?}"
        );
        assert_eq!(
            redhat_page.to_string(),
            "Red Hat's answer for CVE-2026-13 is not a record"
        );
        let nvd_page = asked("CVE-2026-14").unwrap_err();
        assert!(
            matches!(
                &nvd_page,
                Error::CveOrgAndNvd {
                    cveorg: Failure::Status(503),
                    nvd: Failure::NotAnAnswer(200),
                    ..
                }
            ),
            "{nvd_page:?}"
        );
        assert!(
            nvd_page
                .to_string()
                .ends_with(", and NVD's answer for CVE-2026-14 is not a record"),
            "{nvd_page}"
        );
        // A 404 is Red Hat's word that it has no record only in its own
        // words, and is never NVD's.
        let redhat_404 = asked("CVE-2026-15").unwrap_err();
        assert!(
            matches!(
                &redhat_404,
                Error::RedHat {
                    why: Failure::NotAnAnswer(404),
                    ..
                }
            ),
            "{redhat_404:?}"
        );
        let nvd_404 = asked("CVE-2026-16").unwrap_err();
        assert!(
            matches!(
                &nvd_404,
                Error::CveOrgAndNvd {
                    cveorg: Failure::Status(503),
                    nvd: Failure::NotAnAnswer(404),
                    ..
                }
            ),
            "{nvd_404:?}"
        );
        let not_its_404 = asked("CVE-2026-12").unwrap_err();
        assert!(
            matches!(
                &not_its_404,
                Error::CveOrgAndNvd {
                    cveorg: Failure::NotAnAnswer(404),
                    ..
                }
            ),
            "{not_its_404:?}"
        );
        assert!(
            not_its_404.to_string().starts_with(
                "cve.org answered HTTP 404 for CVE-2026-12 without saying it has no record, and "
            ),
            "{not_its_404}"
        );
        // cve.org's own word was enough for these two: NVD was not asked.
        let asked_nvd: Vec<String> = rt
            .block_on(server.received_requests())
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path() == "/rest/json/cves/2.0")
            .filter_map(|r| r.url.query().map(str::to_string))
            .collect();
        assert!(
            !asked_nvd
                .iter()
                .any(|q| q.ends_with("CVE-2026-3") || q.ends_with("CVE-2026-4")),
            "{asked_nvd:?}"
        );
    }
}
