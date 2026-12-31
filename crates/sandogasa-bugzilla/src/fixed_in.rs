// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A bug's "Fixed In Version" (`cf_fixed_in`), which names the builds
//! that fixed it.
//!
//! Bodhi, people and our tools all write it, and an update replaces the
//! whole field, so a tool that adds builds has to send what is there too.

use std::collections::{HashMap, HashSet};

use crate::BzClient;

/// What the field says now on each of the bugs `ids`. Read it right before
/// writing: Bodhi may have added a build since the bugs were searched for.
pub async fn current(
    client: &BzClient,
    ids: &[u64],
) -> Result<HashMap<u64, String>, reqwest::Error> {
    let bugs = client.bugs_with(ids, &["cf_fixed_in"]).await?;
    Ok(bugs.into_iter().map(|b| (b.id, b.cf_fixed_in)).collect())
}

/// The field's `existing` value with the builds `nvrs` added, to send as
/// `cf_fixed_in`. What is there is free text, and stays in front as it is.
/// A build it already names is not added again.
pub fn with_builds(existing: &str, nvrs: &[&str]) -> String {
    let existing = existing.trim();
    let mut named: HashSet<&str> = existing
        .split(|c: char| c.is_whitespace() || ",;/()[]".contains(c))
        .collect();
    let added = nvrs.iter().copied().filter(|nvr| named.insert(nvr));
    let all: Vec<&str> = std::iter::once(existing)
        .filter(|text| !text.is_empty())
        .chain(added.collect::<Vec<_>>())
        .collect();
    all.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_are_added_to_what_is_there() {
        // An empty field takes the builds as they are.
        assert_eq!(
            with_builds("", &["foo-1.3-1.fc46", "foo-1.3-1.fc45"]),
            "foo-1.3-1.fc46 foo-1.3-1.fc45"
        );
        // What Bodhi or a person wrote stays in front.
        assert_eq!(
            with_builds("foo-1.2-1.fc44", &["foo-1.3-1.fc46"]),
            "foo-1.2-1.fc44 foo-1.3-1.fc46"
        );
        // A build already named, however it was separated, is not added
        // twice, and nothing new leaves the field as it was.
        assert_eq!(
            with_builds("foo-1.2-1.fc44, foo-1.3-1.fc46", &["foo-1.3-1.fc46"]),
            "foo-1.2-1.fc44, foo-1.3-1.fc46"
        );
        assert_eq!(
            with_builds(" foo-1.3-1.fc46 ", &["foo-1.3-1.fc46", "foo-1.3-1.fc46"]),
            "foo-1.3-1.fc46"
        );
        assert_eq!(
            with_builds("(foo-1.3-1.fc46; bar)", &["foo-1.3-1.fc46"]),
            "(foo-1.3-1.fc46; bar)"
        );
        assert_eq!(with_builds("", &[]), "");
    }

    #[tokio::test]
    async fn the_current_values_are_read_by_bug() {
        let server = wiremock::MockServer::start().await;
        let bug = |id: u64, fixed_in: &str| {
            serde_json::json!({
                "id": id, "summary": "s", "status": "NEW", "resolution": "",
                "product": "Fedora", "component": ["foo"], "severity": "low",
                "priority": "low", "assigned_to": "a", "creator": "c",
                "creation_time": "2026-01-01T00:00:00Z",
                "last_change_time": "2026-01-01T00:00:00Z",
                "cf_fixed_in": fixed_in,
            })
        };
        let bugs = vec![bug(1, ""), bug(2, "foo-1.2-1.fc44")];
        wiremock::Mock::given(wiremock::matchers::path("/rest/bug"))
            .respond_with(move |r: &wiremock::Request| {
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(crate::test_support::answer(&bugs, r.url.query()))
            })
            .mount(&server)
            .await;
        let client = BzClient::new(&server.uri());
        let said = current(&client, &[1, 2]).await.unwrap();
        assert_eq!(said[&1], "");
        assert_eq!(said[&2], "foo-1.2-1.fc44");
    }
}
