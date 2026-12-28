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

pub use client::{JiraClient, cloud_id, gateway_url};
pub use models::{
    Comment, CommentAuthor, CreatedIssue, FieldMeta, FiledBetween, Issue, IssueLink, LinkedIssue,
    Myself, NewIssue, Version,
};
