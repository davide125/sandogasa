<!-- SPDX-License-Identifier: Apache-2.0 OR MIT -->

# dbranch

Update, check, rebuild and upload Debian packages kept in git, on the
Debian branch and on the branches for Ubuntu PPAs, Debian stable
proposed-updates and Debian backports.

A common Debian/Ubuntu packaging layout (managed with
[git-buildpackage](https://honk.sigxcpu.org/piki/projects/git-buildpackage/))
keeps the Debian packaging on one branch (e.g. `master` or
`debian/unstable`) and further branches per downstream target. `dbranch`
automates the routine work on them. Two commands do most of it:

- **`rebuild`** — bring an **Ubuntu PPA** branch (`noble`, `oracular`,
  `ubuntu/questing`, …) up to date with the Debian branch: merge it, fix
  the (always identically-shaped) `debian/changelog` merge conflict, add
  a `~<codename>+<N>` rebuild entry, and scratch-build. The same command
  also handles a **Debian stable proposed-update** when the target is a
  `debian/<codename>` branch (e.g. `debian/trixie`) — a
  `~deb<N>u<M>` entry via `gbp dch --stable` — and a **Debian
  backport** when it is `debian/<codename>-backports` — a `~bpo<N>+<M>`
  entry via `gbp dch --bpo`; both built on a Debian host.
- **`update`** — update the Debian branch itself to a **new upstream**
  release (`gbp import-orig --uscan`), then
  source/build/lint/push/upload/tag.

The others help around them:

- **`autopkgtest`** — write an autopkgtest that runs what the package
  installs.
- **`check`** — check for packaging files that have gone stale, such as
  a changelog that names an old version or a patch upstream has already
  applied.
- **`clone`** — clone upstream's git to package it straight from its
  tags.
- **`debusine-repo`** — create a Debusine personal repository.
- **`dep3-template`** — write the DEP-3 commit template for a patch.
- **`find-nmu`** — list release-critical bugs that may suit an NMU.
- **`fixup`** — repair a branch's `gbp.conf` and Salsa CI setup, and an
  incomplete upstream import.
- **`watch-ci`** — watch a branch's GitLab CI pipeline.

It is also a **learning tool**: `--explain` runs the workflow while
narrating each step and the exact command it uses, so you can follow
along or learn to do it by hand.

`debusine-repo --owner NAME --project PROJECT` creates a Debusine
personal repository when it does not exist: the workspace
`r-<owner>-<project>` through the `create-repository` workflow, then
the suite `<suite>-<project>`, which is also what creates the
`publish-to-<suite>-<project>` template an upload needs. `rebuild` and
`update` do this themselves before uploading; this is the same recipe
for an upload they are not driving — a package built from a debcargo
tree, say, which has no packaging repository for them to work in.
`--suite` picks the base release (default `sid`), `-y` creates without
asking.

## Installation

```
cargo install dbranch
```

Or from the prebuilt binaries attached to each release, which install
without a compile, using
[cargo-binstall](https://github.com/cargo-bins/cargo-binstall):

```
cargo binstall dbranch
```

That still needs cargo, since `binstall` is a cargo subcommand. With no
Rust installed at all, download the archive for your architecture from
the [releases page](https://github.com/michel-slm/sandogasa/releases) and
put `dbranch` on your `PATH`.

The binaries are statically linked against musl, for x86_64 and
aarch64 Linux, so they run on any distribution.

### From Debusine, as a Debian package

`dbranch` is not in Debian yet. Builds of it are published to a
personal [Debusine](https://debusine.debian.net/) workspace, which is
how it gets tested against *Debian's* dependency versions rather than
the ones cargo resolves — the one thing neither our own CI nor
Fedora's `%check` can do. They are unofficial: nobody has reviewed or
sponsored them, and the suite exists so the packaging can be exercised
before it is offered to the archive.

The `debusine-add-repo` script in this repository's `contrib/` sets
the repository up as an apt source, with a pin that keeps the suite
from replacing the archive's packages, and needs only Python 3:

```sh
curl -fsSLO https://raw.githubusercontent.com/michel-slm/sandogasa/main/contrib/debusine-add-repo/debusine_add_repo.py
python3 debusine_add_repo.py r-michelin-dbranch \
    --fingerprint F1AFC67A186B22C317920C6C2967DDAFD33F1FF3
sudo apt install dbranch
```

`--fingerprint` is the archive's signing key, given below as well: the
script refuses any other key. It prints each command before running
it; `--dry-run` shows them without running anything. See its
[README](../../contrib/debusine-add-repo/README.md).

To do it by hand instead, write this to
`/etc/apt/sources.list.d/dbranch.sources`. The archive's signing key is
carried inline, so there is no keyring file to place and no key to
fetch separately:

```
Types: deb
URIs: https://deb.debusine.debian.net/debian/r-michelin-dbranch
Suites: sid-dbranch
Components: main
Signed-By:
 -----BEGIN PGP PUBLIC KEY BLOCK-----
 .
 mDMEas+YhRYJKwYBBAHaRw8BAQdAQSCSaU0AJknKKxOXFHhmFNyXuwIdimz3YFjB
 V52su2G0MUFyY2hpdmUgc2lnbmluZyBrZXkgZm9yIGRlYmlhbi9yLW1pY2hlbGlu
 LWRicmFuY2iIkAQTFgoAOBYhBPGvxnoYayLDF5IMbCln3a/TPx/zBQJqz5iFAhsD
 BQsJCAcCBhUKCQgLAgQWAgMBAh4BAheAAAoJECln3a/TPx/z9MQA/jHzy7EC4krs
 +HFyPYTrVLI3tGPX+q5dhnJVUtIL3FtnAQCkL8QheeRB/S/Hykizau9/mrzM39Tt
 ROzjKe2/LIr9AQ==
 =ZUUl
 -----END PGP PUBLIC KEY BLOCK-----
```

Then:

```sh
sudo apt update && sudo apt install dbranch
```

That key is `F1AFC67A186B22C317920C6C2967DDAFD33F1FF3`, "Archive
signing key for debian/r-michelin-dbranch".

A key copied out of a README is only as trustworthy as the README, and
you do not have to take it from here. The workspace page publishes
that same stanza, key and all, and needs no account to read:

<https://debusine.debian.net/debian/r-michelin-dbranch/>

That is the source to copy from, and where to pick the key up again
if it is ever rotated. If you have the `debusine` client — a Debusine
developer tool, so most people installing `dbranch` will not — it can
fetch the key into a keyring file instead, with `Signed-By` pointing
at the file rather than inlining it:

```sh
sudo mkdir -p /etc/apt/keyrings
debusine asset list --workspace r-michelin-dbranch |
  python3 -c 'import base64, re, sys
m = re.search(r"public_key:\s*(\S+)", sys.stdin.read())
sys.stdout.write(base64.b64decode(m.group(1)).decode())' |
  sudo tee /etc/apt/keyrings/debusine-r-michelin-dbranch.asc >/dev/null
```

Then replace the inline block above with:

```
Signed-By: /etc/apt/keyrings/debusine-r-michelin-dbranch.asc
```

The suite is built for `amd64` and `arm64` against sid, and carries
`dbranch` itself, `dbranch-dbgsym`, and the `librust-sandogasa-*-dev`
crates it is built from.

Being sid packages, they expect a sid or sid-tracking system. On a
stable release the dependencies will not resolve and `cargo install`
above is the better route.

`dbranch` shells out to the standard Debian tooling; install what the
stages you run need:

- `git` — always
- `gbp` (`git-buildpackage`) — `merge` stage
- `debuild` (`devscripts`) — `source` stage
- `pbuilder-dist` (`ubuntu-dev-tools`) — `build` stage
- `lintian` (`lintian`) — `lint` stage
- `glab` (the [GitLab CLI](https://gitlab.com/gitlab-org/cli)) —
  `push` stage CI watch and `watch-ci` (skip with `--nowait`).
  Authenticate to the instance the repo lives on first:
  `glab auth login --hostname salsa.debian.org` (glab keeps a separate
  token per host, so a gitlab.com login alone won't do)
- `curl` and `debian-distro-info` (`distro-info`) — `find-nmu`; for a
  bug's details also `bts` and `rmadison` (`devscripts`) and
  `reverse-depends` (`ubuntu-dev-tools`)
- `dput-ng` and `debusine-client` — only for `--debusine` uploads. Of
  the two `dput` packages, only `dput-ng` can name the workspace
  (`-O`), and it replaces `dput`; `debusine-client` provides the
  `debusine.debian.net` dput profile and the `debusine setup`
  authentication

## Usage

```
dbranch autopkgtest [-C <dir>] --deb <file>... [--dry-run] [--explain]
dbranch check [-C <dir>] [--archive] [--deb <file>...] [--json]
    [--orig] [--dry-run] [--explain]
dbranch clone <url> [<dir>] [--upstream-version <v>]
    [--debian-branch <branch>] [--upstream-remote <name>]
    [--from-upstream-packaging | --fresh]
    [--salsa <namespace>] [--mr] [--mrconfig <path>]
    [--dry-run] [--explain] [--quiet]
dbranch find-nmu [--ftbfs] [--installed] [--include <kind>,...]
    [--details] [--json] [--dry-run] [--explain]
dbranch find-nmu <bug>... [--json] [--dry-run] [--explain]
dbranch fixup [<branch>...] [-C <dir>] [--remote <name>]
    [--dry-run] [--explain] [--quiet]
dbranch rebuild [<branch>...] [--stage <list>] [-C <dir>]
    [--source <branch>] [--remote <name>] [--nowait]
    [--refresh-chroot | --no-refresh-chroot] [--urgency <level>]
    [--ppa <name> | --upload-target <host> | --debusine <name>]
    [--debusine-project <project>] [--with-binaries]
    [--skip-new-check] [--yes] [--include-eol]
    [--dry-run] [--explain] [--quiet]
dbranch update [<branch>] [--stage <list>] [-C <dir>]
    [--build-suite <suite>] [--remote <name>] [--upstream-remote <name>]
    [--upstream-version <v>] [--nowait] [--yes]
    [--upload-target <host> | --debusine <name>]
    [--debusine-project <project>] [--delayed <days>|none]
    [--with-binaries] [--skip-new-check] [--sponsor | --no-sponsor]
    [--refresh-chroot | --no-refresh-chroot] [--urgency <level>]
    [--dry-run] [--explain] [--quiet]
dbranch watch-ci [<branch>] [-C <dir>] [--dry-run] [--explain] [--yes]
```

`rebuild` is the main command (below).

`autopkgtest` writes a test that runs the programs a package
installs. A package can build, lint clean, and install a program that
does not start, because nothing in a build runs it — so the cheapest
guard is a test that invokes what you shipped, even if it only asks
for the help text.

The verb is probed, not guessed. There is no single way to ask a
program to describe itself: `--help` is the common answer, `help` the
subcommand style, `-h` the terse one. A generated test that guesses
wrong fails for a reason that has nothing to do with the package, so
each program is run until one works and that is what gets written. A
program that answers to none of them is written into the script as a
comment rather than a line that would pass without testing anything.
debcargo's own generated stanzas are kept, with the smoke test above
them, so a crate's cargo tests keep running too — they run the crate's
cargo tests rather than the installed program, so a package carrying
only those still has the gap.

If `debian/tests/control` already declares a test, nothing is written
and it says so. A `Tests:` stanza means someone wrote a script and
named it, and that is almost always more specific than anything
probing can produce; remove the stanza yourself if you want a new one.
There is no `--force`, because a flag that overwrites a hand-written
test is one that gets used by accident.

`check` reads packaging files instead of trusting them. `debian/` is
often adopted rather than written — from upstream, from an older
release, from a generator's overlay — and goes stale quietly: a
changelog naming a version that is no longer the one being packaged, a
patch upstream has since applied, a file that is in the source and
reaches no package. None of that stops a build, so a build is not what
finds it.

By default it reads the source tree alone, which needs no build: it
compares the changelog's version against the version the source states
for itself, refuses a `gbp` snapshot version being released to a real
suite, looks for the branches `debian/gbp.conf` names, tries the
patches in the order `series` lists them (in a temporary copy of the
files they change) and refuses one that needs fuzz, as `dpkg-source`
does, flags one that was copied off the patch-queue branch rather
than exported, notes whether anything runs the installed programs, and
reports comments left behind by an older release. A `Testsuite:` field does not settle that last one: the
generated suites exercise a package's library and never `/usr/bin`,
so the finding names the suite rather than claiming there is no
autopkgtest. `--deb <file>` adds the two checks that need a built
package — whether everything the source ships reaches a package, and
whether the programs it installs actually run. That last one is the
check a build can never do, because a build does not run the program:
it extracts each package and invokes every `/usr/bin` entry with
`--help`, which is how a missing support file turns into a visible
failure rather than a user's first impression. The programs run as you,
with a temporary directory as their home. One that fails while a package
it depends on is missing here, or older than it asks for, gets a note
rather than a blocker, as does one that gives no answer in 10 seconds.

Some packages keep their changes to upstream's files directly in git and
have `dpkg-source` record them all in one generated patch,
`debian/patches/debian-changes` (`single-debian-patch` in
`debian/source/options` or `local-options`). For these, `check` doesn't
ask for a changed file to become a patch, or for `unapply-patches`,
which would take the changes out of the work tree after a build: it warns
when that is set. Such a build also takes along what isn't committed, so
`check` lists the changed and untracked files outside `debian/`. It
warns when a build has left the generated patch in the tree and it isn't
committed, and tells how to remove it. For an NMU, a note says to change
the file directly, one commit per fix. In a source package from the
archive, which has the generated patch but may lack the option, the note
names `dpkg-source --commit` instead.

For any package that isn't native, `check` lists the commits that
changed files outside `debian/` since the last version tagged in the
branch's history, to read before an NMU or a sponsored upload. Each line
has the author, the size of the change, and how many commits the author
has up to that tag, by name or address. Upstream's commits are left out
by the upstream tag of the current version; when a new upstream
version's tag isn't in the branch's history, `check` says so instead of
listing them. A merge is listed only for what it changed beyond merging,
and one of more than two branches always, as git can't show that for it.
Without a tag of an earlier version, nothing is listed.

It also checks `debian/copyright` with the tools the `copyright` stage
of `update` uses, but only reports: it doesn't edit the file or offer
to. Each tool runs if it is installed, and a note names the ones that
aren't:

- `cme` (with `libconfig-model-dpkg-perl`) validates its format;
- `lrc` (`licenserecon`) lists the files whose license, as
  `licensecheck` reads it, isn't the one `debian/copyright` gives;
- `dfsg-author-check` lists the copyright holders in the source that
  `debian/copyright` doesn't name.

The first two need the machine-readable format, which Policy leaves
optional. Placeholders such as `TODO` are reported too. The source is
read without `debian/patches` applied, which a note says when there are
any; the `copyright` stage applies them.

`--archive` compares the packaging remote, the one the current branch
tracks, with the version in unstable, over the network: whether someone
else's clone, or [debaudit](https://debaudit.debian.net/), can tell what
was uploaded and recreate its orig tarball. It looks for that version's
Debian tag and upstream tag on the remote and, when `debian/gbp.conf`
turns `pristine-tar` on, for an entry for each orig tarball in the
archive's `.dsc`. It recreates each in a temporary repository that gets
the branch and the upstream release from the remote, and compares the
checksum. It also reports a `compression` set for gbp that isn't the
archive's, and what debaudit found for that version, whose results can
be older than the last push. A finding has the command that fixes it
where there is one, such as `git push origin tag debian/0.4.0-1`.
Nothing is changed, here or on the remote. It needs `rmadison`
(devscripts), `curl` and, for the tarballs, `pristine-tar`. When a
look-up fails, the findings so far are printed and the exit status is
non-zero.

`--orig` compares the files of the orig tarball next to the repository
with upstream's git, at the tag of the same release, before an upload or
when sponsoring one. It lists each file that differs, then what only the
tarball has: files a build runs or compiles, such as `configure`, an
`.m4` or a `.c` file, by name, and the others by directory. Files in a directory that is a
submodule in git are counted, not compared. What only git has comes last.
Many release tarballs differ from git, so the finding is a note, without
a verdict. Upstream's repository is the remote `upstream` or, without
one, the `Repository` in `debian/upstream/metadata`. The tag is the one
that reads as the packaged version, such as `v1.0` or `foo-1.0`; if
several do, set gbp's `upstream-vcs-tag`. A tag gbp made on import, such
as `upstream/1.0`, doesn't count. Only the main tarball is
compared. When the tarball, the repository or the tag can't be found, the
exit status is non-zero. It needs `bsdtar` (`libarchive-tools`) and the
network, and runs nothing from either side.

When `Standards-Version` is older than Debian Policy, `check` lists what
changed since, which Policy asks to be reviewed before the field is
updated: each change's version, section and text from Policy's upgrading
checklist, with a link to the section. Two are checked for you: a
`Priority` field in the source stanza that repeats the default and, with
`--deb`, files installed under `/bin`, `/lib*` or `/sbin`. For a
`Standards-Version` from before the current major version, only the
changes since that version's `.0.0` are listed. `dbranch` never updates
the field. The checklist is read from the installed `debian-policy`
package, whose HTML the links open; without it, a note says so.
`--policy-checklist <file>` reads another copy, such as
`policy/upgrading-checklist.rst` in a clone of Policy. To always use it,
set it in the `[defaults]` table (see "System-wide configuration").

Every finding carries a command that shows the same thing, so a report
can be checked rather than believed, and a `see:` line naming where its
rule comes from: a Debian Policy or Developer's Reference section, a
DEP, a man page or a manual, with a link. A check that no document
backs says so, as `dbranch`'s own practice, with the reason. Nothing is
written. The exit
status is non-zero when a finding would block a sponsor — a program
that does not start, packaging describing a different source, a patch
that no longer applies — and `--json` prints the findings as a
document for another tool to read, each with its `sources`.

`clone <url> [<dir>]` starts a
package from upstream's git rather than from tarballs (gbp's "upstream
uses git" flow): it clones with upstream as remote `upstream`, starts
the Debian branch (`debian/latest`; `--debian-branch` to change) at the
newest release tag (`--upstream-version` to pick another), and commits a
`debian/gbp.conf` naming the tag style — `upstream-tag = v%(version)s`
or `%(version)s`, detected from the tags — with pristine-tar and
`pristine-tar-commit` on. When upstream itself carries a `debian/*`
branch, `clone` says who wrote it and which version its changelog is
at, and offers to start from it instead (default yes;
`--from-upstream-packaging` says yes unasked, `--fresh` ignores it, a
non-interactive run starts fresh with a warning; the offer also names
whichever of `debian/control`, `debian/rules` and `debian/changelog`
that packaging has not got, so an incomplete one can be turned down): the branch begins at
upstream's packaging branch without tracking it, the release tag is
merged in, and their gbp.conf is completed — `debian-branch` set to
yours, `upstream-tag` and the pristine-tar keys added when absent.
Their packaging commits stay in the history, so diverging from them is
ordinary commits and their later changes can still be merged.

Adopted packaging is then pointed at whoever is packaging it now:
`debian/control`'s `Maintainer` is set from `DEBFULLNAME`/`DEBEMAIL`,
the names `dch` already uses, and `Vcs-Git`/`Vcs-Browser` to the
packaging remote — converted to https, since `Vcs-Git` is the URL a
stranger clones from rather than the one you push to. Upstream wrote
that packaging but is not the one uploading it, and a `Vcs-*` naming
their repository sends `debcheckout` somewhere the packaging is not.
Each field is skipped with a note when its source is missing — unset
`DEBEMAIL`, or no remote yet — rather than guessed at, and nothing
else in `debian/` is touched.

`--wrap-and-sort` additionally normalizes the adopted `debian/` with
`wrap-and-sort --short-indent --wrap-always --sort-binary-packages
--trailing-comma` (from devscripts), in a commit of its own. It is
opt-in, and separate from the commit above, because formatting is what
collides with upstream's own later edits: a formatting-only commit
conflicts as a block and is resolved by re-running the tool, where the
same lines folded into a content commit have to be picked apart by
hand. An upstream still maintaining their `debian/` is one whose delta
is worth leaving alone — which only the packager knows. A `debian/`
already in that layout is left alone with a note. A tag
whose tree carries a `debian/` directory gets a warning — here and at
every `update`, since upstream can start shipping one at any release.
dpkg-source drops the orig's copy so the two disagree, and merging
such a tag also brings upstream's packaging onto the branch, where it
meets yours. Writing the rest of
`debian/` is up to you; with no packaging anywhere the next-step
message prints a `dh_make` line to run. It moves `gbp.conf` aside and
removes `debian/` first, because `dh_make` refuses to run at all when
that directory exists — which is also why adopted packaging missing
one of those three files cannot be completed with `dh_make`, and the
next-step message says so, naming the files and offering `--fresh` as
the way to get its skeleton instead.
Two optional steps finish the setup: `--salsa <namespace>` creates the
packaging project `<namespace>/<name>` on salsa.debian.org (public, CI
config path preset to `debian/salsa-ci.yml`) and adds it as `origin` —
nothing is pushed yet: a fresh branch holds only a gbp.conf and an
adopted upstream packaging wants a look first, so the first push is
`dbranch update --stage push` (below), which also adds the CI file;
`--mr` registers the clone with myrepos
(`mr -c ~/.mrconfig config <dir> checkout=… update=…`; `--mrconfig` for
another file) — with a salsa project as `gbp clone --all <url> && …
git remote add upstream … && git fetch --tags upstream` updated by
`gbp pull && git fetch --tags upstream`, without one as the `dbranch
clone` invocation that reproduces the setup, updated by the tag fetch.
From then on `update` merges new releases in (below). `fixup [<branch>...]` applies
the PPA-branch packaging adjustments — gbp.conf's `debian-branch` /
`debian-tag` and the salsa-ci.yml preset, the same ones the `merge`
stage makes for a new branch — to **existing** branches, to repair
ones set up before (or outside) `dbranch`. On the Debian packaging
branch it writes `debian/salsa-ci.yml` and, for a repository packaged
from upstream's git, gbp.conf's `upstream-branch` — the name of
upstream's own mainline, which gbp otherwise looks for under the
branch name `upstream`. It checks each branch out, adjusts, and
commits what changed (idempotent; defaults to the current branch).

On the Debian packaging branch, `fixup` first runs
`git fetch --tags <remote>`. If the remote's branch has commits the
local one lacks, it says how many and offers to fast-forward to them
(default yes) before changing anything. Declined, or without a terminal,
it stops and prints the command. If the two have diverged, it stops:
merge or rebase first. A remote that can't be fetched is a warning, and
the last fetch is used. The remote is the one the branch tracks, or
`--remote`.

On that branch, `fixup` also restores what the import of the top
changelog version's upstream left out, when a maintainer never pushed
it: the upstream tag, the upstream branch at that tag, and the
`pristine-tar` entry for the orig tarball. The Debian branch is left
alone. When something is missing here, it first tracks or
fast-forwards the upstream and `pristine-tar` branches the remote has,
so only what exists nowhere is made, and recreates that as
`gbp import-orig` made it. That remote is the one the branch tracks, not
a fork it is pushed to (`branch.<name>.pushRemote`). With several remotes
and none it can pick, it stops before making anything and asks for
`--remote`; with no remote at all, it restores from what is here.

- the upstream commit is the one the Debian branch merged, found by
  gbp's merge message (`Update upstream source from tag '<tag>'`, or
  git's `Merge tag '<tag>'`, with or without ` into <branch>`), and
  checked against the archive's orig
  tarball, unpacked and added to a scratch index as gbp adds it
  (`tar -xf`, `git add -A -f .`, `git write-tree`); a commit that
  differs is not tagged;
- the tag is `git tag -a` (`-s` with gbp's `sign-tags`) with gbp's
  message, `Upstream version <version>`, dated as the upstream commit
  (`GIT_COMMITTER_DATE`);
- the upstream branch is created at the tag, or fast-forwarded to it;
  one that has diverged is left as it is, with a warning;
- the `pristine-tar` entry is `pristine-tar commit` of the archive's
  own tarball, downloaded and checked as the source stage does (it
  asks first), dated the same, so it regenerates the pool's bytes. An
  entry counts only when it is for the file the archive's `.dsc` names
  (`rmadison -a source`, then the `.dsc` from the pool): with one for
  `.orig.tar.gz` where the archive has `.orig.tar.xz`, the archive's is
  added beside it. When the archive doesn't have that upstream version,
  or can't be read, any compression counts.

When no merge names the tag, the tarball is imported afresh with
`gbp import-orig --no-merge`, onto the upstream branch; without one,
`fixup` stops and asks for it to be created. Component tarballs
(`<package>_<version>.orig-<component>.tar.*`) are not restored: with
one present, `fixup` stops before making anything. Neither is a
gbp.conf `filter` applied, so a commit imported with one does not match
the tarball and is not tagged. A repository packaged from upstream's
git is left alone. Publish the result, with the Debian tag if that is
missing too, with `dbranch update --stage tag`.

`update [<branch>]` updates the **Debian** branch (`master`/`main`/
`debian/unstable`, default the current branch) to a new upstream:
`gbp import-orig --uscan --pristine-tar` then `gbp dch -c -R -D
unstable`, then the same `source → build → lint → push → upload → tag`
tail as `rebuild`. In a repository packaged from upstream's git (an
`upstream` remote — `--upstream-remote` to name another — plus
`upstream-tag` in gbp.conf, the layout `clone` leaves) there is no
tarball to import: the import stage runs `git fetch --tags upstream`,
merges the newest release tag (`--upstream-version` for another) into
the Debian branch and writes the entry with `gbp dch -N <version>-1
debian/`, and the source stage first runs `gbp export-orig --pristine-tar
--pristine-tar-commit` to generate the orig tarball from that tag, so
the tarball is reproducible from git and never downloaded (an orig for
that upstream version already next to the repo — a `-2` — is noted and
the step skipped, with no command). The
upstream remote is never a push candidate.

A run that imports, or that builds the source package and tags it, first
fetches the packaging remote and offers to fast-forward a branch that is
behind it, as `fixup` does; `--yes` does it without asking. When the run
tags, a remote that can't be fetched stops it. A run that uploads a
source package built earlier and tags it stops when the branch is
behind, since the tag belongs on the commit it was built from.

Before importing a tarball, the import stage checks that the last
import, of the top changelog version's upstream, is complete: what
`fixup` restores (its upstream tag, the upstream branch at it, the
`pristine-tar` entry). The new upstream is imported on top of it, so
when something is missing here and on the remote, the stage lists it
and offers to restore it first, as `fixup` does; it asks at a terminal
(default yes) and restores under `--yes`. Without a terminal it stops,
naming `dbranch fixup`; declined, the import goes on with a warning.
At the end of the run, or when a stage stops it, `update` asks the
packaging remote what it still lacks of the restored import, and prints
the `git push` that publishes just that, without the new release.

When uscan finds nothing newer than the top changelog version (`gbp
import-orig` exits with status 4), the import stage checks the tags.
If that version's upstream tag exists and its Debian tag doesn't, an
earlier run (`--stage import`, say) already imported it and wrote its
changelog entry, so the stage says so and the run goes on to the next
stage without another entry. If that entry is still `UNRELEASED`, a run
that uploads or tags stops there, before building anything: release it
with `dch -r ''` and commit first. If the Debian tag exists too, that
version is released and there is nothing to update, so the run stops
and says so.

When gbp.conf links each import to upstream's git tag
(`upstream-vcs-tag`, in `[import-orig]` or `[DEFAULT]`), the import
stage first fetches the tags of every remote but the packaging one
(`git fetch --tags <remote>`), since `gbp import-orig` looks for the
new version's tag locally. With no such remote it fetches the
packaging remote's tags, which may carry upstream's, and notes the
`git remote add` to run if the import still can't find the tag. That
remote is `upstream-git` there, as `upstream` stands for a package built
from upstream's git, as above. `dbranch` pushes packaging to neither.

That changelog entry is generated *from* the commits since the last
one, which puts its place in a session at the end rather than the
beginning: adopt the packaging, fix it up — maintainer,
`wrap-and-sort`, copyright, `debian/patches` — and run the import
stage last, when those commits exist for it to describe. The `debian/`
path argument keeps upstream's own commits out of it, which a
release-tag merge would otherwise pour in (on fnlfmt 0.4.0, twenty-odd
lines of upstream development grouped by author), and `* New upstream
release.` is prepended because no commit says that, folded into the
commit `gbp dch -c` just made so the tree is left clean.

Unlike a rebuild the changelog is otherwise left as gbp writes it (a
real new-upstream entry — your other commits since the last release
show up as bullets, nothing is normalized away); the distribution is
pinned to `unstable` so dch's release heuristic can't substitute the
host's own (e.g. an Ubuntu devel codename). A run with the `upload`
stage builds against **unstable**, where the upload goes; any other
builds against **testing**, which changes less from day to day, and
where a build fails when a dependency is blocked from migrating.
`--build-suite <suite>` overrides either (`--build-suite unstable` when
a dependency was removed from testing). `sid` is accepted as another
name for `unstable`: both use the `unstable` chroot, or the `sid` one
when only that exists, and `dbranch` says so when it isn't the one
named. An experimental upload is built against unstable, as
`pbuilder-dist` can't create an experimental chroot. Upload goes to
dput's default target (the Debian archive) with no flag,
`--upload-target mentors` for a vetted upload, or `--debusine <name>`
for a Debusine personal repository (the suite is `sid` — the Debian
branch targets unstable). `watch-ci` is described under the `push`
stage.

Both `rebuild` and `update` write the changelog entry at `medium`
urgency; pass `--urgency <level>` (e.g. `--urgency high`) to override —
useful for a security upload.

`find-nmu` lists open release-critical bugs, to choose one to fix with
a non-maintainer upload (NMU). It covers the bugs that affect both
testing and unstable, from the
[Ultimate Debian Database](https://udd.debian.org/bugs/) (UDD), and
needs no packaging repository:

```
$ dbranch find-nmu --ftbfs
...
#1157958 rrdtool: FTBFS 1.9.0-2.1 on non-32bit arch (e.g. amd64)
    serious, last activity 7 days ago, last upload 2026-03-08, popcon 8882
    leaves testing on 2027-01-30; tags: ftbfs
```

The bug longest without activity comes first. A key package is marked
as one, with what makes it so; testing's automatic removals skip those.
The order is no recommendation: whether an NMU is welcome is in the
bug's log. The Developer's Reference has the rules, in
[When and how to do an NMU](https://www.debian.org/doc/manuals/developers-reference/pkgs.html#nmu-guidelines),
which the output links to as well.

These bugs are left out, with a count at the end, unless `--include`
names their kind:

- `deferred`: an upload waits in DELAYED
- `moreinfo`: tagged `moreinfo`
- `patch`: tagged `patch`
- `pending`: tagged `pending`
- `security`: tagged `security`
- `wontfix`: tagged `wontfix`

So are two more, without a count: `new`, bugs reported in the last 7
days, and `non-main`, packages outside main. `--ftbfs` keeps only bugs
tagged `ftbfs` (the package fails to build), `--installed` only those in
packages installed on this machine, and `--json` prints the list as
JSON.

Name a bug to see what there is to judge it by, whatever its severity:

```
$ dbranch find-nmu 1118477
#1118477 libtool: Needs to change the way it depends on automake
    https://bugs.debian.org/1118477
    serious, reported 429 days ago, last reply less than a day ago from Steven Robbins
    14 replies, 1 from the maintainers (last 94 days ago from Alastair McKinstry)
    marked as affecting 23 other packages
    recommended NMU delay: 2 days, for only release-critical bugs older than 7 days (Steven Robbins wrote to #1118477 less than a day ago)
        check for a fix in progress first: libtool's open merge requests
    source package libtool:
        maintainers: Alastair McKinstry
        versions: 2.6.2-3 in testing, 2.6.2-3 in unstable
        repository: https://salsa.debian.org/debian/libtool.git (debian/latest)
            has 2.6.2-1, behind the archive's 2.6.2-3; 1 open merge request; CI: failed; checked 2026-12-20
        needed by 513 source packages to build, 95 binary packages to run

Before an NMU, read Developer's Reference 5.13.1, When and how to do an NMU (https://www.debian.org/doc/manuals/developers-reference/pkgs.html#nmu-guidelines).
```

It also names an upstream release newer than unstable's and a planned
removal from testing. The delay is the one the Developer's Reference
recommends for an NMU that fixes only this bug, going by its log alone,
so the line below it names what else may hold a fix; `update` recommends one
for the actual upload (see the `upload` stage). What could not be looked
up is listed as `not known`. The repository's state is as of the date
shown, when Debian's `vcswatch` last read it, and `Vcs-Git` can name one
that is no longer used.

`--details` looks up every listed bug this way, when the list has 20
bugs or fewer. With `--json`, the details come beside the list.

Run `rebuild` from the package's git working tree **with the Debian branch
checked out** (e.g. `master` or `debian/unstable`) — that branch is
the merge source. (Use `--source <branch>` to merge from a specific
branch instead, so you needn't check it out first.) Name the PPA
branch(es) to rebuild; a branch that doesn't exist yet is created from
the Debian branch.

With **no branches given** (bulk mode), it rebuilds every local branch
whose codename is a real Ubuntu release — `noble`, `ubuntu/questing`,
etc. (looked up via `ubuntu-distro-info`) — so the Debian branch,
`master`/`main`, Debian suites (`debian/trixie`, `bookworm-backports`),
and gbp plumbing are left out. End-of-life releases are **skipped** by
default (use `--include-eol` to rebuild them locally — it can't be
combined with `upload`, since EOL PPAs reject uploads). Before doing
anything it prints the resolved set and asks for confirmation
(`[Y/n]`); `--yes`/`-y` skips the prompt, and a non-interactive run
without `--yes` is refused rather than run blind. (Bulk mode needs the
`distro-info` package.)

Bulk considers only **local** branches — a local branch is the opt-in.
To include a release in bulk runs, check it out once; to drop it,
delete the local branch (it stays on its remote). Name it explicitly to
rebuild it without checking it out.

**Which remote.** Each target branch is pushed to, and has its CI
configured on, its own remote — not necessarily `origin`, which in a
team project the rebuilder may not control while the rebuild branch
lives on a fork. `dbranch` resolves it per branch: `--remote <name>` if
given; else the remote the branch pushes to or tracks; else the one
remote already holding `<remote>/<branch>`; else the only configured
remote. When several remotes could hold a new branch it asks which (a
non-interactive run errors out and asks for `--remote`; `update` takes
it too, for its `push` and `tag` stages). A branch it
creates records the choice as `branch.<name>.pushRemote`, so later
stages and runs do not ask again. glab is pointed at that remote's
project explicitly, so the CI watch and the CI settings follow the
branch too.

```
$ dbranch rebuild noble ubuntu/questing
$ dbranch rebuild noble,oracular        # repeatable or comma-separated
$ dbranch rebuild                        # all live Ubuntu PPA branches
$ dbranch rebuild --include-eol --stage build  # local rebuild incl. EOL
```

The codename is taken from an existing branch's `debian/gbp.conf`
(`debian-branch` basename), or from the branch name's basename for a
new branch (`ubuntu/<rel>` → `<rel>`).

### Stages

Like `rpmbuild`'s build stages, `--stage` selects what to run
(repeatable or comma-separated; default `merge`):

- **`merge`** — switch to (or create) the target branch, merge the
  Debian branch, resolve the `debian/changelog` conflict
  deterministically (incoming Debian entry above the existing rebuild
  entry — the `dpkg-mergechangelogs` result, committed), then
  `gbp dch --bpo -R -D <codename>` and **normalize** the new stanza to
  `<debver>~<codename>+<N>` / `* Rebuild for <codename>` and commit.
  When the target branch is **brand new**, it is created from the
  Debian branch and two one-time packaging tweaks are committed first:
  `debian/gbp.conf`'s `debian-branch` is pointed at the new branch,
  and `debian/salsa-ci.yml` gets the PPA-rebuild `variables` preset
  (`RELEASE: "unstable"` plus the backports-style relaxations). Either
  file missing from the source branch is created on the new branch
  instead — gbp.conf with just those keys, salsa-ci.yml from the
  upstream template (an `include:` of `recipes/debian.yml`) plus the
  preset — so the Debian branch stays untouched. A
  branch that already exists locally or only on its remote is checked
  out and merged into instead (no recreation). The packaging tweaks are
  re-checked on **every** merge, not just at creation — they're
  idempotent, so an already-correct branch is left untouched, but an
  unadjusted or externally-created one is self-healed (and the files it
  changed are listed in the entry).

  **Debian proposed-updates:** when the target is a `debian/<codename>`
  branch whose codename is a real Debian release (e.g. `debian/trixie`,
  via `debian-distro-info`), the merge stage instead produces a
  proposed-update: version `<debver>~deb<N>u<M>` (the `~` makes it sort
  *older* than the plain build, so it never shadows testing/unstable),
  the changelog distribution is the codename, and the command run is
  `gbp dch --stable` (still normalized to the `~` form + `* Rebuild for
  <codename>`). The one-time `salsa-ci.yml` tweak sets
  `RELEASE: "<codename>"` with **no** backports relaxations (it's a real
  stable build). This needs `debian-distro-info` (from `distro-info`),
  consulted only for `debian/`-namespaced branches. The `upload` stage
  goes to `dput`'s default target (the Debian archive) — no
  `--ppa`/`--upload-target` needed (only PPA branches require one) —
  or to a Debusine personal repository with `--debusine <name>`. Before
  a Debusine upload `dbranch` checks that the workspace
  `r-<name>-<project>` exists (dput cannot create one) and, if not,
  offers to create it the way the [Debusine
  wiki](https://wiki.debian.org/DebusineDebianNet#Repositories)
  describes: the `create-repository` workflow, then `archive suite
  create` for `<suite>-<project>` with its `publish-to-` workflow;
  `-y`/`--yes` creates it unasked, and a non-interactive run without
  it stops and prints those commands instead. A
  proposed-update must be run on a **Debian host** (`gbp dch --stable`
  needs a newer gbp, and the stable chroot / archive upload are
  Debian-only); `dbranch` hard-fails early otherwise, except under
  `--dry-run`.

  **Debian backports:** when the target is a
  `debian/<codename>-backports` branch (e.g. `debian/trixie-backports`),
  the merge stage produces a backport: version `<debver>~bpo<N>+<M>`
  (the official backports scheme, e.g. `2.3.0-1~bpo13+1` for trixie),
  the changelog distribution is `<codename>-backports`, and the command
  run is `gbp dch --bpo` (normalized afterward, which also drops the
  trailing period gbp puts on its `Rebuild for …` line). `gbp.conf`
  gets **only** `debian-branch` — the branch lives in the `debian/`
  namespace, so gbp's default `debian/%(version)s` tag is already right
  — and any existing settings are preserved. The one-time
  `salsa-ci.yml` tweak sets `RELEASE: "<codename>-backports"` — an
  officially supported salsa-ci release whose image also enables the
  backports apt repo — with **no** relaxations (without the pin
  salsa-ci builds against sid). The `build` stage builds in a
  chroot of the **base release with the backports suite enabled**,
  `env PBUILDFOLDER=~/pbuilder/backports pbuilder-dist trixie <op>
  --backports`, whose base tarball and results are under
  `~/pbuilder/backports/`, apart from the plain release's. Both its
  source and chroot builds pass `-v<version>`, so the `.changes` lists
  every changelog entry since the archive's last version of the package:
  its version in trixie-backports, or else in trixie, from
  `rmadison -u debian -s trixie,trixie-backports -a source <pkg>`. It
  builds without `-v` when the archive has neither. Like a
  proposed-update, it
  uploads to `dput`'s default target — or with `--debusine <name>` to
  a Debusine personal repository, publishing to the **base** release's
  suite (`publish-to-trixie-<srcpkg>`, the official backports pattern) —
  and requires a **Debian host** (`--dry-run` exempt).
- **`source`** — `debuild -S -d` the source package into the parent
  directory: the `.dsc` the `build` stage scratch-builds and the
  `.changes` the `upload` stage dputs. When the work tree holds
  exactly what is committed (nothing modified, untracked or ignored,
  apart from a `debian/files` left by an earlier source build), it adds
  `-nc` to skip `debian/rules clean`. The host then needs none of the
  build-deps, not even a makefile `debian/rules` includes or a
  `dh --with` addon.

  After a successful `push`, packaging that started from upstream's
  own `debian/*` branch says how far it has diverged and names the
  command that shows it — `git log <upstream>/<branch>..<branch> --
  debian`. The path limit is what makes the number mean anything:
  merging a release tag brings all of upstream's code commits into the
  range, so an unlimited count reports their work as your divergence.
  What to send is a judgment — a fix under `debian/patches` belongs
  upstream, recorded in DEP-3's `Forwarded:` (lintian's
  `patch-not-forwarded-upstream` nags about it at lint time), while
  `Maintainer`, `Vcs-*`, the Debian changelog and the CI config are
  what make the packaging yours.

  `update --stage wrap-and-sort` re-runs the normalization `clone
  --wrap-and-sort` does, for packaging that has been edited by hand
  since — `wrap-and-sort` reformats `debian/copyright` as well as
  `control`, so an afternoon of editing often leaves something to
  tidy. It is never part of `all`: reformatting packaging unasked is
  exactly what the `clone` flag is opt-in to avoid. A `debian/`
  already in that layout is left alone with a note rather than an
  empty commit.

  In `update` only, and as its own `copyright` stage so it can be
  re-run while a copyright file is being fixed. `debian/patches` is
  applied first (`dpkg-source --before-build`) and unapplied
  afterwards, so the checks read the source as it ships rather than as
  the packaging repository stores it — a fix already carried
  downstream would otherwise go on being reported as broken until
  upstream released it.

  Four checks, each seeing what the others cannot. `dfsg-author-check`
  lists the copyright holders in the source that `debian/copyright`
  doesn't name, each with the file and line, and notes the ones that
  may be there under another spelling. `dfsg-author-check -dep5` prints
  paragraphs to add for them; check the license in those, which is
  copied from the entry that covers the file now.

  `cme check dpkg-copyright` validates the file against the DEP-5
  model — it exits 0 after a warning, so what it prints is the
  finding, but for its `INFO:` lines, which are about `cme` itself. A
  stanza with two `Copyright:` fields passes every other check here
  and loses a holder to a stricter parser.

  `lrc` (licenserecon) then compares `debian/copyright` to what
  `licensecheck` finds. A new upstream release is what brings new
  files and new copyright holders, and checking before the source
  package is built means a fix does not invalidate it. When they
  disagree, `lrc`'s table is printed and — interactively — you are
  offered `cme update dpkg-copyright`, which reconciles the file that
  is there, or `decopy > debian/copyright`, which regenerates it from
  a scan of the source; either lands in a commit of its own, since
  both rewrite the whole file rather than the disputed field. When
  neither is taken, a note gives the steps for the rarer case where a
  source file's own notice is wrong, which needs a patch. A
  non-interactive run reports and carries on, and a missing `lrc` is a
  note rather than a failure. Placeholders are reported separately
  (`no-info-found` from `cme`, `TODO` from `decopy`): `lrc` passes
  them, because a placeholder is not a license disagreement, but
  neither is it something to upload. `rebuild` does not check — it
  builds the same source for another suite, and an edit on a PPA or
  backport branch is a delta that conflicts with the Debian branch on
  every later merge.

  It also reports when the source mentions a later year than
  `debian/copyright` claims — the half neither other check sees, since
  a file can credit the right people under the right license and still
  be two years out of date. The `Files: debian/*` stanza is ignored in
  that comparison, being the packaging's own and current by
  construction, and an open-ended `2020-present` is never stale.

  `lrc` compares licenses, not copyright holders, so a vendored file
  under the same license as everything else gives it nothing to
  report. When it passes, `decopy` scans the source for those years
  and, where `dfsg-author-check` isn't installed, names any
  holder that `debian/copyright` never mentions, writing the scan
  beside the build artifacts for you to compare. Nothing is applied
  from it: decopy's grouping is its own guess, and its holder list
  carries junk. `debian/patches` is excluded from that scan, because a
  patch file carries copies of upstream text — the lines it removes
  among them — which decopy reads as copyright statements.

  Each warning is followed by `see:` lines naming where its rule and
  its tool are documented, as `check`'s findings are. The file itself
  is covered by Debian Policy, "Copyright information" and
  "Machine-readable copyright information", and by DEP-5. `cme` (from
  the cme and libconfig-model-dpkg-perl packages) and `licensecheck`,
  which `lrc` runs, are in the Developer's Reference's tools appendix,
  and its checklist for sponsoring a new package asks for both checks.
  `dfsg-author-check`, from the DFSG team, has a man page.
  `lrc` (licenserecon) and `decopy` (decopy) are listed only on the
  Debian wiki, at https://wiki.debian.org/CopyrightReviewTools.

  Whether the orig tarball is offered for upload depends on where the
  package is going. Uploads to the Debian archive (dput's default
  target, unless `~/.dput.cf` sets another `default_host_main`, or
  `--upload-target ftp-master`) — `update` to unstable,
  proposed-updates and backports, which share one pool — use
  dpkg's own rule (`-si`): the orig ships with a new upstream version
  and is left out for the revisions after it, which the archive
  resolves from what it already has. Everywhere else it is included
  (`-sa`): a PPA, a dput host such as `mentors`, a Debusine personal
  repository. None of those can fall back on that pool, and the rebuild
  versions `dbranch` generates reuse the upstream version, so dpkg would
  otherwise leave the tarball out. The flag is always in the narrated
  command, so you can see which one a run chose.

  An upload to the archive that leaves the orig out works only if the
  archive's pool has the very file the `.dsc` names. So when the run
  includes `upload` and the archive already has this upstream version,
  `source` first compares the orig files it would use (the tarball, any
  component tarballs and their `.asc` signatures) with the ones the
  archive's `.dsc` lists (`rmadison -a source`, then the `.dsc` from the
  pool, and `sha256sum`). If they differ, such as pristine-tar's
  `.tar.gz` where the archive has `.tar.xz`, it moves the local ones
  aside as `<name>.dbranch-replaced` (numbered when that name is taken)
  and downloads the archive's with `curl`, each checked against the
  `.dsc` before it takes the real name, after asking at a terminal
  (default yes; `--yes` does it). Without a terminal it stops and prints
  those commands. A run that uploads a source package built in an
  earlier run checks that its `.dsc` names the archive's orig, and
  rebuilds it, before the `build` stage, when it doesn't.
- **`build`** — `pbuilder-dist <codename> ../<dsc>` — scratch-build
  the source package in the codename's chroot.

  `build` and `upload` consume what `source` produced. When `source`
  isn't part of the same run, `dbranch` checks the file first: if it was
  built before the current commit — or, for an upload, offers no orig
  tarball where one is needed — it offers to rerun `source` (default
  **yes**), and going ahead without it uses what is on disk. If it is
  missing altogether, `dbranch` instead offers to build it (default
  **no**) and otherwise stops, naming the stage to run. `--yes` accepts
  all of these, a non-interactive run takes the default (so a missing
  source package fails), and `--dry-run` skips the check.
- **`lint`** — `lintian -I` on the source package (`../<pkg>_<ver>.dsc`)
  and on the built **`.deb`s** in `~/pbuilder/<codename>_result/`
  (`~/pbuilder/backports/<base>_result/` for a backport; `-I`
  surfaces info-level tags too). When that directory holds builds for
  several architectures, it reads the packages an upload would take, and
  the `_all` ones. The `.dsc` rather than the `.changes`
  so both can be linted in one invocation. lintian is quiet when clean,
  so its output is echoed with a tag-count summary. It uses lintian's
  default exit convention (non-zero on error-level tags) and propagates
  that status.
- **`push`** — for the Debian branch (`update`), first create
  `debian/salsa-ci.yml` from the upstream template when the branch has
  none (as is it builds against unstable, which is what that branch
  wants) and commit it, so the first push already runs a pipeline; a
  rebuild branch got its file, with the preset, in the merge stage.
  In a repository packaged from upstream's git, the release tag named by
  the changelog version (`0.3.1-1` → tag `0.3.1`) and the `pristine-tar`
  branch, once it exists, are pushed ahead of the branch, because salsa's
  CI builds the orig tarball from one of them (`gbp export-orig`) — a
  branch pushed alone fails there with "not a valid treeish".
  Then, when the branch carries a `debian/salsa-ci.yml`,
  check the CI config path of the branch's remote project (`glab api
  --hostname <host> projects/<group%2Frepo>`): Salsa
  only runs the file when that setting points at it, and a project
  that never had the file has it unset, so the push would start no
  pipeline and setting it afterwards needs a re-push. If unset, `dbranch`
  offers to set it (`glab api --hostname <host> -X PUT projects/<id>
  -f ci_config_path=debian/salsa-ci.yml`, needs Maintainer; `-y` sets it
  unasked, a non-interactive run only warns with the command). A path
  set to something else (the stock pipeline) is left alone, since the
  setting is project-wide, but reported: a note on a `debian/*` branch,
  where only the `RELEASE` pin goes unused, a warning on a PPA branch,
  whose relaxations the stock pipeline lacks. Then push the
  branch to its remote (`git push -u <remote> <branch>` until the
  branch has an upstream on that remote, which the first push sets; a
  plain `git push` after that), then
  (unless `--nowait`)
  watch the pushed commit's GitLab CI pipeline to completion. `dbranch`
  polls `glab ci list -R <remote-url> --sha <commit> -F json`,
  targeting the **exact commit** rather than the branch — so it can't
  accidentally report the *previous* commit's pipeline in the window
  after `git push` before GitLab has created the new one — and the
  branch's remote explicitly, rather than letting glab pick one. It
  waits until the pipeline finishes: a `failed`/`canceled` result
  makes `dbranch` exit non-zero; `success`/`skipped`/`manual` pass; if
  no pipeline shows up within ~3 minutes it's treated as benign
  (nothing to watch). It also polls the pipeline's jobs and prints each
  one as it finishes (`✓ build source (build)`, `✗ … — failed`, with
  GitLab's failure reason). When the pipeline fails and some of its
  jobs failed on the CI infrastructure rather than in what they build
  or test, `dbranch` lists them
  and offers to retry them (`glab ci retry <job>`, default yes), then
  goes on watching; each job is retried at most twice. Such a job has
  a GitLab failure reason such as `runner_system_failure` (which a
  runner that cannot pull its image also reports), or failed in its
  script at a step that fetches from salsa or a mirror (`gbp pull`,
  `git fetch`, `apt-get update`), with an error from salsa or the
  network: a git fetch cut off with a 50x, salsa's busy page, apt unable
  to reach or resolve a mirror. The watch reads those logs, four at a time,
  and lists each such job with the line that matched. `--yes` retries
  without asking, and without a terminal the `glab ci retry` commands
  are printed instead. When every failed job failed on the
  infrastructure and nothing is left to retry, it asks whether to carry
  on without CI (default no), so the run goes on to its next stages
  with a warning; never under `--yes` or without a terminal. When the
  GitLab API answers with a temporary error (503, "busy"), the watch
  waits a minute and asks again, five times at most; a refused retry
  stops that round, and the rest are sent once the wait has passed and
  the pipeline has finished. Any other API error ends the watch at once.
  Before watching, `dbranch` checks `glab auth
  status --hostname <host>` for that instance (glab stores a token per
  host) and fails early with the `glab auth login` command to run if
  you're not logged in. `--nowait` pushes without waiting; attach to a
  running pipeline later — after a `--nowait` push or a dropped
  connection — with `dbranch watch-ci [<branch>]` (defaults to the
  current branch; it watches the branch-tip commit's pipeline).
- **`upload`** — `dput` the built source `.changes` (from
  `debuild -S`) to its archive. Give the target with `--ppa
  <user/name>` (sugar for a `ppa:<user/name>` dput target; a leading
  `ppa:` is accepted) or `--upload-target <host>` for any dput host
  (e.g. `mentors`, `ftp-master`); the two are mutually exclusive and
  one is required. Runs after `push` so CI can pass before publishing.
  **Opt-in** — not part of `all`.

  For Debian targets, `--debusine <name>` uploads to a [Debusine
  personal repository](https://wiki.debian.org/DebusineDebianNet#Repositories)
  instead: `dput -O debusine_workspace=r-<name>-<srcpkg>
  -O debusine_workflow=publish-to-<suite>-<srcpkg> debusine.debian.net
  …`, where `<suite>` is the target's **base** release — a trixie
  backport publishes to `trixie`, `update` publishes to `sid`. The
  project part defaults to the source package name, which fits a repo
  shipping a single package; `--debusine-project <project>` overrides
  it for a shared workspace hosting several packages (the wiki's
  `r-YOURNAME-PROJECTNAME` pattern). Needs
  `dput-ng`, `debusine-client` (the dput profile) and a
  `debusine setup` token; all are pre-flighted before any work. Ubuntu PPA targets can't use
  it (Debusine hosts Debian suites only).

  For a **PPA** target, `dbranch` first checks via the Launchpad API
  (`curl … getPublishedSources`) whether the package is already in that
  PPA. If not — or the PPA name can't be verified — it asks to confirm
  before uploading (default **no**), to catch a wrong/typo'd `--ppa`. A
  genuine first upload is confirmed once (like trusting a new SSH host).
  `--yes` or a non-interactive run warns and proceeds instead of
  prompting; a missing `curl` skips the check.

  An upload to the Debian archive (`--upload-target ftp-master`, or
  dput's default target unless `~/.dput.cf` sets another
  `default_host_main`) that brings a source or binary package its suite
  doesn't have yet goes through NEW, where ftp-master reviews the
  binaries as well, so it can't be source-only: a package's first
  upload, or a SONAME bump that renames `libfoo1` to `libfoo2`. That
  holds for every suite: a package's first backport is NEW even when
  the release has it. `dbranch` asks `rmadison -u debian -s <suites>`
  about the source package and each binary package in `debian/control`,
  where the suites follow the target: `unstable,experimental` for
  `update`, `<codename>-backports` for a backport, and
  `<codename>,<codename>-proposed-updates` for a proposed-update. When
  any is missing it says which, signs the `.changes` the `build`
  stage's pbuilder run left (`debsign`) and uploads that instead. Of builds
  for several architectures, as in a result directory synced between
  machines, it takes this machine's. For such an
  upload the build passes `--debbuildopts -sa`, so that `.changes`
  carries the orig tarball, which a new source package needs and the
  archive accepts again when it already has it. An `update` run
  that uploads builds against unstable; `dbranch` warns when
  `--build-suite` names another suite. Building in an earlier run needs
  `--stage build --build-suite unstable`, as a run without the `upload`
  stage builds against testing. The `lint` stage in a run that doesn't
  build reads the newest build of the version, against either suite. A `rebuild` builds in its target release's chroot. When only binary packages
  are new and the changelog says `unstable`, it notes that the
  Developer's Reference prefers such uploads to go to experimental.
  The binaries come from the build, so run `build` first, in the same
  run or an earlier one from the same commit; a missing or older
  `.changes` stops the upload with a message naming the stage.

  Before an upload that goes through NEW, and before the `push` stage in
  the same run, `dbranch` runs the checks of `dbranch check` on the
  packages that upload carries and on `debian/copyright`. That includes
  running each program they install, on this machine, with `--help`:

  - Warnings and notes are shown, and the run continues.
  - A blocker, such as an installed program that fails to run, is asked
    about at a terminal (default **no**). Without a terminal it stops the
    run, and `--yes` doesn't answer it.
  - `--skip-new-check` leaves the checks out.

  `update` recognizes a **non-maintainer upload**: one whose top
  changelog entry is signed by someone in neither `Maintainer` nor
  `Uploaders` of `debian/control`, unless the entry starts "Team
  upload.". It says so, and warns when the
  version isn't an NMU version (`1.2-3.1`, or `1.2+nmu1` for a native
  package) or the entry doesn't start with "Non-maintainer upload.".
  `--delayed <days>` sends the upload to the archive's DELAYED queue
  (`dput --delayed <days>`, 0 to 15), and `--delayed none` uploads with no
  delay. An NMU without either asks at a terminal and is refused
  otherwise.

  To help choose, it prints the delay the Developer's Reference
  recommends ("When and how to do an NMU": 0, 2, 5 or 15 days) for the
  bugs the entry closes, with each bug's severity and age and who last
  replied to it, read from the bug tracker (`bts status`, and `curl` of
  the bugs' logs). It recommends 0 days only for release-critical bugs
  over a week old that are open, aren't tagged pending, and that nobody
  but the reporter and you wrote to in the last 7 days, bugs merged with
  them included; it can't see a fix in progress elsewhere. The lookups
  are given up after 30 and 60 seconds. Where `--delayed` differs, it
  offers the recommendation instead; Enter picks the longer of the two.
  With `--yes` or no terminal, it notes the difference and keeps
  `--delayed`. `--explain` lists all four recommendations. `--delayed`
  works for a maintainer's upload too, and only with an upload to the
  archive.

  After an NMU's upload to the archive, `update` does the bookkeeping
  that follows from it, right after the upload, or on its own with the
  `notify` stage below. Before mailing a bug about a DELAYED upload it
  checks that ftp-master lists the upload in the queue (`curl` of
  `https://ftp-master.debian.org/deferred/status`); until it does, it
  says so and leaves the mail for a later `--stage notify`. DELAYED/0
  skips the check, since it is processed at the next queue run. Once it
  is listed, `update` also prints the `dcut` commands that cancel the
  upload or change its delay, for when the maintainer asks for either;
  it runs neither. They name the `ftp-master` host, which is only needed
  where dput's default is another one, as on Ubuntu.

  - It looks up each bug the entry closes (`bts status`, and `curl` of
    its log) and builds a mail to `<bug>@bugs.debian.org` with what the
    bug lacks:
    - the diff of the upload, unless you sent one for this version
      since signing the entry, by `nmudiff` or with a diff named for the version
      attached. The mail has `nmudiff`'s subject and `Control: tag -1 +
      patch`, unless the bug has the tag;
    - for a DELAYED upload to an open bug not yet tagged pending, the
      day it reaches the archive, with `Control: tag -1 + pending`.

    A bug that lacks neither gets no mail, so the stage can be run
    again. At a terminal with a desktop session it offers to open the
    mail with `xdg-email`, the diff attached, so you read and send it
    from your mail client; otherwise it prints the mail and the diff's
    path.
    An upload no longer in the queue still gets its diff sent to the
    bugs it closed.
  - The diff is made with `debdiff`, against the newest earlier version
    in `debian/changelog` that was in the archive (a cancelled NMU
    wasn't), fetched from snapshot.debian.org with `debsnap`. It is
    written beside the repository as `<package>-<version>-nmu.diff`.
    For a package that keeps its changes in git
    (`single-debian-patch`), the diff shows the changed files
    themselves, not the generated `debian-changes` patch.
    When `debsnap` fails, the `.dsc` of the version before, beside the
    repository, is used, unless it was an NMU too, which may have been
    cancelled. When no diff can be made, a note says why, and only a bug
    still to be told of the delay gets a mail.
  - It looks for open merge requests whose source branch is the
    current one and whose head is the commit uploaded, in each GitLab project
    the remotes point at (the team's, for an NMU prepared on a fork),
    and, unless one already has a note on this upload, offers to note the
    upload there with `glab mr note`. At a terminal it asks, defaulting
    to yes; `--yes` posts; with no terminal it prints the command.

  `update` also recognizes a **sponsored upload**: a package someone
  else prepared, which you build, sign and upload for them. It is one
  when the run makes the source package, builds, uploads or tags, and the
  top changelog entry is signed with an address that is neither on your
  signing key nor in `DEBEMAIL`, `EMAIL` or git's `user.email`. The key
  is the one devscripts' configuration names (`DEBSIGN_KEYID` or
  `DEBSIGN_MAINT` in `/etc/devscripts.conf` or `~/.devscripts`), else
  gpg's default; without one, only `--sponsor` makes a run sponsored.
  `--no-sponsor` treats the upload as your own, as for a team package
  whose last entry a colleague signed. A sponsored run says whose
  package it is, and:

  - It commits nothing: no `debian/salsa-ci.yml` is added, and the
    `import`, `wrap-and-sort`, `copyright` and `push` stages are refused.
    `dbranch check` reports on the packaging without changing it. Files
    that aren't committed are listed in a warning. An orig tarball
    generated from upstream's git isn't recorded on the `pristine-tar`
    branch.
  - An `UNRELEASED` entry is refused: the sponsee releases it, so the
    upload's `Changed-By` is theirs. Building one is work in progress,
    not a sponsored run, unless `--sponsor` is given.
  - `debsign` is given your key (`-k`) when devscripts' configuration
    names none, as it would look for the sponsee's. Before the upload,
    the run shows its `Changed-By` and who signed it. A `.changes` that
    names someone else is not uploaded, nor is a `.changes` or `.dsc`
    that your key didn't sign, such as the sponsee's own from mentors.
  - The `tag` stage tags the release and prints the push rather than run
    it, as for an NMU.
  - A run that makes the source package or uploads first fetches the
    packaging remote, if there is one, and stops when the sponsee has
    pushed commits the local branch lacks.

  The checks before NEW and the NMU steps work as for your own upload;
  whether it is an NMU depends on the sponsee's address, not yours.

  `--with-binaries` includes the binaries when the check finds nothing
  new, or can't run: without `rmadison`, when it fails or prints
  something other than archive rows, and under `--dry-run`, which shows
  the check without running it. When the check can't run, an upload with
  this flag is taken to go through NEW, so its packages are checked as
  above.

  > **dput over sftp:** with a `"method": "sftp"` dput profile,
  > dput-ng uploads via paramiko, which prompts to trust the host's SSH
  > key. It **reads** `~/.ssh/known_hosts` but does **not** save keys
  > you accept at the prompt, so you get re-prompted on *every* run
  > (and it ignores `~/.ssh/config`'s `StrictHostKeyChecking`, so
  > `accept-new` there won't help). Under `--quiet` the prompt can't be
  > answered — the captured `dput` has no stdin — so the stage fails.
  > Fix it once by seeding the host key into `~/.ssh/known_hosts`
  > yourself; paramiko then finds it and never prompts:
  >
  > ```
  > ssh-keyscan ppa.launchpad.net >> ~/.ssh/known_hosts
  > ```
  >
  > If the prompt names several hosts, `ssh-keyscan` each. Don't
  > disable host-key checking — it removes the MITM protection on the
  > upload.
- **`notify`** (`update` only) — an NMU's bookkeeping on its own, for
  an upload made earlier or by hand: the mail to its bugs and
  the note on its merge request, described under `upload`. It reads
  the upload from the top changelog entry, and takes `--delayed` for
  the queue it went to. **Opt-in** — not part of `all`.
- **`tag`** — tag the release: remove the `debian/files` that
  `debuild -S` leaves (or run `dh clean` when the tree holds anything
  else), so `gbp tag` sees a clean tree, then `gbp tag`, which
  derives the version from `debian/changelog` and gbp's `debian-tag`
  format, then push it to the packaging remote in one `git push`: the
  Debian tag, the upstream tag, and those of the Debian branch, the
  upstream branch (up to the upstream tag) and `pristine-tar` (when
  gbp.conf turns it on) that the remote lacks or has an older commit
  of. Runs after `upload`. **Opt-in** — not part of `all`.
  - An `UNRELEASED` top entry stops the stage before anything runs:
    release it (`dch -r ''`) and commit first.
  - Before tagging, it runs `git fetch --tags <remote>` and stops if
    the remote's Debian branch has commits the local one lacks: merge
    or rebase onto them first. A run that also imports, merges,
    builds or uploads checks this before its first stage too.
  - The upstream branch, and `pristine-tar` when gbp.conf turns it on,
    are then tracked (`git branch --track`) when only the remote has
    them, as after a plain `git clone`, or fast-forwarded
    (`git fetch <remote> <b>:<b>`) when behind; one that has diverged
    stops the stage.
  - A Debian tag already on HEAD is not made again, so rerunning
    `--stage tag` after a failed push only pushes. Then a remote
    Debian branch with commits on top of the release is fine: it is
    left as it is, and the rest is pushed. A tag of that name on
    another commit stops the stage: delete it if it was never pushed,
    or release a new version.
  - A branch the remote has past the release, such as the upstream
    branch of a backport, is left as the remote has it. An upstream
    branch or tag that exists neither locally nor on the remote is
    left out, with a warning; packaged from upstream's git, a missing
    upstream branch is left out without one.
  - A `gbp tag` that makes a tag of another name than the one `dbranch`
    derives from gbp.conf's `debian-tag` stops the stage before the
    push.
  - The names come from the settings gbp itself would use, from every
    config file it reads: the Debian tag's as for `gbp tag`, the
    upstream tag's and the branches' as for `gbp push`.
  - An NMU or a sponsored release is tagged, but its push is printed
    rather than run, since the remote is the maintainer's repository; it
    needs no packaging remote.
  - After an upload, a failed tag or push is a warning, and the rest
    of the run goes on (an NMU's follow-up, a bulk rebuild's next
    targets); the run then exits with an error listing it.
- **`all`** — `merge`, `build`, `lint`, `push` (not `upload`/`tag`,
  which are deliberate publish/release steps).

```
$ dbranch rebuild noble                  # merge stage only (default)
$ dbranch rebuild noble --stage all      # merge, build, lint, push
$ dbranch rebuild noble --stage build,lint   # build an already-merged branch, then lint
$ dbranch rebuild noble --stage push --nowait   # push, don't wait for CI
$ dbranch rebuild ubuntu/questing --stage upload --ppa me/sugarjar  # dput to a PPA
$ dbranch watch-ci noble                 # attach to noble's CI pipeline
```

When a stage command fails, `dbranch` exits with that command's own
exit code (not a generic `1`), so CI sees the real status.

`<N>` is `1` for a new Debian version, bumped if you rebuild the same
version again. The Debian base version is detected even when run from
a PPA branch (a `~<codename>+<N>` suffix is stripped first).

### Learning / sanity-checking

`--explain` and `--dry-run` are separate and composable:

- `--dry-run` prints every command **without running anything** — a
  tutorial. `check` and `autopkgtest` are reports, so a dry run still
  runs the steps that change nothing you own (reading the packages and
  git's state, `patch --dry-run`, unpacking into a temporary directory
  and running the programs there), and skips only writing
  `debian/tests`.
- `--explain` **runs** the workflow but narrates each command and
  pauses for Enter before running it (Ctrl-C aborts), so you can step
  through, learn it, or sanity-check a real run. After a step `dbranch`
  edits a file itself (the changelog conflict/normalization, the
  gbp.conf / salsa-ci.yml tweaks) it shows `git diff` of the change
  and pauses, so you see what it did before it's committed.
- `--explain --dry-run` together is a pure walkthrough.
- `--quiet` (`-q`) is the opposite end: it suppresses the tools'
  output, leaving only `dbranch`'s step headings, and replays a
  command's output only if it fails. Mutually exclusive with
  `--explain`. **Caveat for `--stage build --quiet`:** `pbuilder-dist`
  runs under `sudo`, and `--quiet` captures the command's I/O — so a
  `sudo` password prompt can't be answered and the build hangs/fails.
  Set up passwordless `sudo` for `pbuilder-dist` (or pre-authenticate
  `sudo` in the same session) before a quiet build.

```
$ dbranch rebuild noble --dry-run        # on debian/unstable, damo 3.2.8-1

» noble (codename: noble)
    $ git checkout noble
    $ git merge --signoff --no-edit debian/unstable

» Resolve the debian/changelog conflict
    $ git add debian/changelog
    $ git commit -s --no-edit

» Generate the rebuild changelog entry
    $ gbp dch --bpo -R -D noble

» Normalize the entry to 3.2.8-1~noble+1 / "Rebuild for noble"
    $ git commit -s -m 'Update changelog for 3.2.8-1~noble+1 release' debian/changelog
```

The build stage (`--stage build` / `all`) creates the codename's
pbuilder chroot automatically the first time (when
`~/pbuilder/<codename>-base.tgz` is absent) with `pbuilder-dist
<codename> create` before building. When the chroot already exists but
is older than a day it is refreshed (`pbuilder-dist <codename> update`)
so the build isn't against stale packages; `--refresh-chroot` forces a
refresh regardless of age and `--no-refresh-chroot` skips it. A
backport's chroot is `~/pbuilder/backports/<base>-base.tgz`, created and
refreshed the same way with `PBUILDFOLDER` and `--backports` (above).

Commands are color-coded on a terminal; color is dropped automatically
when output is piped or `NO_COLOR` is set.

Use `-C <dir>` to run against a package tree other than the current
directory.

## System-wide configuration

This tool keeps no settings of its own, but it does read a `[defaults]`
table — for pinning the flags you always pass — from
`/etc/dbranch/config.toml` and `~/.config/dbranch/config.toml`, the user
file overriding the system one per key and command-line flags overriding
both. Either path may be absent. See the root `DEVELOPMENT.md` for the
table format.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
