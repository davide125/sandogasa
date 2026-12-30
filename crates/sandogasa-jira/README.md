# sandogasa-jira

Minimal JIRA REST API client: read an issue, search with JQL, list a
project's versions and the fields an issue type takes, file an issue,
and read and add comments.

Red Hat's issue tracker is the Atlassian Cloud site
`https://redhat.atlassian.net` (`issues.redhat.com` redirects to it).
Anonymous access works for public issues. For anything else, a Cloud
site takes an API token from
<https://id.atlassian.com/manage-profile/security/api-tokens> with the
account's email, as basic auth (`JiraClient::with_api_token`) — sent
through Atlassian's API gateway, the only place a scoped token is
honored: `cloud_id(site)` reads the tenant id and
`gateway_url(&id)` is the base URL to build the client on. A scoped
token needs `read:jira-user` for `myself()`, `read:jira-work` for
issues, comments and searches, and `write:jira-work` to file one or
comment. A self-hosted
Jira takes a personal access token as a bearer (`with_api_key`).
`JiraClient::for_site(site, email, token)` picks among the three: an
email and a token log in through the gateway (its tenant id read once
per site per process), a token alone as a bearer on the site, and no
token anonymously.
`myself()` names the account behind the credentials
and, by its 401, tells a rejected token from an unreachable server.
Point the client at the site's own host, never a redirecting alias: an
`Authorization` header is dropped on a redirect to another host.
`SITE` is that host for Red Hat's Jira, and `browse_url(site, key)` the
page an issue is opened at on any Jira.

## Usage

```rust
use sandogasa_jira::JiraClient;

# async fn demo() -> Result<(), Box<dyn std::error::Error>> {
let client = JiraClient::new("https://redhat.atlassian.net");
let issue = client.issue("RHEL-12345").await?;

if let Some(issue) = issue {
    println!("{}: {} ({})", issue.key, issue.summary(), issue.status());
    if issue.is_resolved() {
        println!("Resolved: {:?}", issue.resolution());
    }
}
# Ok(())
# }
```

Searching and a public project's versions work anonymously too:

```rust
# use sandogasa_jira::JiraClient;
# async fn demo() -> Result<(), Box<dyn std::error::Error>> {
let client = JiraClient::new("https://redhat.atlassian.net");
let jql = r#"project = RHEL AND component = freetype AND text ~ "CVE-2025-27363""#;
for issue in client.search(jql, &["summary", "status", "versions"], 20).await? {
    let versions: Vec<_> = issue.fields.versions.iter().map(|v| &v.name).collect();
    println!("{} {} {:?}", issue.key, issue.status(), versions);
}
let versions = client.project_versions("RHEL").await?;
# Ok(())
# }
```

An issue the credentials cannot read still has a rough filing date:
`filed_between(key)` brackets it by the nearest issues that can be read,
since a project's keys are numbered in the order they are created. It
asks one query per window, widening until those on each side are within a
day of each other:

```rust
# use sandogasa_jira::JiraClient;
# async fn demo() -> Result<(), Box<dyn std::error::Error>> {
let client = JiraClient::new("https://redhat.atlassian.net");
if let Some(when) = client.filed_between("RHEL-300046").await? {
    println!("filed {when}"); // between 2026-11-03 17:21 and 18:58 UTC
}
# Ok(())
# }
```

Filing needs credentials that may create issues in the project.
`create_metadata(project, issue_type)` lists the fields that issue
type takes, which are required, and what a choice field accepts;
`create_issue` files a `NewIssue` and answers its key, or Jira's own
objection (a required field left out, a version the project does not
have). `try_create_issue` does the same with a `CreateError`, which
says whether the issue may have been filed all the same: `NotFiled`
when Jira refused the request or was never reached, `Unknown` when no
answer came, or a server error or a timeout (408) did, and `Filed` when
the answer carrying the key could not be read. An issue cannot be taken
back, so a caller checks before it files again:

```rust
# use sandogasa_jira::{JiraClient, NewIssue};
# async fn demo(client: JiraClient) -> Result<(), String> {
let mut issue = NewIssue::new("RHEL", "Bug", "CVE-2025-27363: out of bounds write in FreeType");
issue.components = vec!["freetype".into()];
issue.versions = vec!["CentOS Stream 9".into()];
issue.priority = Some("Critical".into());
let created = client.create_issue(&issue).await?;
println!("filed {}", created.key);
# Ok(())
# }
```

An issue restricted to some readers names its security level
(`issue.security_level()`, such as `Embargoed Security Issue`), so a
caller can leave it alone. `comments(key)` reads every comment, oldest
first, and `add_comment(key, body)` posts one, its body in the wiki
markup the v2 API speaks; a refusal carries Jira's own reason:

```rust
# use sandogasa_jira::JiraClient;
# async fn demo(client: JiraClient) -> Result<(), Box<dyn std::error::Error>> {
let issue = client.issue("RHEL-12345").await?.ok_or("not visible")?;
if issue.security_level().is_none() {
    let said = client.comments(&issue.key).await?;
    if !said.iter().any(|c| c.body.contains("rsync-3.5.0-2~proposed.el10")) {
        client.add_comment(&issue.key, "Released as rsync-3.5.0-2~proposed.el10.").await?;
    }
}
# Ok(())
# }
```

Transitions can be added as callers need them.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
