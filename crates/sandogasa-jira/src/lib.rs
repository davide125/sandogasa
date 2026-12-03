// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal JIRA REST API client.
//!
//! Scoped to what `cpu-sig-tracker` and `cbspkg` need: fetch an issue
//! and read its status, resolution and security level, search with
//! JQL, read a project's versions and the fields an issue type takes,
//! file an issue, and read and add comments.
//! Additional endpoints can be added as other callers need them.

mod client;
pub mod models;

pub use client::{CreateError, JiraClient, cloud_id, gateway_url};
pub use models::{
    Comment, CommentAuthor, CreatedIssue, FieldMeta, FiledBetween, Issue, IssueLink, LinkedIssue,
    Myself, NewIssue, Version,
};

/// Red Hat's Jira, the site the tools here work with unless they are
/// pointed at another: an Atlassian Cloud site, which
/// `issues.redhat.com` redirects to.
pub const SITE: &str = "https://redhat.atlassian.net";

/// The page of the issue `key`, for a person to open, on the Jira at
/// `site`: [`SITE`], or the server a tool was pointed at instead. Every
/// Jira shows an issue at `/browse/<key>`.
pub fn browse_url(site: &str, key: &str) -> String {
    format!("{}/browse/{key}", site.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_is_browsed_on_the_site_it_is_on() {
        assert_eq!(
            browse_url(SITE, "RHEL-1"),
            "https://redhat.atlassian.net/browse/RHEL-1"
        );
        // Another server, given with or without a closing slash, as
        // `JiraClient::new` takes it.
        for site in ["http://127.0.0.1:8080", "http://127.0.0.1:8080/"] {
            assert_eq!(
                browse_url(site, "RHEL-2"),
                "http://127.0.0.1:8080/browse/RHEL-2"
            );
        }
    }
}
