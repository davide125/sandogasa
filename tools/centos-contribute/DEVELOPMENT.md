<!-- SPDX-License-Identifier: Apache-2.0 OR MIT -->

# centos-contribute: design notes

Rules that changes to this tool must keep. What the tool does is in
[README.md](README.md).

## Each part of a contribution is a subcommand

The tool takes a subcommand, and has no flags of its own beyond
`--help` and `--version`: `contribute`'s flags are `contribute`'s
(`flow::RunArgs`). Another part of the way, from the merge request on,
is another subcommand with its own module and arguments, never a mode
of `contribute` chosen by a flag. A message that tells the person what
to run spells the subcommand.

## Every question has a flag, and only a terminal is asked

A prompt goes through `ask.rs`, and each has a flag that answers it.
`ask::flag_or_ask` is the shape: the flag's value, else the question
at a terminal, else an error naming the flag. `--json` counts as no
terminal. Adding a question means adding its flag in the same change,
and a row to the README's table.

In `contribute`, `--yes` answers confirmations only, and never one that
writes: filing takes `--file` as well, and forking takes `--fork`.
Neither can be a config default, so `[defaults.contribute]` cannot file
or fork on every run: `--fork` is in `sandogasa_cli`'s `NEVER_DEFAULTED`,
and `--file` in its `NEVER_DEFAULTED_SWITCHES`, as other tools have a
`--file` that takes a path. `propose-update --yes` does file: see "A
request is filed with `--yes`, and the token is checked first".

Enter never writes outside this machine either. The questions that
file an issue, make a fork and file a request for an update answer no
to it: an Enter typed ahead, or one meant for the question before, must
not publish anything. A new question that writes somewhere others can
see follows them.

These rules keep a person from typing for nothing:

- A flag with no use on the path taken is refused, never ignored: it
  would look as if it had been honored. `--issue` conflicts with every
  flag a draft is made from, and `kind::check_flags` and
  `kind::check_embargoed` refuse the rest.
- What the tool already knows is said before a question whose answer
  it could make moot. The open issues a search found are shown, and
  one of them can be taken, before a summary and a description are
  asked for (`flow::issue_for`); a summary is measured as it would be
  filed, with an enhancement's `RFE: `, where it is given
  (`flow::fits`), not once everything has been looked up.
- What can fail is tried before the questions it would waste. The
  report's key is fetched and checked before the report is asked for
  (`embargo::run`), and when `gpg` still fails afterwards, a terminal
  is shown what was typed.
- Text of several lines (`ask::text`) is kept as typed: every line's
  indentation, the first one's too (`ask::unpadded`). A question whose
  answer may be code or a file's contents, such as a reproducer, asks
  with it, never with `ask::line`.
- A flag that a later answer leaves without a use is named as left
  out, where refusing it would throw away the answers given since
  (`flow::left_out`, when a public fix turns into a report by mail).

## A security fix says whether its issue is public before anything else

`security` is one kind with two paths, and which one is the first thing
settled after the kind (`flow::is_embargoed`), before the CVEs are
asked for and before any lookup:

- `--embargoed`, or a flag only the report has (`--impact`,
  `--no-encrypt`), says the issue is embargoed. `--cve` names public
  CVEs and `--issue` an issue anyone can read, so either says it is
  not. Each of those flags also says the kind, for a run without
  `--type` (`kind::Given::security`).
- Otherwise a terminal is asked, and Enter answers that it is not
  embargoed. That is the safe default only because of the next rule: a
  public fix has every CVE checked before anything is searched or
  drafted.
- Without a terminal there is no default: the run stops, naming
  `--cve` and `--embargoed`.
- A flag about a Jira issue or a fork is refused once the issue is
  embargoed, whichever way that was said (`kind::check_embargoed`).

A public security fix names at least one CVE; with none it is a
`bugfix`. Several CVEs follow `cpu-sig-tracker jira`: one search for
each, the issue a CVE already has on the release is used, and one
draft covers the rest (`flow::issue_for`). The merge request names
every issue, so `--issue`, the outcome's `issues` and `guide::steps`
all take several, and the work branch is named after the first.

## The embargoed path is handed nothing that could publish

`flow::run` branches to `embargo::run` as soon as a security fix is
known to be embargoed, before the Jira login is read or any client is
built. `embargo.rs` takes no Jira, CVE or GitLab client, and writes one
file: Red Hat's public key, in the cache directory. Keep it that way:

