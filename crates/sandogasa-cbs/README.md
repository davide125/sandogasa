# sandogasa-cbs

The CentOS Build System (CBS) conventions shared by the sandogasa tools
that work for CentOS SIGs: which collection a SIG's dist-git branch
builds into, that collection's build target and tags, the GitLab group
holding the SIG's package repositories, the mock config matching its
buildroot, the login CBS's `cbs` koji profile needs, moving builds
between tags, telling a build's tracking issue what happened to it,
and telling the RHEL Jira issue a Proposed Update fixes that it is
released.

Known SIGs: Hyperscale and Proposed Updates.

## Collections

A collection is one SIG's packages for one CentOS major release in one
repository. Every CBS name for it derives from
`<sig><major>[s]-packages-<repository>`:

| Name | Example |
|---|---|
| build target | `hyperscale9s-packages-main-el9s` |
| buildroot tag | `hyperscale9s-packages-main-el9s-build` |
| stage tags | `…-candidate`, `…-testing`, `…-release` |

```rust
use sandogasa_cbs::{Sig, Stage};

let c = Sig::Hyperscale.collection_for_branch("c9s-hs+fb").unwrap();
assert_eq!(c.target(), "hyperscale9s-packages-facebook-el9s");
assert_eq!(c.tag(Stage::Testing), "hyperscale9s-packages-facebook-testing");
assert_eq!(
    c.mock_config("x86_64").as_deref(),
    Some("centos-stream-hyperscale-facebook-9-x86_64")
);
```

## Branches

| SIG | Branch | Repository |
|---|---|---|
| Proposed Updates | `c<N>s-proposed-<RHEL key>` | `main` |
| Hyperscale | `c<N>s-hs`, `c<N>s-sig-hyperscale` | `main` |
| Hyperscale | `c<N>s-sig-hyperscale-v<N>` (older releases, for emergency builds) | `main` |
| Hyperscale | `c<N>s-hs+asahi` | `asahi` |
| Hyperscale | `c<N>s-hs+fb` | `facebook` |
| Hyperscale | `c<N>s-hs+gnome` (deprecated) | `gnome` |
| Hyperscale | `c<N>s-hs+intel` (deprecated) | `intel` |
| Hyperscale | `c<N>s-hs-spin`, `c<N>s-sig-hyperscale-spin` | `spin` |
| Hyperscale | `c<N>s-hsk` | `kernel` |
| Hyperscale | `c<N>s-hsx`, `c<N>s-sig-hyperscale-experimental` | `experimental` |

Hyperscale's variants, as its docs name them, are `HYPERSCALE_VARIANTS`
(name, branch suffix, whether deprecated, whether also built against
RHEL); `hyperscale_variant` finds one by name or suffix, and
`hyperscale_collections` gives the collections for some on Stream and
some against RHEL: `(["main"], ["facebook"])` for 9 is
`hyperscale9s-packages-main` and `hyperscale9-packages-facebook`.

`Sig::detect` finds the SIG and collection for a branch of any of them.
Any other branch is an error that names it.

`Sig::own_branch_major` tells a SIG's own branches (Proposed Updates'
`c<N>s-proposed-<key>`, Hyperscale's `c<N>s-hs` and
`c<N>s-sig-hyperscale`) from the rest, and `Sig::newest_own_branch`
picks the one a SIG repo should open on: the newest Stream release's,
and of several, the one with the newest head commit.
`Sig::merge_method` is how merge requests into the SIG's repos land, in
GitLab's terms, one of `MERGE_METHODS`: `ff` for both SIGs, and
`Sig::wanted_merge_method` lets a tool's config override it.

Hyperscale's Facebook branches also build for the RHEL release
(`hyperscale9-packages-facebook-el9`), for systems that deploy RHEL
snapshots; `Collection::rhel_variant` names that collection.

A SIG's release package (`Sig::release_package`:
`centos-release-hyperscale`, `centos-release-proposed_updates`) is built
from any of the SIG's `c<N>s` branches into Extras' common collection,
`extras<N>s-extras-common` (`Collection::extras_common`).
`release_package_collection` gives that collection for any
`centos-release-*` package and branch (every SIG's goes there, whatever
it is named after, such as `centos-release-ceph-reef`), and `None` for
any other package. `stream_major` reads the CentOS Stream
release a branch starts from (10 for `c10s` or `c10s-proposed-RHEL-1`).

## Whose build a package is

CentOS Stream's packages, EPEL's and each SIG's are built for the same
releases and installed side by side. `origin::origin` tells whose a
build is from its release and its Vendor tag, as an `Origin`: `Stream`
(CentOS Stream's or RHEL's), `Epel`, `Sig` with the SIG's name,
`Fedora`, or `Unknown`.

