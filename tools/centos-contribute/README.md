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

A report of a security issue that is not public is encrypted with `gpg`
(`sudo dnf install gnupg2`) when it is installed, and opened in a mail
client with `xdg-email` (`sudo dnf install xdg-utils`) when there is a
desktop session; without them the report is printed to send by hand.

## Usage

```
centos-contribute config [--all] [--token <host>]
centos-contribute contribute [--package <package>] [--type <type>]
    [--branch <branch>] [--cve <id>]... [--summary <text>]
    [--description <text>] [--description-file <path>]
    [--priority <level>] [--upstream <url>]... [--issue <key>]... [--file]
    [--fork | --no-fork] [--yes] [--dry-run] [--explain] [--json]
    [--verbose]
centos-contribute contribute --embargoed [--package <package>]
    [--branch <branch>] [--description-file <path>]
    [--affected-version <text>] [--environment <text>]
    [--reproducer <text>] [--exploit <text>] [--disclosure <text>]
    [--impact <text>] [--encrypt | --no-encrypt] [--dry-run] [--json]
```

Each part of a contribution is a subcommand. A flag set for every run
goes in the config file's `[defaults.<subcommand>]` table, such as
`branch = "c10s"` under `[defaults.contribute]`.

## Subcommands

### `config`

Asks for your Atlassian account's email and an API token, checks them
with Red Hat's Jira, and keeps the email where the sandogasa tools share
it and the token in the desktop keyring (in
`~/.config/centos-contribute/config.toml` when there is no keyring).
Where `cpu-sig-tracker` has a login, it offers its email and takes its
token from the keyring. `--all` asks for both again, and
`--token <host>` for the token alone.

`JIRA_EMAIL` and `JIRA_TOKEN` override both; a token is used only with
its account's email, and `JIRA_TOKEN` alone is left unused with a
warning.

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

A Provide several packages share (`webserver`) is asked about the same
way. A `--branch` that disagrees with a build's release is confirmed at
a terminal, with the build's release as the default; under `--yes` or
without a terminal the flag is kept and the disagreement reported. A
branch whose release is not out yet cannot be looked in: with
`--branch c11s` the name is taken as the source package's.

The header of an RPM file, of a build typed exactly when it is
installed, and of the installed package that owns a file is read with
`rpm`. It names the source package without a lookup, and its Vendor
says whose build it is. An installed package counts only when it was
built for an EL release, so a Fedora system's own `/usr/bin/python3` is
looked up like any path. A bare name is never looked for on the local
system.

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
name is reported as one CentOS Stream does not have.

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
them, and at a terminal offers the report by mail instead.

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
of them can be taken instead of filing.

An issue in Red Hat's Jira cannot be edited once it is filed, only
commented on. The draft is shown exactly as it would be filed, field by
field, with what Jira's own metadata says it lacks, and:

- at a terminal, filing is confirmed, and Enter answers no;
- in a script, `--file --yes` files; `--yes` alone does not;
- `--dry-run` files nothing.

A draft that is not filed comes with the link that files it by hand and
the command to come back with, `--issue RHEL-<number>`, which skips the
search and the draft. `--issue` is given once for each issue the merge
request names.

Filing needs a login, which `centos-contribute config` sets up.
Without one, at a terminal, the tool offers to set it up and carries
on; otherwise it searches anonymously and shows the draft.

#### The fork and checkout

Once there is an issue (filed, found, or given with `--issue`) the tool
offers to prepare the work, and Enter answers yes. `--fork` does it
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
into the branch.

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
on disk; `--cve`, `--file`, `--issue` and `--fork` are refused. A CVE
id the issue has goes in the description.

The package goes into the report as it was given: neither `fedrq` nor
`rpm` is asked what a file or a build belongs to. A build whose release
says a CentOS SIG made it still ends the run, with where that SIG is
documented, since its issues are not Red Hat Product Security's.

It asks for a description and, each optional, the affected version, the
environment, the steps to reproduce, how the issue is exploited, whether
a disclosure is public or planned, and the impact. The subject line
says nothing about the issue.

With `gpg` installed the report is encrypted to Red Hat Product
Security's OpenPGP key, fingerprint
`77E7 9ABE 9367 3533 ED09 EBE2 DCE3 8235 97F5 EAC4`. The key is
downloaded from Red Hat and used only when `gpg` shows it to be exactly
that key, unexpired and able to encrypt; no keyring is changed.
`--encrypt` sends nothing when encryption fails; `--no-encrypt` skips
it. When encryption fails without `--encrypt`, a terminal is asked
whether to go unencrypted, and Enter answers no.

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

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