- Nothing about the report goes to disk: no draft file, no cache entry.
- The package is taken as typed. `flow::run` reads its release, which
  looks nothing up (`source::place` with no `rpm`), so that a SIG's
  build is not reported to Red Hat; `rpm` and `fedrq` are not run. The
  test `an_embargoed_report_resolves_nothing` holds that.
- The report carries nothing of the person's machine it was not given
  for. An RPM file is named by the build its name spells, not by its
  path (`source::Placed::reported`), and a path the person did give is
  labeled as a file, since no package was looked up for it.
- The subject is a constant. It is never encrypted, so it must never
  carry anything from the report.
- An unencrypted report is never put on a command line (`xdg-email
  --body`), where `/proc` shows it to every user of the machine. The
  encrypted one may be.
- Encryption fails closed. `--encrypt`, and a run with nobody to ask,
  send nothing when it fails; only a person answering at a terminal can
  choose clear text, and Enter answers no.
- The report is written to `gpg` from a thread while its output is
  read (`embargo::encrypted_to`). `gpg` writes as it reads, so writing
  everything first stops both sides once the pipes are full, at about
  64 KiB.
- The key is pinned by fingerprint (`embargo::FINGERPRINT`) and checked
  with `gpg --with-colons --show-keys` each time it is used, the cached
  copy included: exactly one key in the file, that fingerprint, not
  revoked or expired, with an encryption key that is neither. A
  download that fails the check is deleted, not cached.
- `flow`'s test `an_embargoed_report_looks_nothing_up_and_writes_nothing`
  points every service at a local server and asserts it got no request.
  A change that makes it fail is a change to reconsider, not a test to
  relax.

A public security fix checks that each of its CVEs is public
(`sandogasa_cve::disclosure::record`, in `flow::all_public`) before
it searches or drafts. One that is not stops the run for all of them,
and sources that cannot answer are an error, not "public": an issue
filed for an embargoed CVE cannot be taken back. Each source has
`flow::CVE_TIMEOUT` to answer, as in `cpu-sig-tracker sync-updates`.

The two ways of not being public are told apart. A CVE Red Hat holds
back (`Record::Pending`) is embargoed, and the path by mail is offered
with Enter answering yes. One no source has a record of
(`Record::Missing`) reads the same whether it is reserved or mistyped,
so the message says to check it, and the path by mail is offered with
Enter answering no: a typing mistake must not end as a report to Red
Hat Product Security.

## The package is whatever the person has, and the source package is found

`--package` takes a name, a build, an RPM file or a file's path
(`sandogasa_pkgref::Reference`), and `source.rs` turns it into the
source package a change goes to, in two steps that stay in this order:

1. `source::place` says whose build it is, and ends the run for a
   CentOS SIG's, EPEL's or Fedora's (`sandogasa_cbs::origin`).
2. `source::settle` finds the source package, and the branch when the
   evidence names one.

Keep these when changing it:

- **The best evidence first: a header, then the release, then the
  repositories.** A header (`sandogasa_pkgref::Rpm`) names the source
  RPM and carries the Vendor, which is the only thing that names every
  SIG: a release ending `.el10s` says a SIG built it and not which, and
  a plain `.el10` is CentOS Stream's or EPEL's.
- **A bare name never reads the local system.** It names a package, not
  this machine's copy: someone running a SIG's `systemd` and typing
  `systemd` means CentOS Stream's. A header is read for what points at
  one thing only: an RPM file, a build typed in full, a file's path.
- **An installed package is evidence only when it is an EL build.** On
  a Fedora workstation `/usr/bin/python3` is Fedora's, and says nothing
  about the package meant. An RPM file's own header always counts.
- **A name is a source package's first, and anything else second**
  (`sandogasa_pkgref::resolve::found`), in each release on its own.
  GitLab is not asked whether a name is a package: `rpms/zlib` and
  `rpms/python3` keep a `c10s` branch, and CentOS Stream 10 builds what
  they were from `zlib-ng` and `python3.12`. A dist-git branch whose
  release does not build the package is dropped from the choice for the
  same reason.
- **Only released branches are asked.** They are the `c<N>s` branches of
  `rpms/centos-release` (`stream::released`); a package may have a
  branch for a release still to come, which `fedrq` has no repositories
  for. Such a branch stays in the choice, and with `--branch` the name
  is taken as given.
