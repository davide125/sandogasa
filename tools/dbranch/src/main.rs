// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use dbranch::candidates::{self, FindOptions, Kind};
use dbranch::plan;
use dbranch::rebuild::{self, ChrootRefresh, Options, UpdateOptions};
use dbranch::ui::Ui;
use dbranch::upstream::{self, CloneOptions};

/// Automates the routine work on a Debian package kept in git with
/// git-buildpackage. It packages new upstream releases, rebuilds the
/// package for Ubuntu PPAs, Debian stable updates and backports, and can
/// build, lint, push, upload and tag the result.
///
/// It can also start a package from upstream's git tags, repair a
/// branch's packaging setup, check packaging files, and list
/// release-critical bugs that may suit an NMU.
///
/// With --explain, each command narrates its steps and shows the exact
/// commands before running them, so you can follow along or learn to do
/// the work by hand.
#[derive(Parser)]
#[command(
    about,
    max_term_width = 80,
    version = sandogasa_cli::version!(),
    before_help = sandogasa_cli::banner!()
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write an autopkgtest that runs what the package installs.
    #[command(long_about = "\
Write an autopkgtest that runs the programs a package installs. A
package can build, lint clean, and install a program that does not
start, because nothing in a build runs it; the cheapest guard against
that is a test which invokes what you shipped, even if it only asks
for the help text.
The verb is probed rather than guessed. There is no single way to ask
a program to describe itself -- --help is the common answer, help the
subcommand style, -h the terse one -- and a generated test that
guesses wrong fails for a reason that has nothing to do with the
package. Each program is run until one works, and that is what gets
written.
Keeps debcargo's own generated stanzas, placing the smoke test above
them, so a crate's cargo tests keep running too.")]
    Autopkgtest {
        /// Built package(s) whose programs to probe (repeatable/CSV).
        #[arg(
            long,
            required = true,
            num_args = 1..,
            value_delimiter = ',',
            value_name = "DEB"
        )]
        deb: Vec<PathBuf>,

        /// Narrate each command, running only what changes nothing you own,
        /// and show the debian/tests it would write.
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Run in this package working directory.
        #[arg(short = 'C', long, default_value = ".", value_name = "DIR")]
        repo: PathBuf,
    },

    /// Check packaging files instead of trusting them.
    #[command(long_about = "\
Check packaging files instead of trusting them. debian/ is often
adopted rather than written -- from upstream, from an older release,
from a generator's overlay -- and then goes stale quietly: a
changelog naming a version that is no longer being packaged, a patch
upstream already applied, a file that is in the source and reaches no
package. None of that stops a build, so a build is not what finds it.
Reads the source tree by default, which needs no build. Give --deb to
add the two checks that need one: whether everything the source ships
reaches a package, and whether the programs it installs actually run
-- the second being the one a build can never do for you.
Give --archive to check that the packaging remote still has what the
version in unstable was made from: its tags, and pristine-tar entries
that give the archive's orig tarballs.
Give --orig to list how the orig tarball differs from upstream's git at
the release's tag.
Writes nothing. Exits non-zero when something would block a sponsor.")]
    Check {
        /// Also check that the packaging remote has what the version in
        /// unstable was made from (needs the network).
        #[arg(long)]
        archive: bool,

        /// Built package(s) to check against (repeatable or CSV).
        #[arg(long, num_args = 1.., value_delimiter = ',', value_name = "DEB")]
        deb: Vec<PathBuf>,

        /// Narrate each command; check changes nothing, so it still runs
        /// them.
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Print findings as JSON.
        #[arg(long, conflicts_with = "dry_run")]
        json: bool,

        /// Also compare the orig tarball with upstream's git (needs the
        /// network).
        #[arg(long)]
        orig: bool,

        /// Policy's upgrading-checklist.rst (default: the installed
        /// debian-policy's).
        #[arg(long, value_name = "FILE")]
        policy_checklist: Option<PathBuf>,

        /// Run in this package working directory.
        #[arg(short = 'C', long, default_value = ".", value_name = "DIR")]
        repo: PathBuf,
    },

    /// Clone upstream's git to package it straight from its tags.
    #[command(long_about = "\
