# sandogasa-gitlab

A Rust client for the GitLab REST and GraphQL APIs, focused on issue
management and work-item status tracking.

## Features

- Create, list, update, and close issues via REST API v4
- Add comments (notes) to issues
- Query and set work-item status via GraphQL
- Group-level issue listing with pagination
- List a project's issues by any filter GitLab takes
  (`Client::list_issues_where`), such as a search of their descriptions,
  and its open merge requests from a source branch
  (`Client::open_merge_requests_from`)
- File an issue with an error that says whether the issue may exist all
  the same (`Client::try_create_issue`, `CreateError`): refused, so not
  filed; sent with no clear answer; or filed with its answer unread
- Whether a merge request is a draft (`MergeRequest::draft`), and its
  title without the mark (`without_draft_prefix`)
- Create a project in a group (`GroupClient::create_project`) and make
  it a pull mirror of another repository (`set_pull_mirror` with
  `PullMirror::alongside`, or `PullMirror::branches_matching` for a
  branch filter, `start_pull_mirror`, `pull_mirror` for its
  `update_status`), through the `/projects/:id/mirror/pull` API of
  GitLab 17.6 and later (Premium and Ultimate)
- List a group's unarchived projects, those of its subgroups included,
  each with its full path (`GroupClient::live_projects`)
- URL parsing utilities for GitLab project and issue URLs

## Usage

```rust
use sandogasa_gitlab::Client;

let client = Client::new("https://gitlab.com", "group/project", "glpat-token")?;
let issues = client.list_issues("bug", Some("opened"))?;
```

Notes: `merge_request_notes` and `issue_notes` (oldest first, system
notes flagged), `add_merge_request_note` and `add_note` (issues).
Merge requests: `merge_request`, `merge_request_commits`.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