- **One `fedrq` process per release, side by side**
  (`sandogasa_fedrq::Fedrq::providers`,
  `sandogasa_pkgref::resolve::across`), and EPEL is asked only when
  CentOS Stream has the name nowhere. The first lookup of a release
  downloads its package lists, about twenty seconds, so every lookup
  prints a line saying what it is asking.
- **A `--branch` against a build's release follows the rule for a
  derived field**: confirmed at a terminal with the release as the
  default, kept and reported under `--yes` or with nobody to ask.
- **A header speaks for the release its build was made for.** With
  another branch wanted, neither the source RPM it names nor a source
  RPM's own name is taken: the package is looked up in that release.
- **Without `fedrq` the tool still works for a source package's name**,
  and says it took the name as given. Anything only a lookup could
  resolve is an error naming `fedrq`, before GitLab or Jira is asked.
- **A lookup that fails is passed over once the branch is known**, the
  same way, and without one the error names `--package` and
  `--branch`. Advice in an error has to be something that works: a
  message must not send the person to flags that run the same failing
  step again. `Settled::assumed` records that the name was taken
  unchecked, for the message when it has no repository.
- **What nothing confirmed is filed only by a person who is asked**
  (`Settled::assumed`): `--file --yes` refuses it. A name can be wrong and
  still have a branch for the release, as `zlib` has in c10s, which
  builds `zlib-ng`, and an issue cannot be taken back.
- **The repositories asked are one architecture's**: this machine's, or
  `--arch`'s (`FedrqLookup::with_arch`, in `flow::Env::detect`). It is
  never taken from a build's own name, which may end `noarch` or
  `i686`, neither of which has repositories. A name nothing answers to
  says whose packages were looked among (`flow::among`).
- **EPEL that cannot be asked is said to be that.** The probe's failure
  is a warning, and the sentence for a name nothing answers to says
  EPEL could not be asked, never that EPEL does not have it.

SIG repositories are not searched, so a SIG's package given by its bare
name is not recognized as one. Supporting EPEL and SIG contributions,
instead of pointing to their documentation, is left for later.

## A token goes to Jira only with its account's email

Red Hat's Jira is an Atlassian Cloud site: a token logs in with the
email of the account it belongs to. `JiraClient::for_site` sends a token
that comes without an email as a bearer token, which is a self-hosted
Jira's way, and Red Hat's answers it with 403. Paired with another
account's email it is refused with 401, which reads as a token that has
expired. So, for an `atlassian.net` site, `jira::login` takes the rule
from `sandogasa_config::jira_login::cloud`, which `cpu-sig-tracker` and
`cbspkg` share:

- The keyring is asked only for the entry of the email in use. Asked
  for the site alone, libsecret answers with any account's entry, such
  as the one `cpu-sig-tracker config` keeps while the email is still in
  that tool's own file.
- `JIRA_TOKEN` counts only beside `JIRA_EMAIL`. Set alone it is left
  unused and the saved login is used: it may be another Jira's, which
  Red Hat's is not to be handed, and a saved email does not make it
  this account's.
- The config file's token counts only for the email it was saved with:
  the `[jira] email` in the same file (`jira_login::FileToken`), where
  `config` keeps it, or the shared one when that file has none. For a
  login of another account, such as the one `JIRA_EMAIL` names, it is
  left unused.
- A token left unused is in the login's `unused`, and the run warns
  about each one before the lookups, with what to set.
- A run with no login offers `config` only where it could give the run
  one. `config` keeps the saved email unasked and saves a token for
  it, so with `JIRA_EMAIL` naming another account
  (`jira::other_account`) the run says what to set instead.
- An email that only another tool's file holds is not used unasked.
  `config` offers it (`sandogasa_config::identity::prompt`) and
  `settle` moves it to the shared file, as for every sandogasa tool.
- A search Jira refuses with 401 or 403 while logged in is reported as
  a refused login, naming `config` (`flow::search_failure`).

## A filing that fails says whether the issue may exist

An issue cannot be taken back, so "not filed" is said only when it is
certain: Jira refused the issue, or was never reached
(`sandogasa_jira::CreateError::NotFiled`). After any other failure (a
timeout once the request was sent, a gateway's error, an answer that
does not parse) the message says the issue may exist, and gives the
search for what the person reported in the last day ahead of the link
that files by hand. The wording up to that search is
`sandogasa_rhel_jira::issue::filing_failure`'s, shared with
`cpu-sig-tracker jira`; `flow::filing_failure` adds how to come back
with the key and the link that files by hand. The request is sent once
and never retried.