| Whose | Vendor | Release ends |
|---|---|---|
| CentOS Stream | `CentOS` | `.el10` |
| EPEL | `Fedora Project` | `.el10_0`, `.el9` |
| Hyperscale SIG | `CentOS Hyperscale SIG` | `.hs.el10`, `.hs+fb.el9`, `.hsx.el9` |
| Proposed Updates SIG | `CentOS Proposed Updates SIG` | `~proposed.el10` |
| Kmods, Storage, NFV SIGs | `CentOS Kmods SIG`, … | `.el10s` |
| Cloud SIG | `CentOS Cloud SIG`, `CentOS` | `.el9s` |
| Automotive SIG | `CentOS Autosd SIG` | `.el10iv` |

The Vendor decides when it names a SIG or is `Fedora Project`.
Otherwise the release does, when it names a SIG, even over the Vendor
`CentOS`, which some of the Cloud SIG's builds carry. `.el10s` gives a
`Sig` with no name, and a plain `.el10` gives `Unknown`, since CentOS Stream's releases and EPEL's
end the same; a caller looks such a package up in the repositories.
`Origin::docs` gives where the project is documented (`sig_docs` for a
SIG's page under `SIGS_DOCS`, `EPEL_DOCS`), and `Origin::whose` its name
for a sentence.

## Remotes

`remotes::Remotes::parse` reads `git remote -v` and knows each remote by
the project it points at, not its name: CentOS Stream's repo
(`redhat/centos-stream/rpms/<pkg>`), a SIG's (`Role::Sig`), or a
personal fork (`<user>/centos_rpms_<pkg>`). `find(role)` gives the
remote playing a part, `package()` the package they are for, and
`name_for(role)` the name to add one under: the SIG's name
(`proposed_updates`, `hyperscale`) for a SIG's repo.

## Source-git

Some CentOS Stream packages are maintained in source-git: a project
under `STREAM_SOURCE_GROUP` (`redhat/centos-stream/src`) takes the merge
requests, and the dist-git repository (`stream_project`) is generated
from it. `source_git_project` finds a package's project among the
group's unarchived ones, which
`sandogasa_gitlab::GroupClient::live_projects` lists, as a
`SourceGitProject`: `Branches` for a project named after the package,
with a branch for each release (`src/qemu-kvm`), and `Release` for the
kernel's, which has a project for each release
(`src/kernel/centos-stream-10`). A package with no project there is
maintained in dist-git.

A project with branches takes a release's changes only while it keeps
that release's branch up. `source_git_left_behind` tells from the date
of the newest commit on each side: dist-git's more than
`SOURCE_GIT_LAG_DAYS` (365) after source-git's, as on `openssl`'s `c9s`.

## Mock configs

`Collection::mock_config` names the mock config whose buildroot
matches the collection: `centos-stream-<N>-<arch>` (mock-core-configs)
for Proposed Updates, `centos-stream-hyperscale[-experimental|-facebook|-spin]-<N>-<arch>`
(mock-centos-sig-configs) for Hyperscale. It returns `None` where mock
ships no matching config.

## Login

`login::ensure_login` checks that CBS accepts the login
(`koji --profile cbs moshimoshi`) before anything is written to it. A
failure names its cause, such as a missing or expired `~/.centos.cert`,
with the `kinit` and `centos-cert` commands that fix it, and at a
terminal offers to run `centos-cert`.

## Tag changes

`tags::TagChange` is one build tagged into, or untagged from, one tag,
rendered as the `cbs tag-build` or `cbs untag-build` command a person
would type. A tool makes its changes through a `tags::TagHub`:
`tags::CbsCli` runs each through `sandogasa_cli::explain::Ui`, so it is
narrated under `--explain` and only shown under `--dry-run`, and a test
can record them with a fake hub. `packages::promote_changes` gives the
changes that promote a build to a stage, untagging a released build
from `-testing`.

## Tracking issues

`notify` tells a build's tracking issue on GitLab what happened to it in
CBS: a comment saying what the build carries, the `stage::` label, the
work item's status and, once every collection the package is built
for has a Hyperscale release's version, the issue closed. `notify::plan` finds the issue and drafts the comments
before the write is confirmed, `notify::describe` shows them
(`describe_styled` in color, for a terminal), and
`notify::post` posts those whose build got there, once each. Proposed
Updates' issues are the ones `cpu-sig-tracker` files per merge request;
Hyperscale's are the `rfe::new-version` issues `hs-relmon` files per
package. What the comments need from the package's git checkout comes
through `notify::Checkout`, which the calling tool implements.
`notify::one_line` puts an error or a command on one line, without
backticks, for a code span in a comment.

`tracking_body` writes a Proposed Updates tracking issue: `format_title`
and `format_body` (from `BodyFields`: the merge request or the source a
fix was taken from, a JIRA line per RHEL issue, the CVE lines, the
release, the builds and a lead note), with each line's own writer
(`format_mr_line`, `format_jira_lines`, `cve_line`, `not_fixed_line`).
A merge request that names no RHEL issue gets `no_jira_line`, which
ends with the calling tool's own way of naming one (`BodyFields`'
`jira_hint`), when it has one.
It reads what a merge request gives for them: `package_from_project`,
`extract_jira_keys` (its `Resolves:` lines, else the first `RHEL-<n>`
it names) and `update_cves` (the CVEs named for certain, and those only
its description names). `names_merge_request` tells whether an issue's
description names a merge request by its URL. `cpu-sig-tracker
file-issue` and `centos-contribute propose-update` both write the issue
with it.

