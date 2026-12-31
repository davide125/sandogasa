# Reviewing pull requests

This file says how a pull request is reviewed and landed here, and how
its effect on the next release is decided. It is written for
maintainers and for contributors alike, and for the agents either of
them works with: a contributor who knows what review checks can make it
hold before opening the pull request, and one who knows how releases
are decided can tell when their change will reach crates.io and the
distributions.

[`CONTRIBUTING.md`](CONTRIBUTING.md) says what a contribution includes;
this file says what happens to it afterwards. [`RELEASING.md`](RELEASING.md)
has the release procedure itself.

## What happens to a pull request

1. **Triage.** A maintainer checks that the linked issue carries its
   kind and a `tool::<name>` or `crate::<name>` label for each tool or
   crate the pull request touches, and adds what is missing. A first
   pull request also needs a maintainer to approve its CI run.
2. **Assignment.** The maintainer who starts the review assigns the
   pull request to themselves, so others can see it is taken and whose
   turn it is.
3. **Review**, as below, ending with the change's effect on the next
   release: which milestone the issue goes in, and whether a release is
   cut for it.
   The maintainer submits it as a review (`gh pr review`, or "Review
   changes" in the web UI), not as a comment, since only a review
   clears GitHub's review request, and approves a contributor's pull
   request before landing it.
4. **Follow-ups.** Small fixes are usually made by the maintainer as
   commits on the contributor's branch, which "Allow edits by
   maintainers" permits. Larger ones, or anything that changes the
   design, go back to the contributor as review comments.
5. **Landing** by fast-forward: the maintainer rebases the branch onto
   `main` if needed and pushes its exact head commit, which keeps each
   commit's author, hash and signature. The maintainer comments on the
   pull request before force-pushing a contributor's branch.
   Several approved pull requests can be stacked: rebase each onto the
   one before it, push them all, and land them in that order, each once
   its own checks and those of every one below it have passed. Nothing
   else goes to `main` until the last is in.
   Give each stacked pull request the branch below it as its base
   (`gh pr edit <n> --base <branch>`), so that its page lists only its
   own commits. A branch in a contributor's fork can't be a base: push
   its head commit here as a temporary branch for that. Once the one
   below is merged, and before deleting its branch, change the base to
   `main`, check that the page still lists only its own commits, and
   land it. Changing the base doesn't run CI again.

## What a review checks

- **Scope.** One identified thing, as the issue describes it. A pull
  request that also carries unrelated changes is asked to split them.
  A new tool or library crate, or a new approach to an existing one,
  needs its design agreed in the issue first.
- **Correctness**, including what the change does to the tools that
  share the code it touches. A maintainer may run an AI review
  alongside their own, but a person decides whether the change lands
  (see `CONTRIBUTING.md`, "AI-assisted contributions").
- **The checklist in the template holds**: `make check` passes, every
  changed file is at the coverage gate (`make cov-diff`), tests stay
  offline, and the CHANGELOG, man pages and README match the change.
  CI repeats most of it, but not `make cov-diff`.
- **The project's conventions** in [`AGENTS.md`](AGENTS.md): "Code
  style", "CLI behavior", "Workspace layout", "Files and external
  tools", "Performance" (a remote call per item in a loop is a finding)
  and "Testing and coverage".
- **The release impact**, below.

## What reviews here keep finding

Most findings are of a few kinds, in contributors' changes and in the
maintainers' own. Check a change against this list before opening the
pull request:

- **A write whose outcome isn't known is reported as failed.** After a
  timeout or a 5xx, the issue may have been filed, and "not filed, do it
  by hand" makes a second one. Say "not filed" only when the service
  refused the request or was never reached (#468, #477, #484).
- **A lookup that failed reads like an empty answer.** "No CVE found"
  and "the CVE source could not be asked" need different messages, and
  nothing is filed unasked on the second (#375, #484).
- **What was typed is lost when a later step fails.** Check tokens, keys
  and programs before the first question, and save or print the answers
  if something still fails (#468, #484).
- **Something writes without a person choosing it.** Enter never files,
  forks or replaces anything shared; neither does a config file, nor
  `--yes` where the evidence is missing (#468, #488).
- **A credential goes to the wrong place**: with another account's
  email, to another host, or into `{:?}` output (#358, #486, #487).
- **An external program is only tested when it works.** Include what it
  printed in the error, give it a time limit, and don't write all its
  input before reading its output (#468, #484).
- **The test data is too tidy.** Real packages have compat versions, a
  Vendor nobody expected and paths from before the `/usr` merges. Run
  the change on some, read-only or with `--dry-run` (#375, #466).
- **A public API can't grow**: a missing `#[non_exhaustive]`, a `String`
  as error, a long list of parameters (DEVELOPMENT.md, "Extensible APIs
  before 1.0"; #358, #375).
- **One of two sides is changed**: `hs-relmon` but not
  `cpu-sig-tracker`, the writer but not the reader, the code but not the
  message or README that describes it (#464, #488).

## Release impact: semver, milestones and releases

### Which crates semver covers

Only the library crates under `crates/` are public API. A tool's own
`src/lib.rs` is internal to the tool and never decides the version
bump (DEVELOPMENT.md, "A tool crate's library target is internal, not
semver surface"). A tool's command line, config file and JSON output
are not checked by `cargo semver-checks`, but a change that breaks
them is still marked `(breaking CLI)`, `(breaking config)` or
`(breaking JSON)` in the CHANGELOG.

### Running the check

For a pull request that touches a crate under `crates/`, run
`cargo semver-checks` on each such crate, against the last release on
crates.io:

```sh
cargo semver-checks --package sandogasa-cve --package sandogasa-jira
```

A new crate has no release to compare against, so it is skipped. The
whole workspace (`make semver-checks`) takes over ten minutes, which is
why CI does not run it. The pull request template asks contributors
to run it on the crates they changed and say in the description what
it reported: no break, or which break and why the change needs it. A
reported break does not stop a pull request; it decides the milestone
and what happens next, as below. The maintainer runs the check again
before landing, since `main` may have moved.

### Choosing the milestone

The workspace shares one version, so the release impact of a pull
request is decided for the workspace, not per crate. The linked issue
goes in the milestone that matches:

| The change | Before 1.0 | After 1.0 |
| --- | --- | --- |
| A fix, or nothing a caller can see | `Next patch` | `Next patch` |
| New public items, crates or tools | `Next patch` | `Next minor` |
| A break `cargo semver-checks` reports, or a `(breaking ...)` CHANGELOG entry | `Next minor` | next major |

The milestone goes on the issue, not on the pull request. When review
finds a different impact than the issue was filed with, the maintainer
moves it.

### When a pull request breaks a crate's API

Once a break is on `main`, the next release from `main` is a minor one
(a major one after 1.0). So before landing it, the maintainer picks
one of these:

- **Avoid the break**, usually with a commit on the branch: keep the
  old function as a deprecated wrapper around the new one (and add it
  to `DEPRECATIONS.md`), or add a new item next to the old one instead
  of changing it.
- **Split the pull request**, landing the parts that break nothing now
  and the rest with the next minor release.
- **Accept the break**: move the issue to `Next minor`, and look at the
  `1.0` milestone (#216) for API work that can go into the same
  release, since the break has already paid for the bump
  (DEVELOPMENT.md, "Extensible APIs before 1.0").

If enough fixes are waiting unreleased on `main` when a break is
accepted, the maintainer cuts a patch release first, so users get
those fixes without waiting for the minor release, and lands the break
after it. The minor release then carries the break together with the
`1.0` work it makes room for.

### Cutting a release to unblock

Releases are not on a fixed schedule. A maintainer cuts one for a pull
request when something outside this repository waits on it being
published:

- a fix for a bug users of a released tool are hitting;
- a contributor's next step that needs the change on crates.io or in a
  distribution package, such as another project depending on a new
  library crate;
- a new crate whose name has to be claimed on crates.io before work
  on it continues elsewhere.

Otherwise, the change ships with the next release. A contributor who
needs a release says so in the pull request, with what it unblocks.

## New crates and tools

A pull request that adds a library crate or a tool is also checked
for:

- the design agreed in its issue, including why each piece goes in the
  crate it does: logic about a service in general goes in that
  service's client crate, and only a domain's conventions in the
  domain crate;
- an API that can grow without breaking (DEVELOPMENT.md, "Extensible
  APIs before 1.0"): `#[non_exhaustive]` on response models and on
  enums that are not closed by nature, options structs, typed errors;
- the workspace layout: its own `README.md`, the license files linked
  to the root's, dependencies through `[workspace.dependencies]`, a
  `description` of 80 characters or fewer, and for a tool, a man page
  and an entry in the root README;
- a crate name that is free on crates.io. Contributors do not publish
  a crate themselves, not even a placeholder: the maintainers publish
  every crate in the workspace together, at the shared version.

A maintainer adds the new crate's or tool's label when it lands.
