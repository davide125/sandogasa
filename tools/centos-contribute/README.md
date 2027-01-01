<!-- SPDX-License-Identifier: Apache-2.0 OR MIT -->

# centos-contribute

Guides a contribution to a [CentOS Stream](https://www.centos.org/centos-stream/)
package, from "I have a change" to the merge request.

A change to a CentOS Stream package needs three things: an issue in the
RHEL project of Red Hat's Jira naming the package and the release, a
fork of the package's repository under
[`redhat/centos-stream/rpms`](https://gitlab.com/redhat/centos-stream/rpms),
and a merge request whose commits name the issue.
`centos-contribute contribute` asks which package and what kind of
change, finds or files the issue, offers to fork the package and check
it out, and prints the steps that are left. The package can be named by what is at
hand: a binary package, a build, an RPM file or a file on disk. A
security issue that is not public goes to Red Hat Product Security by
mail instead, and touches nothing public.

Until CentOS Stream ships the change, the
[CentOS Proposed Updates SIG](https://sigs.centos.org/proposed_updates/)
can carry it. `centos-contribute propose-update` files the request for
the merge request in the SIG's tracker.

## Installation

```
cargo install centos-contribute
```

The fork and checkout run `centpkg` and `git`
(`sudo dnf install centpkg git-core`; on CentOS Stream and RHEL,
`centpkg` is in EPEL). `centpkg fork` needs a GitLab API token in
`~/.config/rpkg/centpkg.conf`, as `token = <token>` under
`[centpkg.distgit]`.

A package named by anything but its source package's name is found
with [`fedrq`](https://fedrq.gtmx.me/) (`sudo dnf install fedrq`), and
`rpm` reads the header of an RPM file or an installed package. Without
`fedrq` a name is taken as the source package's.

`propose-update` files its request with a GitLab personal access token
with the `api` scope, which `centos-contribute config` asks for. Without
a merge request's URL it reads the checkout in the current directory
with `git`.

A report of a security issue that is not public is encrypted with `gpg`
(`sudo dnf install gnupg2`) when it is installed, and opened in a mail
client with `xdg-email` (`sudo dnf install xdg-utils`) when there is a
desktop session; without them the report is printed to send by hand.

## Usage

```
centos-contribute config [--all] [--token <host>]
centos-contribute contribute [--package <package>] [--type <type>]
    [--branch <branch>] [--arch <arch>] [--cve <id>]... [--summary <text>]
    [--description <text>] [--description-file <path>]
    [--priority <level>] [--upstream <url>]... [--issue <key>]... [--file]
    [--fork | --no-fork] [--yes] [--dry-run] [--explain] [--json]
    [--verbose]
centos-contribute contribute --embargoed [--package <package>]
    [--branch <branch>] [--description-file <path>]
    [--affected-version <text>] [--environment <text>]
    [--reproducer <text>] [--exploit <text>] [--disclosure <text>]
    [--impact <text>] [--encrypt | --no-encrypt] [--dry-run] [--json]
centos-contribute propose-update [<merge request URL>] [--note <text>]
    [--dry-run] [--yes] [--json] [--verbose]
```

Each part of a contribution is a subcommand. A flag set for every run
goes in the config file's `[defaults.<subcommand>]` table, such as
`branch = "c10s"` under `[defaults.contribute]`. `file` and `fork` are
refused there: a run files or forks only when its command line says so.

## Subcommands

### `config`

Asks for your Atlassian account's email and an API token, checks them
with Red Hat's Jira, and keeps the email where the sandogasa tools share
it and the token in the desktop keyring. When there is no keyring, the
token is in `~/.config/centos-contribute/config.toml`, with the email it
belongs to. Where `cpu-sig-tracker` has a login, it offers its email and
takes its token from the keyring. `--all` asks for everything again.

`JIRA_EMAIL` and `JIRA_TOKEN`, set together, override both for that run
only, and are never saved: `config` doesn't read them. A token is used
only with its account's email, and one found without it is left unused,
with a warning that says why:

- `JIRA_TOKEN` without `JIRA_EMAIL`: the saved login is used;
- the config file's token, when the login is for another account than
  the one it was saved for, as with `JIRA_EMAIL` naming one: that
  account's token is taken from the keyring, and without one the run is
  not logged in.

It then asks for the GitLab token `propose-update` files with, and
checks it with GitLab. Enter leaves it out: nothing else needs one. The
token is kept in the keyring entry the sandogasa tools share for the
GitLab instance, so one that `cpu-sig-tracker config` or `cbspkg config`
set up is found without asking (as `[gitlab] access_token` in the config
file when there is no keyring). `GITLAB_TOKEN` overrides it.

`--token <host>` with one service's host asks for that token alone:
`centos-contribute config --token gitlab.com` sets up the GitLab token
without a Jira login.

### `contribute`

Run it with no flags and it asks for everything, in order. Each
question has a flag that answers it instead. Without a terminal, or
with `--json`, nothing is asked: a missing answer is an error that
names its flag.

| Question | Flag |
|---|---|
| Which package? | `--package` |
| What kind of contribution? | `--type` |
| Which CentOS Stream branch? | `--branch` |
| Is the issue embargoed? (`security`) | `--embargoed`; `--cve` says it is not |
| Which CVE or CVEs does it fix? (`security`) | `--cve`, once for each |
| One-line summary | `--summary` |
| Description | `--description`, `--description-file` |
| Upstream commit, issue or merge request | `--upstream` |
| File this issue? | `--file` with `--yes` |
| Fork the package and check it out? | `--fork`, `--no-fork` |
| The security report's details (an embargoed issue) | `--affected-version`, `--environment`, `--reproducer`, `--exploit`, `--disclosure`, `--impact` |
| Encrypt the report? (an embargoed issue) | `--encrypt`, `--no-encrypt` |

#### Naming the package

`--package`, and the question it answers, take any of:

| Given | Read as |
|---|---|
| `zlib`, `zlib-devel`, `pkgconfig(zlib)` | a name: a source package's, a binary package's, or a Provide |
| `zlib-1.2.11-40.el9`, `zlib-1:1.2.11-40.el9.x86_64` | a build, as `rpm -q` prints it |
| `zlib-1.2.11-40.el9.src.rpm`, `./zlib-devel-1.2.11-40.el9.x86_64.rpm` | an RPM file |
| `/usr/lib64/libz.so.1` | a file the package ships, by its full path |

The change goes to the source package, which `fedrq` finds in the
release's repositories: the name as a source package first, then as a
binary package, a Provide or a file. The tool says what it found when
that is not what was typed:

```
zlib-devel comes from the source package zlib-ng in c10s.
```

Releases build the same name from different source packages: `zlib-devel`
comes from `zlib` in CentOS Stream 9 and from `zlib-ng` in 10. The
release looked in is, in this order:

- `--branch`'s;
- the one a build was made for: `.el9` in its release is `c9s`, which
  also settles the branch;
- every released CentOS Stream branch. When they agree, the tool carries
  on, and the one release that builds a package is its branch. When
  they differ, it shows each release's source package and asks which
  release the change is for; without a terminal that is an error naming
  `--branch`.

A name or a path is looked up among the packages built for this
machine's architecture. `--arch` names another, for a package built for
that one alone: `grub2-efi-aa64` is in CentOS Stream's `aarch64`
repositories and in no other's. When nothing answers to what was typed,
the tool says whose packages it looked among.

A Provide several packages share (`webserver`) is asked about the same
way. A `--branch` that disagrees with a build's release is confirmed at
a terminal, with the build's release as the default; under `--yes` or
without a terminal the flag is kept and the disagreement reported. A
branch whose release is not out yet cannot be looked in: with
`--branch c11s` the name is taken as the source package's.

When `fedrq` fails to answer, the run stops and names `--package` and
`--branch`. With the branch known, from `--branch` or a build's
release, a lookup that fails is passed over instead: the name is taken
as the source package's, or for an RPM file the one its header names, and
the tool says so. As nothing then confirmed that CentOS Stream builds the
release's package from it, the draft says that too, and `--file --yes`
does not file it.

The header of an RPM file, of a build typed exactly when it is
installed, and of the installed package that owns a file is read with
`rpm`. Its Vendor says whose build it is, and it names the source
package without a lookup for the release the build was made for. For
another branch (`zlib-devel-1.2.11-40.el9.x86_64.rpm` with
`--branch c10s`) the package is looked up in that release, like a name.
An installed package counts only when it was built for an EL release,
so a Fedora system's own `/usr/bin/python3` is looked up like any path.
A bare name is never looked for on the local system.

##### Packages that are not CentOS Stream's

A package from a CentOS SIG or from EPEL is installed beside CentOS
Stream's, and a change to it goes to that project. The tool tells them
apart by the Vendor in the header and by the release, says whose build
it is, points to that project's documentation, and stops before
anything is searched, drafted or forked:

| Whose | Told by | Sent to |
|---|---|---|
| A CentOS SIG | Vendor `CentOS <name> SIG`; a release ending `.hs.el10`, `~proposed.el10`, `.el10s`, `.el10iv` | the SIG's page under <https://sigs.centos.org/>, or that list |
| EPEL | Vendor `Fedora Project` on an EL build; a package only EPEL's repositories have | <https://docs.fedoraproject.org/en-US/epel/> |
| Fedora | a release ending `.fc45` | nowhere: the run stops |

```
$ centos-contribute contribute --package systemd-258-1.hs.el10.x86_64
error: systemd-258-1.hs.el10.x86_64 is a build of the CentOS Hyperscale
SIG, not of CentOS Stream: a change to it goes there. See
https://sigs.centos.org/hyperscale/
```

SIG repositories are not searched, so a SIG's package given by its bare
name is reported as one CentOS Stream does not have. When EPEL's
repositories cannot be asked, the tool warns, and reports the name the
same way, saying that EPEL could not be asked.

#### Kinds of contribution

- **`security`**: a fix for a security issue. The tool asks first
  whether the issue is embargoed, that is, not public yet. One that is
  goes to Red Hat Product Security by mail: see "A security issue that
  is not public" below. One that is public is filed under its CVE or
  CVEs: see "A public security fix".
- **`bugfix`**: a fix for one bug. The summary and description are
  yours.
- **`enhancement`**: one improvement, such as enabling a build option.
  As `bugfix`, with `RFE: ` in front of the summary.

A flag that only a security fix takes says the kind without `--type`:
`--cve`, `--embargoed`, and the security report's own.

#### A public security fix

A public security fix names one CVE or more: `--cve` once for each (or
separated by commas), or typed on one line at the question. A public
fix with no CVE is a `bugfix`.

The tool checks with Red Hat's security data and cve.org that every CVE
is public. When one is not, it searches and drafts nothing for any of
them:

- A CVE Red Hat has with a disclosure date still to come, or none, is
  not public yet. At a terminal the tool offers the report by mail
  instead, and Enter answers yes.
- A CVE no source has a record of is mistyped, or reserved and not
  published yet. The tool says to check what was typed. At a terminal
  it asks whether the issue is not public yet, to go by mail, and Enter
  answers no.

A report taken up this way names the package, the branch's release and
the CVEs given. The flags a report has no use for (`--file`, `--fork`,
`--priority`, `--summary`, `--upstream`) are listed as left out.

Each CVE is searched on its own. An open issue for a CVE on the
branch's release is used as it is, and one draft covers the CVEs that
have none:

- for one CVE, the summary is the CVE's title; for several, it is
  yours, asked for or given with `--summary`;
- the priority comes from the most severe CVE (a `--priority` that
  disagrees is confirmed at a terminal);
- the description carries what Red Hat, NVD, cve.org and GitHub say
  about each CVE, after your own text.

The merge request then names every issue: those found and the one
filed.

#### The issue

Every issue is filed in the `RHEL` project as a `Bug`, with the package
as its component and the branch's release (`CentOS Stream 10` for
`c10s`) as its one affected version. An issue is for one branch: run
the tool again for another.

Open issues for the package are searched first. For a bug fix or an
enhancement they are listed as possibly related, and at a terminal one
of them can be taken instead of filing, before the summary and the
description of a new one are asked for.

A summary is at most the 255 characters Jira takes, counted with the
`RFE: ` an enhancement's gets. A longer one is refused before anything
is looked up, or asked for again at the prompt.

An issue in Red Hat's Jira cannot be edited once it is filed, only
commented on. The draft is shown exactly as it would be filed, field by
field, with what Jira's own metadata says it lacks, and:

- at a terminal, filing is confirmed, and Enter answers no;
- in a script, `--file --yes` files, once the package was looked up;
  `--yes` alone does not;
- `--dry-run` files nothing.

A draft that is not filed comes with the link that files it by hand and
the command to come back with, `--issue RHEL-<number>`, which skips the
search and the draft. `--issue` is given once for each issue the merge
request names, and is refused with what a draft is made from: `--cve`,
`--summary`, `--description`, `--description-file`, `--priority`,
`--upstream` and `--file`.

When Jira refuses the issue, or cannot be reached, the tool says the
draft was not filed. When the request was sent and no clear answer came
back (a timeout, a gateway error, an answer that cannot be read), the
issue may exist: the tool says so, and gives a search for the issues you
reported in the last day to look at before filing again.

Filing needs a login, which `centos-contribute config` sets up.
Without one, at a terminal, the tool offers to set it up and carries
on; otherwise it searches anonymously and shows the draft. It does not
offer when `JIRA_EMAIL` names another account than the saved login's:
`config` saves a login for the saved account, so the tool says to set
`JIRA_TOKEN` beside the variable, or to unset it.

#### The fork and checkout

Once there is an issue (filed, found, or given with `--issue`) the tool
offers to prepare the work, and Enter answers no. `--fork` does it
without asking and `--no-fork` skips it; `--yes` alone does not fork.

```
centpkg clone -a -b c10s zlib
centpkg fork                              # in zlib/
git switch -c c10s-RHEL-1234 origin/c10s
```

The work branch is named after the issue, the first of several.

A `./<package>` that is already a checkout of the package's CentOS
Stream repository is fetched and reused; any other directory of that
name stops the fork. A fork `centpkg` cannot make leaves the checkout
on its branch, with the fork among the steps left. `--explain` narrates
each command and pauses before it; `--dry-run` shows the commands and
runs none. Nothing is pushed, and no merge request is opened.

The steps that remain are printed last: the change itself, a local
build with `centpkg mockbuild`, a commit carrying `Resolves: RHEL-<n>`
(a line for each issue), the push to the fork, and the merge request
into the branch. A bug fix or a security fix adds a patch file, so its
commit step has `git add` for it before `git commit -a`.

#### Source-git packages

Some packages are maintained in source-git (the kernel, `qemu-kvm`):
they have a live project under
[`redhat/centos-stream/src`](https://gitlab.com/redhat/centos-stream/src)
and take merge requests against their source tree. For a branch
maintained that way the tool names the project and stops, before
anything is searched, filed or forked.

A project there does not cover every branch. A branch is source-git's
when the project has a branch of the same name, and dist-git's branch
is not more than a year ahead of it. Any other branch takes its change
in dist-git as usual, and the tool says what it found: no such branch
in the project, or one last changed on a date it gives, beside
dist-git's.

Without `--branch`, the branches maintained in source-git are left out
of the choice, and the choice is asked even when one branch remains.
The kernel has a source-git project per release, and is refused
whatever the branch.

#### A security issue that is not public

A security fix whose issue is embargoed follows
<https://access.redhat.com/security/team/contact>: the report goes to
`secalert@redhat.com` by mail. `--embargoed` says so, as does any flag
of the report itself; at a terminal it is the answer to "Is the issue
embargoed?", where Enter answers no. Without a terminal, a security fix
needs `--embargoed` or `--cve`.

On this path the tool looks nothing up on GitLab, Jira or the CVE
sources, files nothing, forks nothing and keeps nothing of the report
on disk; `--arch`, `--cve`, `--file`, `--issue` and `--fork` are
refused. A CVE id the issue has goes in the description.

The package goes into the report as it was given: neither `fedrq` nor
`rpm` is asked what a file or a build belongs to. A path is reported as
a file (`File:` in place of `Package:`), and an RPM file as the build
its name spells, without its directory. A build whose release
says a CentOS SIG made it still ends the run, with where that SIG is
documented, since its issues are not Red Hat Product Security's.

It asks for a description and, each optional, the affected version, the
environment, the steps to reproduce, how the issue is exploited, whether
a disclosure is public or planned, and the impact. The description, the
steps and the exploit take as many lines as they need, up to a line
holding only a full stop or to Ctrl-D, and each line keeps its
indentation. The
subject line says nothing about the issue.

With `gpg` installed the report is encrypted to Red Hat Product
Security's OpenPGP key, fingerprint
`77E7 9ABE 9367 3533 ED09 EBE2 DCE3 8235 97F5 EAC4`. The key is
downloaded from Red Hat and used only when `gpg` shows it to be exactly
that key, unexpired and able to encrypt; no keyring is changed. The
key is fetched and checked before the report is asked for.
`--encrypt` sends nothing when encryption fails; `--no-encrypt` skips
it. When encryption fails without `--encrypt`, a terminal is asked
whether to go unencrypted, and Enter answers no. If `gpg` fails once
the report is written, a terminal is shown the report as typed before
the error.

The tool sends no mail. With `xdg-email` and a desktop session it opens
a draft in your mail client, on confirmation; otherwise it prints the
mail. An unencrypted report is not put on `xdg-email`'s command line:
the draft opens with the recipient and subject, and the report is
printed to paste in.

Text given to `--description` and the report's other flags stays in the
shell's history: answer at the prompt, or use `--description-file`.

#### Examples

```
# Asks everything
centos-contribute contribute

# A bug fix, drafted and shown; filed after a confirmation
centos-contribute contribute --package zlib --type bugfix --branch c10s \
    --summary "zlib: inflate() crashes on an empty window" \
    --description-file bug.txt --upstream https://github.com/madler/zlib/pull/1

# The same from a script
centos-contribute contribute --package zlib --type bugfix --branch c10s \
    --summary "..." --description-file bug.txt --file --yes --no-fork

# A public CVE: summary, priority and description come from its sources
centos-contribute contribute --package zlib --cve CVE-2026-12345 --branch c9s

# A fix for two public CVEs
centos-contribute contribute --package zlib --branch c9s \
    --cve CVE-2026-12345 --cve CVE-2026-12346 \
    --summary "zlib: two overflows in inflate()"

# The issue exists: fork, check out, and print the steps
centos-contribute contribute --package zlib --type bugfix --branch c10s \
    --issue RHEL-1234 --fork

# By a binary package, a build, or a file: the source package is found
centos-contribute contribute --package zlib-devel --branch c10s --type bugfix
centos-contribute contribute --package zlib-1.2.11-40.el9.x86_64 --type bugfix
centos-contribute contribute --package /usr/bin/python3 --branch c10s --type bugfix

# A package built for another architecture than this machine's
centos-contribute contribute --package grub2-efi-aa64 --arch aarch64 \
    --branch c10s --type bugfix

# Not public yet: a report for Red Hat Product Security
centos-contribute contribute --package zlib --embargoed
```

#### JSON

`--json` prints one object: `package` (the source package),
`asked_for` (what was given for it, when that was something else),
`kind`, `embargoed`, `branch`,
`cves`, `found` (open issues on the release), `notes`, `draft` (the
fields as they would be sent), `draft_cves` (the CVEs the draft is
for), `priority_from`, `checks`, `filed`, `issues` and `issue_urls`
(the issues the merge request names), `prepared` (the checkout, its
branch and the fork's remote), `prepare_error`, and `mail` (`to`,
`subject`, `encrypted`, `body`, `opened`) for an embargoed report.

### `propose-update`

Asks the
[CentOS Proposed Updates SIG](https://sigs.centos.org/proposed_updates/)
to carry a change proposed to CentOS Stream, by filing a request for the
change's merge request in the SIG's tracker,
[`CentOS/proposed_updates/sig`](https://gitlab.com/CentOS/proposed_updates/sig),
whatever the package.

#### Which merge request

Give the merge request's URL. It has to be a public merge request of a
package under `redhat/centos-stream/rpms`, into a release's branch
(`c9s`, `c10s`) that CentOS Stream still ships. A closed one is refused,
and one that is merged already is proposed with a note saying so. So is
a draft, whose `Draft:` mark the request's title leaves out.

Without a URL, run it in the package's checkout. The tool reads the
branch checked out, its commit and the remotes with `git`, and looks
for the package's open merge request from a branch of that name:

- The package is the one a remote names: CentOS Stream's repository,
  the SIG's, or a fork made by `centpkg fork`.
- When several forks pushed a branch of that name, the merge request at
  the checkout's commit is the one.
- When none is at that commit, a single merge request is taken with a
  note that the checkout differs, and that only the name of its branch
  says it is the checkout's. `--yes` does not file a request for it: the
  error names the URL to give.
- Several that the commit does not tell apart are chosen from at a
  terminal, and listed in an error otherwise.

When `git` fails, the error has what it printed. A `git` command that
has not ended after 30 seconds is stopped.

#### The request

The request has the title and body of the SIG's own tracking issues:

```
zlib: Fix the crash on an empty window

Our fleet crashes daily.

- **MR**: [Fix the crash on an empty window](https://gitlab.com/redhat/centos-stream/rpms/zlib/-/merge_requests/3) — opened
- **JIRA**: [RHEL-1234](https://redhat.atlassian.net/browse/RHEL-1234) — In Progress
- **CVE**: [CVE-2026-70001](https://access.redhat.com/security/cve/CVE-2026-70001) — high (Red Hat: Important); [NVD](https://nvd.nist.gov/vuln/detail/CVE-2026-70001)
- **Release**: c10s
- **Affected build**: _(unknown)_
- **Expected fix**: _(unknown)_
```

- The first paragraph is `--note`, the reason the update is needed. At a
  terminal it is asked for when not given, and Enter leaves it out.
- There is a `JIRA` line for each RHEL issue the merge request
  resolves: the keys on its `Resolves:` lines, else the first
  `RHEL-<number>` it names, each with its status. An issue that is not
  public is named without a status. For a merge request that names
  none, the line says `_(not found in MR)_`, with a note that CentOS
  Stream needs one, which `contribute` finds or files.
- There is a `CVE` line for each CVE named by the merge request's title,
  the RHEL issues' summaries, or the CVE section of their descriptions,
  with its severity, Red Hat's rating first. A CVE that only the merge
  request's description names is left out, with a note naming it; the
  CVEs of an issue that is not public are among those.
- What could not be read is noted as that. When Red Hat's Jira does not
  answer, the issues have no status and the CVEs only they name are
  missing. A CVE that none of the CVE sources answers about reads
  `not rated yet`.
- The release is the branch the merge request is into. The builds stay
  `_(unknown)_`.

All of it is read anonymously, from GitLab, Red Hat's Jira and the CVE
sources, so the request holds only what is public. It is filed without
labels.

#### A merge request the SIG has already

The tool searches for the merge request's URL in the issues of the
SIG's repository for the package, when it has one, and in the tracker.
An issue whose `MR` line names it ends the run with that issue's URL,
and nothing is filed. An open issue comes before a closed one, and the
SIG's tracking issue before a request. An issue that mentions the merge
request anywhere else is not for it.

#### Filing

The request is shown exactly as it would be filed, with the project it
goes to, and filing is confirmed, with Enter answering no. `--yes` files
without asking, except for the checkout's merge request when it is at
another commit than the checkout: that one takes its URL, or the answer
at a terminal. Without a terminal, or with `--json`, nothing is filed
without `--yes`.
`--dry-run` shows the request and stops.

`--yes` does not file a request that may be incomplete, because Red
Hat's Jira or the CVE sources could not be read: it shows the request,
and the error lists what was not read. At a terminal the list comes
before the question.

Filing needs the GitLab token: `GITLAB_TOKEN`, else the one
`centos-contribute config` keeps. A run that would file looks for it,
and checks it with GitLab, before it reads or asks anything, and stops
without one that GitLab takes. A dry run needs none.

When the filing fails, the error says what became of the request:

- not filed, when GitLab refused it or was not reached: the error names
  the page to file it by hand, or how to replace a token GitLab does not
  let file;
- maybe filed, after a timeout or a server error, or filed with an
  answer that could not be read: the error names the tracker to look in
  first. Running the command again looks too, and files nothing when
  the request is there.

`--verbose` names each request on stderr.

#### Examples

```sh
# Show the request for a merge request, filing nothing
centos-contribute propose-update --dry-run \
    https://gitlab.com/redhat/centos-stream/rpms/zlib/-/merge_requests/3

# In the package's checkout, on the branch the merge request is from
centos-contribute propose-update --note "Our fleet crashes daily."

# From a script
centos-contribute propose-update --yes --json \
    https://gitlab.com/redhat/centos-stream/rpms/zlib/-/merge_requests/3
```

#### JSON

`--json` prints one object: `merge_request` (its URL), `package`,
`release`, `issues` (the RHEL issues), `cves`, `notes`, `project`
(where the request goes), `title` and `body` (the request as filed, or
as it would be), `existing` (the issue the SIG has for the merge
request already) and `filed` (the request's URL).

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
