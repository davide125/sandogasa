# sandogasa-rhel-jira

Red Hat's conventions on its Jira (`https://redhat.atlassian.net`):
what an issue in the RHEL project has to look like, and how to tell
whether one exists already. `sandogasa-jira` is the client, and knows
of Red Hat only where its Jira is; this crate is what Red Hat expects of
an issue, with `sandogasa-cve`'s sources to fill it in.

- **`issue`** — finding or drafting the RHEL issue a CentOS Stream
  change needs before its merge request, one per release. The caller
  names the release by its RHEL major, which it reads from the branch
  with `sandogasa_cbs::stream_major`:
  - `affected_version` is the one affected version an issue for a major
    names (`CentOS Stream 10` for 10, `rhel-8.10` for 8);
  - `search` looks for open issues, once per CVE or once for the package
    when the change fixes none, and sorts each search's issues into
    those for the RHEL major and those for other releases (`Lookup`);
    `found_keys` are the issues a merge request then resolves, and
    `render_search` the report. A `Search` says what is searched, the
    package and the major, and what the report says of the tool:
    whether it searched as an account, the command that sets one up,
    and the site the issues are linked on;
  - `rhel_state` reads where Red Hat's security data puts the package in
    that major (`RhelState`, which prints as Red Hat's word for it), and
    `empty_search_notes` says what finding no issue can mean: Product
    Security's CVE trackers are restricted, so an empty search does not
    show that nothing was filed;
  - `cves_facts` asks Red Hat, NVD, cve.org and GitHub about each CVE
    (`CveFacts`: every severity rating, a description, a title, whether
    cve.org lists the id as rejected), NVD at its pace and the others
    four CVEs at a time; `CveLookup` says under which tool's cache and
    User-Agent;
  - `summary_for` (from `SummaryParts`), `cve_summary`,
    `settle_priority` and `compose_description` (from one `CveBlock`
    per CVE) make the summary, the priority and the description from
    that. A priority given by hand that disagrees with the CVE's
    severity is confirmed through a question the caller supplies, and
    kept with a note when there is nobody to ask;
  - `check_against_metadata` compares the draft with the fields and
    versions Jira's create metadata says the project takes;
  - `render_draft` shows the draft field by field, exactly as it would
    be filed. An issue in Red Hat's Jira cannot be edited once filed,
    only commented on, so a caller shows this before filing;
  - `filing_failure` words a filing that failed, from
    `sandogasa_jira::CreateError`: the error, then whether the issue was
    not filed, may have been, or was. For an issue that may exist it
    gives `recent_link`, the page listing the RHEL issues the account
    reported in the last day, to look at before filing again. A caller
    adds its own lines after it.

The types a caller fills in (`Search`, `SummaryParts`, `CveBlock`,
`CveLookup`) are made with their `new`, which takes what each cannot do
without, and the rest is set on the value:

```rust
let mut what = Search::new("zlib", 10);
what.logged_in = true;
```

The caller logs in, decides which package, release and CVEs, and files
the issue with `sandogasa_jira::JiraClient::try_create_issue`, which
tells a refused request from one whose outcome is not known.
`cpu-sig-tracker`'s `jira` command and `centos-contribute` are built on
it.

## Installation

```sh
cargo add sandogasa-rhel-jira
```

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