`rhel_jira` tells the RHEL Jira issue a Proposed Update fixes that a
build carrying the fix is released, since RHEL users follow the issue
there rather than the SIG's tracking issue. `key_from_branch` reads the
issue's key from the branch (`c10s-proposed-RHEL-306261`), `comment`
drafts the comment (the build, how to install it, and the tracking
issue), and `plan` decides from what `look_up` read whether to post it:
not on a restricted issue, one with a security level, nor when an
earlier comment already names the build, nor without a token to post
with. `Plan::describe` shows the decision and `post` posts the comment.
When the SIG retires an update because its change is in CentOS Stream,
`retired_comment` drafts the comment telling a RHEL issue so (how the
change got there, the tracking issue, and that the issue can be
closed), and `plan_retired` decides as `plan` does, also leaving a
resolved issue alone, and one with a comment already saying the update
was retired.
The caller logs in (`sandogasa_jira::JiraClient::for_site`) and blocks
on the futures (`sandogasa_cli::block_on`).

`issue_table` draws the version table `hs-relmon` puts in a Hyperscale
issue (`render`, with each release's rows from `hyperscale_rows`) and
reads it back (`parse`). `notify::post` uses `refreshed` to redraw a
release's rows once a build reached or left its `-testing` or
`-release`, from the newest builds `hyperscale_builds` reads from
every Hyperscale collection on that release, and leaves every other
row and anything below the table as it was.

## Builds

`builds::HubBuilds::fetch` reads builds from the hub for the dependency
check (`sandogasa-depcheck`): each build's binary RPMs, then their
Provides and Requires as RPM writes them (`name >= version`), in three
`multiCall`s for all builds together. Per binary name it keeps the RPM
for the machine's architecture, else the `noarch` one, else the first,
and leaves out debug packages; a build the hub cannot answer for is
listed in `errors`. `view` makes a `RepoQuery` of some of the builds,
so a check can look in them as in a repository. A collection's
`published_repo` is the mirror URL its `-release` is published at, and
`stock_branch` the fedrq branch of the distribution its users run.

## Unbuilt commits

`unbuilt::find` reports the branches with merged commits their newest
build does not have. The caller gives each package's newest build and
the branches it may have come from, likeliest first, an entry ending in
`*` standing for every branch with that prefix (`unbuilt::Target`),
since that is the SIG's convention. The commit each build was made from
is read from the hub in one call. Then, `unbuilt::CONCURRENT` builds at
a time, the repository (`unbuilt::Repository`, which `unbuilt::GitLab`
implements over a SIG's GitLab group) is asked which branches hold the
commit, the first entry naming any of them picks those to compare
(`unbuilt::pick`), and each is compared with it. A branch whose newest
unbuilt commit is older than the cutoff is in `unbuilt`, a newer one in
`recent`; a branch several builds come from is reported only when none
of them is at its head, by the one closest to it. A build without a
recorded commit is in `unsourced`, one whose commit no branch it may
have come from holds (or GitLab no longer has) in `unplaced`, and one
that could not be checked, GitLab or the hub failing, in `problems`. `unbuilt::render` prints one
branch, `unbuilt::body_line` gives the `- **Not built**:` line a
tracking issue carries for them and `unbuilt::with_body_line` sets or
removes it in a body, and `unbuilt::bounded` runs other remote calls
with no batch form the same few at a time. `notify::plan` adds
`unbuilt::paragraph` to a build's comment when its branch has commits
the build lacks.

## Reviews

`review::review` is the karma-style review loop SIG trackers share,
after fedora-easy-karma: each build in a `-testing` tag is shown by the
tracker, and the verdict acts on it at once, `+1` releasing it
(`-release` tagged, `-testing` untagged), `-1` rejecting it (`-testing`
untagged), Enter skipping it, and its tracking issue is updated
through `notify`, a rejection with the `stage::rejected` label. The tracker
supplies what to list and show, and where each build's issue is
(`review::ItemContext`). A review does not close an issue: it has no
checkout to tell which releases the SIG carries the package for.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