`propose-update` follows the same rule for its request in GitLab
(`propose::filing_failure`, over `sandogasa_gitlab::CreateError`): only
a request GitLab refused, or never got, is to be filed by hand. After
any other failure the message names the tracker to look in, and says
that running the command again finds a request that is there. A 401 or
403 says how to replace the token, by where the one in use is from
(`gitlab::replace`).

## The printed steps are enough to do the work by hand

`guide::steps` is what the person follows once the tool is done, so
each command has to do what its step says on a checkout as the steps
before left it. A step that makes a new file says to `git add` it:
`git commit -a` takes only the files git has already, and a patch left
out leaves a merge request whose spec names a patch it does not carry.

## Contributors cannot upload sources

`centpkg new-sources` works for Red Hat's maintainers only. No step the
tool prints or runs uploads to the lookaside cache, and
`guide`'s test `no_step_uploads_sources` holds that. This is also why
there is no `update` kind (a version bump needs a new tarball) and no
`backport` kind yet: when they come, their steps have to route the
sources through the maintainer.

## Source-git is refused per branch, not per package

A package with a live project under `redhat/centos-stream/src` may be
maintained there, with its dist-git repository generated. The project
is found in the group's listing with `archived=false` and subgroups
(`sandogasa_gitlab::GroupClient::live_projects`), because the group
also holds archived mirrors of packages that moved back to dist-git,
and an anonymous `GET /projects/:path` does not say whether a project
is archived.

A live project is not enough. Some were left unarchived when the
package went back to dist-git (`openssl` has one branch there, `c9s`,
last changed in 2022), and others carry some releases only. A branch
is refused only when the project has a branch of the same name that
dist-git has not left behind (`sandogasa_cbs::source_git_left_behind`):
dist-git's newest commit is no more than a year after source-git's.

The year is wide on purpose. Commits made straight to dist-git (a mass
rebuild, a gating change) sit months ahead of a quiet source tree that
is still where changes go, while the abandoned branches are years
behind. Read from the 36 live projects when this was written, the
kept-up branches were at most 25 days behind dist-git, three quiet ones
four to six months, and the abandoned ones two years or more.

Keep these when changing it:

- A project passed over is said, with both dates, in the output and in
  `notes`. The call is an inference, and a release's source-git branch
  may exist without being public, so the person has to be able to
  check it.
- A date GitLab does not give counts for source-git: a branch that is
  there is refused until dist-git is known to have moved on.
- With branches left out, the one remaining is asked for, never picked.
  Someone who meant the source-git release must not find themselves
  drafting an issue for another.
- The kernel has a project per release
  (`sandogasa_cbs::SourceGitProject::Release`) and no branch to weigh:
  it is refused whatever the branch, before its branches are read.

## A proposed update is requested in the SIG's tracker, in the SIG's form

`propose-update` files in `CentOS/proposed_updates/sig`
(`propose::TRACKER`), never in the SIG's repository for the package.
That repository may not exist yet, and its issues are the SIG's
tracking issues, with the labels, assignee, status and dates a SIG
member sets. The request sends none of those: someone outside the SIG
cannot set them, and a label that does not exist would be created.

The title and body are `sandogasa_cbs::tracking_body`'s, which
`cpu-sig-tracker file-issue` writes too. What a request says is changed
there, for both tools, and nothing here writes a line of its own. What
is here is which merge request, what is noted, and the filing.

The SIG's repository for the package is still read, to find a merge
request the SIG tracks already. The search is by the merge request's
URL, in that project and in the tracker: the same search over the whole
`CentOS/proposed_updates` group is one GitLab answers with an error.

An issue is for the merge request when its `- **MR**:` line names it
(`sandogasa_cbs::tracking::tracked_mr_url`). One that mentions the URL
elsewhere is not: an issue for another package can say that it waits
for this merge request. A request someone wrote by hand without that
line is not found either. An open issue comes before a closed one,
wherever it is (`propose::already`), so a closed tracking issue does
not hide an open request.

A draft merge request is proposed with a note, as a merged one is. The
request's title leaves the `Draft:` mark out
(`sandogasa_gitlab::without_draft_prefix`), and its `MR` line keeps the
merge request's own title.

## What a request says is read anonymously

