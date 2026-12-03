// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Red Hat's conventions on its Jira (`https://redhat.atlassian.net`),
//! for the tools that work with it: what an issue in the RHEL project
//! has to look like, and how to tell whether one exists already.
//!
//! [`sandogasa_jira`] is the client and knows nothing of Red Hat; this
//! crate is what Red Hat expects of an issue, which
//! [`sandogasa_cve`]'s sources help fill in. The caller logs in, and
//! decides whether anything is filed.
//!
//! [`issue`] finds or drafts the RHEL issue a CentOS Stream change
//! needs before its merge request. The site itself is here ([`SITE`]),
//! and where an issue is opened on it ([`browse_url`]).

pub mod issue;

/// Red Hat's Jira.
pub const SITE: &str = "https://redhat.atlassian.net";

/// The page of the issue `key`, for a person to open, on the Jira at
/// `site`: [`SITE`], or the server a tool was pointed at instead.
pub fn browse_url(site: &str, key: &str) -> String {
    format!("{site}/browse/{key}")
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
        assert_eq!(
            browse_url("http://127.0.0.1:8080", "RHEL-2"),
            "http://127.0.0.1:8080/browse/RHEL-2"
        );
    }
}