Clone upstream's git to package it straight from its tags (gbp's
\"upstream uses git, no tarballs\" flow): clone with upstream as
remote upstream, start the Debian branch at the newest release tag,
and commit a debian/gbp.conf naming the tag style (upstream-tag) with
pristine-tar enabled. When upstream itself carries a debian/* branch,
offers to start from it instead (its packaging commits stay in the
history, so diverging is ordinary commits), merging the tag in.
--salsa NAMESPACE also creates the packaging project on salsa and adds
it as origin (the first push is update --stage push, which adds the
CI file); --mr registers the clone with myrepos.
Later releases are then merged in by update,
which detects this layout, and the source stage generates the orig
tarball from the tag with gbp export-orig. Writing the rest of
debian/ is left to you.")]
    Clone {
        /// Upstream git URL.
        #[arg(value_name = "URL")]
        url: String,

        /// Directory to clone into (default: the repository's name).
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,

        /// Debian packaging branch to create.
        #[arg(
            long,
            value_name = "BRANCH",
            default_value = "debian/latest",
            help_heading = "Branches"
        )]
        debian_branch: String,

        /// Start from upstream's own debian/* branch without asking.
        #[arg(long, conflicts_with = "fresh", help_heading = "Branches")]
        from_upstream_packaging: bool,

        /// Ignore any debian/* branch upstream carries; start at the tag.
        #[arg(long, help_heading = "Branches")]
        fresh: bool,

        /// Name for the remote holding upstream's git.
        #[arg(
            long,
            value_name = "NAME",
            default_value = "upstream",
            help_heading = "Branches"
        )]
        upstream_remote: String,

        /// Upstream release to start from (default: the newest tag).
        #[arg(long, value_name = "VERSION", help_heading = "Branches")]
        upstream_version: Option<String>,

        /// Register the clone with myrepos (mr config).
        #[arg(long, help_heading = "Setup")]
        mr: bool,

        /// mrconfig to register in (default: ~/.mrconfig).
        #[arg(long, value_name = "PATH", requires = "mr", help_heading = "Setup")]
        mrconfig: Option<PathBuf>,

        /// Create the packaging project on salsa.debian.org in this
        /// namespace and add it as origin (pushing is update's job).
        #[arg(long, value_name = "NAMESPACE", help_heading = "Setup")]
        salsa: Option<String>,

        /// Normalize adopted debian/ with wrap-and-sort, in its own
        /// commit (devscripts).
        #[arg(long, help_heading = "Setup")]
        wrap_and_sort: bool,

        /// Print the commands without running anything (a tutorial).
        #[arg(long, help_heading = "Writing")]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long, help_heading = "Output")]
        explain: bool,

        /// Suppress tool output, showing it only when a step fails.
        #[arg(short, long, conflicts_with = "explain", help_heading = "Output")]
        quiet: bool,
    },

    /// Create a Debusine personal repository, if it is not there.
    ///
    /// rebuild and update do this before an upload they are driving.
    /// This is the same check and the same recipe for an upload they
    /// are not: a package built from a debcargo tree, say, which has
    /// no packaging repository for them to work in.
    DebusineRepo {
        /// Create what is missing without asking.
        #[arg(short = 'y', long)]
        assume_yes: bool,

        /// Print the commands without running anything (a tutorial).
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Repository owner's Debusine name (workspace r-NAME-PROJECT).
        #[arg(long, value_name = "NAME")]
        owner: String,

        /// Project the repository serves (its suite is SUITE-PROJECT).
        #[arg(long, value_name = "PROJECT")]
        project: String,

        /// Base Debian suite the repository publishes to.
        #[arg(long, default_value = "sid", value_name = "SUITE")]
        suite: String,
    },

    /// Write the DEP-3 commit template a patch is written with.
    #[command(long_about = "\
Write the DEP-3 commit template a patch is written with. On a
3.0 (quilt) package a fix to a file outside debian/ cannot be a
commit on the packaging branch -- the orig tarball comes from
upstream, so dpkg-source stops with \"aborting due to unexpected
upstream changes\" and you find out at build time, having already
made the commit. It has to be a patch, written on the gbp pq branch.
What goes wrong next is the header: gbp pq export turns the commit
message into the patch header, so a message with no Forwarded: field
yields a patch that does not say whether upstream has seen the fix,
which is what a sponsor asks first. This puts those fields in front
of you as you write the commit.
Written to .git, so it is neither committed nor shipped, and
overwritten freely since the content is fixed. It deliberately does
not set commit.template, which git cannot scope to one branch and
which would then apply to packaging commits too, where DEP-3 fields
mean nothing.")]
    Dep3Template {
        /// Print the commands without running anything (a tutorial).
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Print the template instead of writing it.
        #[arg(long)]
        print: bool,

        /// Run in this package working directory.
        #[arg(short = 'C', long, default_value = ".", value_name = "DIR")]
        repo: PathBuf,
    },

    /// List release-critical bugs that may suit an NMU.
    #[command(long_about = "\
List the open release-critical bugs that affect both testing and
unstable, to choose one to fix with a non-maintainer upload (NMU).
They come from UDD, the Ultimate Debian Database
(https://udd.debian.org/bugs/), in one request. The bug longest without
activity comes first, with its severity, the package's last upload and
popcon count, the day it leaves testing, and whether it is a key
package.
Bugs that already have a fix or an answer are left out and counted;
--include lists them.
Name bugs to look those up in detail instead: who replied and when,
the delay the Developer's Reference recommends, and for their source
packages the versions, the state of the packaging repository, a newer
upstream release, and how many packages need them. --details does so
for the list, when it has 20 bugs or fewer.
The order is no recommendation. Whether an NMU is welcome is in the
bug's log: read it, and ask the maintainer, before starting on one.
Writes nothing.")]
    FindNmu {
        /// Bugs to look up in detail, instead of listing any (up to 20).
        #[arg(
            value_name = "BUG",
            value_parser = parse_bug,
            conflicts_with_all = ["details", "ftbfs", "include", "installed"]
        )]
        bugs: Vec<u32>,

        /// Look up each listed bug in detail (20 bugs or fewer).
        #[arg(long)]
        details: bool,

        /// Print the queries without running them (a tutorial).
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Only bugs tagged ftbfs (the package fails to build).
        #[arg(long)]
        ftbfs: bool,

        /// Also list these kinds of bugs (repeatable or CSV).
        #[arg(long, value_enum, value_delimiter = ',', value_name = "KIND")]
        include: Vec<Kind>,

        /// Only bugs in packages installed on this machine.
        #[arg(long)]
        installed: bool,

        /// Print the bugs as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Fix up existing branch(es): gbp.conf, salsa-ci.yml, and on the
    /// Debian branch the upstream tag, branch and pristine-tar entry
    /// the current version's import left out, after offering to catch up
    /// with its remote.
    Fixup {
        /// Branch(es) to fix up (default: the current branch).
        #[arg(value_name = "BRANCH")]
        branches: Vec<String>,

        /// Print the commands without running anything (a tutorial).
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Suppress tool output, showing it only when a step fails.
        #[arg(short, long, conflicts_with = "explain")]
        quiet: bool,

        /// Git remote to look at for what it has (default: the branch's
        /// own, else the only one; asks when several could).
        #[arg(long, value_name = "NAME")]
        remote: Option<String>,

        /// Run in this package working directory.
        #[arg(short = 'C', long, default_value = ".", value_name = "DIR")]
        repo: PathBuf,
    },

    /// Rebuild a Debian package across its Ubuntu/PPA branches.
    Rebuild {
        /// PPA branch(es) to rebuild (repeatable or CSV).
        #[arg(
            value_delimiter = ',',
            value_name = "BRANCH",
            long_help = "\
PPA branch(es) to rebuild, repeatable or comma-
separated. Run from the Debian branch (the merge
source). A branch that doesn't exist is created from
it (codename = the name's basename). With none given,
all local branches except the current one and gbp's
upstream / pristine-tar branches are rebuilt."
        )]
        branches: Vec<String>,

        /// Bulk run: include EOL Ubuntu releases (default skips them).
        #[arg(long, help_heading = "Selection")]
        include_eol: bool,

        /// Run in this package working directory.
        #[arg(
            short = 'C',
            long,
            default_value = ".",
            value_name = "DIR",
            help_heading = "Selection"
        )]
        repo: PathBuf,

        /// Stages to run (repeatable or CSV).
        #[arg(
            long,
            value_delimiter = ',',
            value_name = "STAGE",
            help_heading = "Stages",
            long_help = "\
Stages to run, repeatable or comma-separated:
  merge   merge the Debian branch + write the rebuild
          changelog entry
  source  debuild -S the source package (-sa unless
          uploading to the Debian archive)
  build   pbuilder-dist scratch build of the .dsc
  lint    lintian on the built source package (warns,
          does not fail the run)
  push    git push the branch, then watch its CI
          pipeline via glab (see --nowait)
  upload  dput the built package (needs --ppa or
          --upload-target)
  tag     clean the tree, fetch the release branches,
          gbp tag the release, then git push it
  all     merge + source + build + lint + push
          (upload and tag are opt-in)
Defaults to merge (the others are opt-in for now)."
        )]
        stage: Vec<String>,

        /// Build stage: never auto-refresh the pbuilder chroot.
        #[arg(long, help_heading = "Stages")]
        no_refresh_chroot: bool,

        /// In the push stage, push but don't wait for / watch CI.
        #[arg(long, help_heading = "Stages")]
        nowait: bool,

        /// Build stage: force-refresh the pbuilder chroot first.
        #[arg(long, conflicts_with = "no_refresh_chroot", help_heading = "Stages")]
        refresh_chroot: bool,

        /// Git remote to push to and configure CI on (default: the
        /// branch's own, else the only one; asks when several could).
        #[arg(long, value_name = "NAME", help_heading = "Stages")]
        remote: Option<String>,

        /// Merge source branch (default: the checked-out branch).
        #[arg(long, value_name = "BRANCH", help_heading = "Stages")]
        source: Option<String>,

        /// Changelog urgency (default medium; e.g. high for security).
        #[arg(
            long,
            value_name = "LEVEL",
            default_value = "medium",
            help_heading = "Stages"
        )]
        urgency: String,

        /// Upload stage: Debusine repo owner (uploads to r-NAME-<pkg>).
        #[arg(
            long,
            value_name = "NAME",
            conflicts_with_all = ["ppa", "upload_target"],
            help_heading = "Upload",
            long_help = "\
Upload stage: publish to a Debusine personal repository instead of a
dput archive. NAME is the repository owner (the r-NAME-* workspace
prefix on debusine.debian.net); dbranch uploads with
  dput -O debusine_workspace=r-NAME-<srcpkg>
       -O debusine_workflow=publish-to-<suite>-<srcpkg>
(--debusine-project replaces <srcpkg> for shared workspaces)
where <suite> is the target's base release (a trixie backport
publishes to trixie). Debian targets only. Needs debusine-client and
a debusine setup token.
See wiki.debian.org/DebusineDebianNet#Repositories."
        )]
        debusine: Option<String>,

        /// Upload stage: Debusine project name (default: source pkg).
        #[arg(
            long,
            value_name = "PROJECT",
            requires = "debusine",
            help_heading = "Upload",
            long_help = "\
Upload stage: the Debusine project name — the part after the owner
in the r-NAME-PROJECT workspace and publish-to-<suite>-PROJECT
workflow. Defaults to the source package name, which fits a repo
shipping one package; a shared workspace hosting several packages
names its project here. Requires --debusine."
        )]
        debusine_project: Option<String>,

        /// Upload stage: target PPA (e.g. user/name; ppa: optional).
        #[arg(
            long,
            value_name = "PPA",
            conflicts_with = "upload_target",
            help_heading = "Upload"
        )]
        ppa: Option<String>,

        /// Upload stage: skip the checks an upload through NEW gets.
        #[arg(
            long,
            help_heading = "Upload",
            long_help = "\
Upload stage: don't check the packages before an upload that goes
through NEW. Without this flag, such an upload first runs the checks of
'dbranch check' on the packages it carries and on debian/copyright,
which run each program the packages install on this machine, with
--help. A blocker is asked about at a terminal, defaulting to no, and
stops the run without one, whatever --yes says."
        )]
        skip_new_check: bool,

        /// Upload stage: dput target host (e.g. mentors, ftp-master).
        #[arg(long, value_name = "TARGET", help_heading = "Upload")]
        upload_target: Option<String>,

        /// Upload stage: include the binaries the build stage makes.
        #[arg(
            long,
            help_heading = "Upload",
            long_help = "\
Upload stage: send the binary-including .changes the build stage's
pbuilder run leaves (signed with debsign) instead of the source-only
one. A backport or proposed-update that brings a source or binary
package new to its suite goes through NEW, which needs the binaries,
so dbranch checks with rmadison and includes them without this flag;
pass it when that check can't run, or to include them anyway. Refused
for an Ubuntu PPA target, as Launchpad accepts source uploads only."
        )]
        with_binaries: bool,

        /// Print the commands without running anything (a tutorial).
        #[arg(long, help_heading = "Writing")]
        dry_run: bool,

        /// Bulk run: skip the branch-set confirmation prompt.
        #[arg(short = 'y', long, help_heading = "Writing")]
        yes: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long, help_heading = "Output")]
        explain: bool,

        /// Suppress tool output, showing it only when a step fails.
        #[arg(short, long, conflicts_with = "explain", help_heading = "Output")]
        quiet: bool,
    },

    /// Update the Debian branch to a new upstream release.
    Update {
        /// Debian branch to update (defaults to the current branch).
        #[arg(value_name = "BRANCH")]
        branch: Option<String>,

        /// Run in this package working directory.
        #[arg(
            short = 'C',
            long,
            default_value = ".",
            value_name = "DIR",
            help_heading = "Selection"
        )]
        repo: PathBuf,

        /// Stages to run (repeatable or CSV).
        #[arg(
            long,
            value_delimiter = ',',
            value_name = "STAGE",
            help_heading = "Stages",
            long_help = "\
Stages to run, repeatable or comma-separated:
  import  gbp import-orig --uscan + gbp dch -c -R; or,
          when packaging from upstream's git (see
          clone), merge its release tag instead
  wrap-and-sort
          normalize debian/ with wrap-and-sort; opt-in,
          never part of all
  copyright
          check debian/copyright against the source, with
          debian/patches applied; re-runnable on its own
  source  debuild -S the source package (-si for the
          Debian archive, -sa for anywhere else)
  build   pbuilder-dist scratch build of the .dsc
  lint    lintian on the built source package
  push    git push the branch, then watch its CI
  upload  dput the built package (and, for an NMU,
          notify)
  notify  an NMU's follow-up on its own: the DELAYED
          mail to its bugs and a note on its merge
          request, for an upload made earlier
  tag     clean the tree, fetch the release branches,
          gbp tag the release, then git push it
  all     import + copyright + source + build + lint + push
Defaults to import."
        )]
        stage: Vec<String>,

        /// Debian suite to build against (default: unstable when the
        /// run uploads, else testing).
        #[arg(long, value_name = "SUITE", help_heading = "Stages")]
        build_suite: Option<String>,

        /// Build stage: never auto-refresh the pbuilder chroot.
        #[arg(long, help_heading = "Stages")]
        no_refresh_chroot: bool,

        /// In the push stage, push but don't wait for / watch CI.
        #[arg(long, help_heading = "Stages")]
        nowait: bool,

        /// Build stage: force-refresh the pbuilder chroot first.
        #[arg(long, conflicts_with = "no_refresh_chroot", help_heading = "Stages")]
        refresh_chroot: bool,

        /// Git remote to push to and tag for (default: the branch's
        /// own, else the only one; asks when several could).
        #[arg(long, value_name = "NAME", help_heading = "Stages")]
        remote: Option<String>,

        /// Remote holding upstream's git, to merge releases from
        /// (default: one named upstream, if present).
        #[arg(long, value_name = "NAME", help_heading = "Stages")]
        upstream_remote: Option<String>,

        /// Upstream release to merge in (default: the newest tag).
        #[arg(long, value_name = "VERSION", help_heading = "Stages")]
        upstream_version: Option<String>,

        /// Changelog urgency (default medium; e.g. high for security).
        #[arg(
            long,
            value_name = "LEVEL",
            default_value = "medium",
            help_heading = "Stages"
        )]
        urgency: String,

        /// Upload stage: Debusine repo owner (uploads to r-NAME-<pkg>).
        #[arg(
            long,
            value_name = "NAME",
            conflicts_with = "upload_target",
            help_heading = "Upload",
            long_help = "\
Upload stage: publish to a Debusine personal repository instead of a
dput archive. NAME is the repository owner (the r-NAME-* workspace
prefix on debusine.debian.net); dbranch uploads with
  dput -O debusine_workspace=r-NAME-<srcpkg>
       -O debusine_workflow=publish-to-sid-<srcpkg>
(--debusine-project replaces <srcpkg> for shared workspaces; the
Debian branch targets unstable, whose Debusine suite is sid).
Needs debusine-client and a debusine setup token.
See wiki.debian.org/DebusineDebianNet#Repositories."
        )]
        debusine: Option<String>,

        /// Upload stage: Debusine project name (default: source pkg).
        #[arg(
            long,
            value_name = "PROJECT",
            requires = "debusine",
            help_heading = "Upload",
            long_help = "\
Upload stage: the Debusine project name — the part after the owner
in the r-NAME-PROJECT workspace and publish-to-sid-PROJECT
workflow. Defaults to the source package name, which fits a repo
shipping one package; a shared workspace hosting several packages
names its project here. Requires --debusine."
        )]
        debusine_project: Option<String>,

        /// Upload stage: wait in the archive's DELAYED queue, or none.
        #[arg(
            long,
            value_name = "DAYS",
            value_parser = dbranch::nmu::parse_delay,
            help_heading = "Upload",
            long_help = "\
Upload stage: send the upload to the Debian archive's DELAYED queue
for DAYS (0 to 15) with dput --delayed DAYS, or upload with no delay with
none. A delay of 0 still goes through the queue. A non-maintainer
upload (one signed by someone outside Maintainer and Uploaders) needs
this flag unless the run can ask at a terminal, so an NMU never goes
out with no delay by accident. The run prints the delay the
Developer's Reference recommends for the bugs it closes, and offers it
where DAYS differs."
        )]
        delayed: Option<dbranch::nmu::Delay>,

        /// Treat the upload as your own, whoever signs its entry.
        #[arg(long, conflicts_with = "sponsor", help_heading = "Upload")]
        no_sponsor: bool,

        /// Upload stage: skip the checks an upload through NEW gets.
        #[arg(
            long,
            help_heading = "Upload",
            long_help = "\
Upload stage: don't check the packages before an upload that goes
through NEW. Without this flag, such an upload first runs the checks of
'dbranch check' on the packages it carries and on debian/copyright,
which run each program the packages install on this machine, with
--help. A blocker is asked about at a terminal, defaulting to no, and
stops the run without one, whatever --yes says."
        )]
        skip_new_check: bool,

        /// Upload what someone else prepared, changing nothing in it.
        #[arg(
            long,
            help_heading = "Upload",
            long_help = "\
Build, sign and upload a package someone else prepared, as their
sponsor. Their changelog entry stays as it is, so the upload's
Changed-By is theirs and only the signature is yours. The stages that
can change the packaging or its repository (import, wrap-and-sort,
copyright and push) are refused, as is an UNRELEASED entry, and a
release is tagged but not pushed.
This is the default for a run that builds, uploads or tags when the entry's signer is not on your signing key or in your
configured address; --no-sponsor turns it off."
        )]
        sponsor: bool,

        /// Upload stage: dput target (default: dput's own; e.g. mentors).
        #[arg(long, value_name = "TARGET", help_heading = "Upload")]
        upload_target: Option<String>,

        /// Upload stage: include the binaries the build stage makes.
        #[arg(
            long,
            help_heading = "Upload",
            long_help = "\
Upload stage: send the binary-including .changes the build stage's
pbuilder run leaves (signed with debsign) instead of the source-only
one. An upload to the Debian archive that brings a source or binary
package new to it goes through NEW, which needs the binaries, so
dbranch checks with rmadison and includes them without this flag;
pass it when that check can't run, or to include them anyway."
        )]
        with_binaries: bool,

        /// Print the commands without running anything (a tutorial).
        #[arg(long, help_heading = "Writing")]
        dry_run: bool,

        /// Answer yes to prompts (e.g. create a missing Debusine
        /// workspace) instead of asking.
        #[arg(short = 'y', long, help_heading = "Writing")]
        yes: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long, help_heading = "Output")]
        explain: bool,

        /// Suppress tool output, showing it only when a step fails.
        #[arg(short, long, conflicts_with = "explain", help_heading = "Output")]
        quiet: bool,
    },

    /// Watch a branch's GitLab CI pipeline via glab.
    WatchCi {
        /// Branch to watch (defaults to the current branch).
        #[arg(value_name = "BRANCH")]
        branch: Option<String>,

        /// Print the commands without running anything (a tutorial).
        #[arg(long)]
        dry_run: bool,

        /// Run, but narrate each step + command first (follow along).
        #[arg(long)]
        explain: bool,

        /// Run in this package working directory.
        #[arg(short = 'C', long, default_value = ".", value_name = "DIR")]
        repo: PathBuf,

        /// Retry jobs that failed on the CI infrastructure (a runner
        /// fault) without asking.
        #[arg(short = 'y', long)]
        yes: bool,
    },
}

/// `--deb` paths as given, made absolute against where dbranch was
/// started. The commands that read them run in `-C`'s directory, so a
/// relative path would otherwise be looked up there instead.
fn absolute_debs(debs: Vec<PathBuf>) -> Vec<PathBuf> {
    debs.into_iter()
        .map(|deb| std::path::absolute(&deb).unwrap_or(deb))
        .collect()
}

/// A bug's number, with or without the `#`.
fn parse_bug(value: &str) -> Result<u32, String> {
    let number = value.strip_prefix('#').unwrap_or(value);
    number.parse().map_err(|_| "not a bug number".to_string())
}

fn main() -> ExitCode {
    let cli = sandogasa_cli::parse_with_defaults::<Cli>(env!("CARGO_PKG_NAME"));
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dbranch: {e}");
            // Propagate a failing stage command's real exit code; any
            // other error is a generic failure.
            let code = e
                .downcast_ref::<dbranch::ui::StageFailure>()
                .map(|f| f.code)
                .unwrap_or(1);
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
    }
}

fn run(command: Command) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        Command::Autopkgtest {
            repo,
            deb,
            dry_run,
            explain,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet: false,
            };
            let opts = dbranch::autopkgtest::Options {
                repo,
                debs: absolute_debs(deb),
            };
            for entry in dbranch::autopkgtest::run(&opts, &ui)? {
                match entry.verb {
                    Some(verb) => println!("{} answers to {verb}", entry.program),
                    None => println!(
                        "{} answered to none of {} — the test says so rather \
                         than pretending otherwise",
                        entry.program,
                        dbranch::autopkgtest::HELP_VERBS.join(", ")
                    ),
                }
            }
            Ok(())
        }
        Command::Check {
            archive,
            repo,
            deb,
            json,
            orig,
            policy_checklist,
            dry_run,
            explain,
        } => {
            // Narration goes to stdout, so under --json it would
            // land in the middle of the document. `explain` is often
            // on from the config file rather than the command line,
            // which is exactly when this would be a surprise.
            let ui = Ui {
                explain: explain && !json,
                dry_run,
                quiet: json,
            };
            let opts = dbranch::check::CheckOptions {
                archive,
                repo,
                debs: absolute_debs(deb),
                json,
                orig,
                policy_checklist,
            };
            let findings = dbranch::check::run(&opts, &ui)?;
            match dbranch::check::has_blocker(&findings) {
                true => Err(Box::new(dbranch::ui::StageFailure {
                    command: "dbranch check".into(),
                    code: 1,
                })),
                false => Ok(()),
            }
        }
        Command::DebusineRepo {
            owner,
            project,
            suite,
            assume_yes,
            dry_run,
            explain,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet: false,
            };
            rebuild::debusine_repo(&ui, &owner, &project, &suite, assume_yes)
        }
        Command::Dep3Template {
            repo,
            print,
            dry_run,
            explain,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet: false,
            };
            dbranch::dep3::run(&repo, print, &ui).map_err(Into::into)
        }
        Command::FindNmu {
            bugs,
            details,
            dry_run,
            explain,
            ftbfs,
            include,
            installed,
            json,
        } => {
            // As for `check`: no narration in a JSON document.
            let ui = Ui {
                explain: explain && !json,
                dry_run,
                quiet: json,
            };
            let opts = FindOptions {
                include,
                ftbfs,
                installed,
                bugs,
                details,
                json,
            };
            candidates::run(&opts, &ui)
        }
        Command::Fixup {
            branches,
            repo,
            dry_run,
            explain,
            quiet,
            remote,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet,
            };
            rebuild::fixup(&ui, &repo, branches, remote.as_deref())
        }
        Command::Rebuild {
            branches,
            repo,
            stage,
            source,
            remote,
            nowait,
            refresh_chroot,
            no_refresh_chroot,
            urgency,
            yes,
            include_eol,
            ppa,
            upload_target,
            skip_new_check,
            with_binaries,
            debusine,
            debusine_project,
            dry_run,
            explain,
            quiet,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet,
            };
            let stages = rebuild::parse_stages(&stage)?;
            // --ppa is sugar for a ppa:<name> dput target.
            let upload_target = ppa.map(|p| plan::ppa_target(&p)).or(upload_target);
            let chroot_refresh = if refresh_chroot {
                ChrootRefresh::Force
            } else if no_refresh_chroot {
                ChrootRefresh::Never
            } else {
                ChrootRefresh::Auto
            };
            let opts = Options {
                branches,
                stages,
                nowait,
                upload_target,
                debusine,
                debusine_project,
                source,
                remote,
                chroot_refresh,
                assume_yes: yes,
                include_eol,
                urgency,
                skip_new_check,
                with_binaries,
            };
            rebuild::run(&ui, &repo, &opts)
        }
        Command::Clone {
            url,
            dir,
            upstream_version,
            debian_branch,
            upstream_remote,
            from_upstream_packaging,
            fresh,
            salsa,
            wrap_and_sort,
            mr,
            mrconfig,
            dry_run,
            explain,
            quiet,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet,
            };
            let packaging = match (from_upstream_packaging, fresh) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            };
            upstream::clone(
                &ui,
                &CloneOptions {
                    url,
                    dir,
                    upstream_version,
                    debian_branch,
                    upstream_remote,
                    packaging,
                    salsa,
                    wrap_and_sort,
                    mr,
                    mrconfig,
                },
            )
        }
        Command::Update {
            branch,
            repo,
            stage,
            build_suite,
            remote,
            upstream_remote,
            upstream_version,
            nowait,
            yes,
            refresh_chroot,
            no_refresh_chroot,
            urgency,
            upload_target,
            debusine,
            debusine_project,
            delayed,
            no_sponsor,
            skip_new_check,
            sponsor,
            with_binaries,
            dry_run,
            explain,
            quiet,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet,
            };
            let stages = rebuild::parse_update_stages(&stage)?;
            let chroot_refresh = if refresh_chroot {
                ChrootRefresh::Force
            } else if no_refresh_chroot {
                ChrootRefresh::Never
            } else {
                ChrootRefresh::Auto
            };
            let opts = UpdateOptions {
                branch,
                stages,
                build_suite,
                remote,
                upstream_remote,
                upstream_version,
                nowait,
                upload_target,
                debusine,
                debusine_project,
                chroot_refresh,
                urgency,
                assume_yes: yes,
                skip_new_check,
                with_binaries,
                delayed,
                sponsor: match (sponsor, no_sponsor) {
                    (true, _) => Some(true),
                    (_, true) => Some(false),
                    _ => None,
                },
            };
            rebuild::update(&ui, &repo, &opts)
        }
        Command::WatchCi {
            branch,
            repo,
            dry_run,
            explain,
            yes,
        } => {
            let ui = Ui {
                explain,
                dry_run,
                quiet: false,
            };
            rebuild::watch_ci(&ui, &repo, branch, yes)
        }
    }
}

#[cfg(test)]
mod tests {
    /// The committed man page is generated from this CLI; see
    /// sandogasa_cli::man and scripts/gen-man.sh.
    #[test]
    fn man_page_matches_cli() {
        sandogasa_cli::man::check::<super::Cli>(
            concat!(env!("CARGO_MANIFEST_DIR"), "/man/dbranch.1"),
            env!("CARGO_PKG_VERSION"),
        );
    }
}