The merge request, the SIG's issues, the RHEL issues and the CVE
sources are read without a login, the tool's Jira login included
(`propose::rhel_issues`). The request is public, so it may hold only
what anyone can read: a RHEL issue Jira does not show an anonymous
reader is named without its status, and its CVEs are not read. Logging
in to read more would copy what is not public into a public tracker.

The RHEL issues are read in one search, `key in (…)`: Jira's
`search/jql` answers with the issues its reader may see and leaves the
others out, so one that is not public does not fail the search.

## A lookup that failed is not an empty answer

A Jira that could not be asked leaves the request without the issues'
statuses and without the CVEs only those issues name. CVE sources that
did not answer leave a line that says "not rated yet"
(`CveFacts::answered`). Each is noted in its own words, and no note
says that a source has nothing when the source was not read.

`--yes` does not file such a request (`unread` in `propose::run`): the
next run finds it and files nothing, so it would stay incomplete. The
request is shown, and the error lists what was not read. At a terminal
the same list comes before the question.

`CveFacts` tells only whether any source answered. A CVE one source
failed on, and another has no rating for, still reads "not rated yet"
without a note.

## A request is filed with `--yes`, and the token is checked first

`--yes` alone files a request, where `contribute` needs `--file` too.
The workspace rule is about a place the author cannot edit afterwards,
which Red Hat's Jira is; the author of a GitLab issue can edit and
close it.

`--yes` does not file for a merge request that nothing but the name of
its branch ties to the checkout (`propose::from_checkout`): the only
open one from a branch of that name, at another commit than the
checkout's. Forks share branch names, `c10s` most of all, so it can be
someone else's, and a request asks the SIG to act on it. It is
`contribute`'s rule for a package nothing confirmed: only a person who
is asked files it. A merge request at the checkout's commit, one given
by its URL and one picked among several have the person's word, and
`--yes` files those. The refusal comes at the listing, before anything
else is read, and names the URL to give.

What a run that files needs is checked before anything is read or
asked (`propose::filer`): somebody to confirm, or `--yes`, and a GitLab
token that GitLab takes (`sandogasa_gitlab::token_verdict`). A run that
could not file stops at once, not after the CVE sources' pace or a
typed reason. A GitLab that cannot be asked says nothing about the
token, so the run goes on. `--dry-run` looks for neither, and reads no
credential at all.

The token is the one the sandogasa tools share (`gitlab.rs`):
`GITLAB_TOKEN`, the keyring entry for the GitLab instance, then
`[gitlab] access_token` in this tool's file. `config` asks for it
without requiring it, and `config.rs` runs the Jira part and the GitLab
part, each only when `--token` names no other host.

## `git` gets a time limit, and its own words are kept

`propose-update` asks `git` for the branch, the remotes and the commit
(`propose::git`). Each command is stopped after `propose::GIT_LIMIT`,
and both its outputs are read while it runs. When `git` fails, the
error has what it printed: "not a git repository" and "detected dubious
ownership" need different fixes. Only `git rev-parse HEAD` may fail, on
a branch nothing is committed to.

## The Jira drafting is shared

What Red Hat expects of an issue (one affected version per branch, the
priority from the CVE's severity, what an empty search can mean) is
`sandogasa_rhel_jira::issue`, which `cpu-sig-tracker jira` uses too.
A rule about RHEL issues goes there, so both tools follow it; what is
here is the questions, the flags and the order.

## Tests

The flow's tests run the whole of `flow::run` against one local server
standing in for GitLab, Jira and the CVE sources
(`CENTOS_CONTRIBUTE_*_BASE`), with prompts scripted by
`sandogasa_config::test_support::Answers` and `centpkg`, `gpg` and
`xdg-email` replaced by shell scripts (`prep::tests::fake_tools`,
`embargo::tests::fake_tools`). The crate has no library target, so the
keyring `sandogasa_config::keyring_fn!` gives its tests is in memory.

A stand-in that runs the real `git` keeps the developer's config out
(`GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`): with
`commit.gpgsign` set there, its commit would ask for their key.

`propose-update`'s tests run `propose::run` against a server of the
same kind, with `git` replaced by a script that answers for the branch,
the commit and the remote (`propose::tests::World::checkout`).

Neither `fedrq` nor `rpm` is run by a test. `flow::Env` carries both:
`lookup`, which `source::tests::Repositories` replaces with a table of
what each release answers, and `rpm`, which `source::tests::fake_rpm`
replaces with a script printing one header line. The world's default
environment has neither, as on a machine without them.
