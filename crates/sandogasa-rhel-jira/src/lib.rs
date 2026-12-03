// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Red Hat's conventions on its Jira (`https://redhat.atlassian.net`),
//! for the tools that work with it: what an issue in the RHEL project
//! has to look like, and how to tell whether one exists already.
//!
//! [`sandogasa_jira`] is the client, and knows of Red Hat only where
//! its Jira is; this crate is what Red Hat expects of an issue, which
//! [`sandogasa_cve`]'s sources help fill in. The caller logs in, and
//! decides whether anything is filed.
//!
//! [`issue`] finds or drafts the RHEL issue a CentOS Stream change
//! needs before its merge request. The site's address, and an issue's
//! page on it, are the client's: [`sandogasa_jira::SITE`] and
//! [`sandogasa_jira::browse_url`].

pub mod issue;
