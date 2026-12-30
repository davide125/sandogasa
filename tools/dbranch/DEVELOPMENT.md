<!-- SPDX-License-Identifier: Apache-2.0 OR MIT -->

# dbranch — development notes

Maintainer-facing notes: the external-tool landmines we hit and the
design decisions behind the code. User docs are in `README.md`; the
`--explain`/`--dry-run` contract and coding rules are in `CLAUDE.md`.

## External-tool quirks

`dbranch` shells out to a lot of Debian/Ubuntu tooling. Several tools do
**not** behave as you'd assume — verify before trusting.

### Availability probes (`git::ensure_tools` → `sandogasa_cli::require_tools`)

Each tool is `(exe, install-hint, Option<probe-arg>)`: `Some(arg)` runs
`exe arg` and requires exit 0; `None` is a bare `$PATH` check. Not every
tool answers `--version`/`--help` with exit 0:

| tool | probe | why |
| --- | --- | --- |
| `git`, `gbp`, `debuild`, `lintian`, `glab` | `--version` | fine |
| `pbuilder-dist` | `--help` | `--version` exits 1 |
| `dh` | `None` (PATH only) | `--version` *and* `--help` exit non-zero |
| `dput` | `None` (PATH only) | `--version` support varies (dput vs dput-ng) |
| `debsign` | `None` (PATH only) | only checked for a binary-including upload |
| `rmadison` | `tool_exists` | missing means the NEW check is skipped with a note, not a failure |
| `ubuntu-distro-info` | n/a | called directly; errors with an install hint |
| `debian-distro-info` | n/a | `--series=<c> -r` → Debian major; for `debian/` targets only |

### pbuilder-dist + sudo under `--quiet`

`pbuilder-dist` (the `build` stage) runs `sudo` to manage/enter the
chroot. `--quiet` captures the command's I/O via `Command::output()`
(null stdin), so a `sudo` password prompt can't be answered and the
build hangs/fails. Document it (README): `--stage build --quiet` needs
passwordless `sudo` for `pbuilder-dist`, or a pre-authenticated `sudo`
timestamp in the same session.

### glab (CI watch + auth)

- **`glab ci status` is interactive** and `--live` needs a TTY (it
  degrades to a single snapshot otherwise, and pipes a `Choose an
  action` menu that blocks). So we **poll `glab ci list --sha <commit>
  -F json`** instead — targeting the exact pushed commit dodges the
  post-push race (where the branch's latest pipeline is still the
  previous commit's). Per-job progress polls `glab api
  projects/:id/pipelines/<id>/jobs`. glab is spawned with stdin on
  `/dev/null` as a backstop against prompts.
- **A job's `failure_reason` decides whether it is offered for a
  retry, and for a `script_failure` its log does** (#387, #392): the
  reasons that name the infrastructure (`plan::is_infrastructure_failure`)
  are offered, `job_execution_timeout` never is, since a hanging test
  causes it too. On salsa, a runner that cannot pull its image (the
  registry answering 503) reports `runner_system_failure`. A step of the
  script that salsa or the network failed (salsa-ci's `gbp pull` cut off
  with a 504) is a `script_failure`, so before an offer the watch reads
  each counted script failure's log (`plan::infrastructure_log_line`),
  at most four requests at once and each job once. Only the output of
  the command the script stopped at counts, and only when all of that
  command fetches (`gbp pull`, `git fetch`, `apt-get update`, …): a
  package's tests run with no network and can print the same errors,
  and apt goes on after a `W: Failed to fetch`. The command is the last
  one GitLab echoes in its command color (`ESC[32;1m$ …ESC[0;m`), over
  all its lines, so a test printing `$ git fetch` is not one, and a log
  with no such color matches nothing. Each trace line is split at `\r`,
  where GitLab joins a section marker to the text after it. Each pattern is git's, curl's or apt's message
  for a server error or an unreachable host, or salsa's busy page,
  taken from a real log where there is one
  (`tests/data/salsa-gbp-pull-504.log`, tokens redacted); a log that
  can't be read leaves the job a script failure. Jobs are tracked by
  id, since a retried job gets a new one, and retries are counted by
  name. Carrying on without CI is a
  safety prompt (`confirm_default_no`), offered only when every
  counted failure is the infrastructure's.
- **When the GitLab API fails with a temporary error, the watch waits
  a minute** (`API_BACKOFF`, as salsa's busy page asks) before asking
  again; any other error (401, 404) ends it at once
  (`is_transient_api_error`). A retry refused that way ends the round:
  the jobs agreed to but not sent go out without asking again, once the
  wait has passed and the pipeline has finished, so a busy server is not
  sent more while it still runs other jobs. Five refusals in a row give
  them up. The watch's tests set `DBRANCH_TEST_NO_BACKOFF` to skip the
  wait; nothing else reads it.
- **glab guesses the project from the remotes, and guesses `origin`.**
  With an `origin` (team project) and a `fork` remote, `glab api
  projects/:id` and a bare `glab ci list` resolve to `origin` — the
  project the rebuilder often cannot configure. So every glab call takes
  the branch's remote explicitly: `glab ci … -R <remote url>` (glab
  accepts a git URL) and `glab api --hostname <host>
  projects/<group%2Frepo>` (`glab api` has no `-R`; the project path is
  parsed from the remote URL by `plan::GitLabProject`). The remote itself
  comes from `resolve_remote`, see the design decisions.
- **`glab auth status` misreports** on older glab (1.53 flags a valid
  token as "Invalid token provided"). Auth is also **per host** (token
  stored per host in glab's config). We capture its output and only
  surface it on failure, and scope the precheck to the repo's host.

### gbp

- **`gbp dch` refuses unless you're on gbp.conf's `debian-branch`**
  ("you are not on branch '<x>'"). So the merge stage sets gbp.conf's
  `debian-branch` to the PPA branch itself (via `adjust_branch_packaging`)
  **before** `gbp dch`, for existing branches too — not just new ones.
  We pass `--spawn-editor=never` and normalize the generated stanza
  deterministically afterward (don't depend on gbp's exact output).
- **No `debian/gbp.conf` at all? Create one on the rebuild branch.** When
  the rebuilder isn't the maintainer, the Debian branch is often kept
  clean (no `debian/gbp.conf`) so it can be contributed upstream. With no
  gbp.conf, `gbp dch` defaults `debian-branch` to the Debian branch and
  refuses on the PPA branch. `adjust_branch_packaging` now *creates* a
  minimal `debian/gbp.conf` (`debian-branch` = this branch, `debian-tag` =
  the branch-namespace format) when absent, committed on the rebuild
  branch only — the Debian branch stays clean. Kept minimal on purpose:
  plumbing keys (`upstream-branch`, `pristine-tar`) are left to gbp's
  defaults / `~/.gbp.conf`, not guessed. A brand-new file needs
  `git add` before `git commit <file>` sees it, so the create path stages
  first and shows the staged diff (`explain_diff_cached`).
- **`gbp dch`'s body is discarded, not used.** After a merge it lists
  the *entire merged Debian delta* (every commit), and `--since` can't
  cleanly scope to "PPA-side changes since the last rebuild" (it either
  includes the delta or accumulates old rebuild commits). So
  `normalize_top_stanza` **synthesizes** the body: `* Rebuild for
  <codename>` plus, when `adjust_branch_packaging` touched packaging
  files this run, a `* Create <files> for <codename>` line for files
  created from scratch and/or a `* Adjust <files> for <codename>` line
  for files edited (matching the per-file commit messages). Discarding
  gbp's body also drops any `UNRELEASED` it added.
- **`gbp dch --bpo` quirks (backports targets):** it puts a trailing
  period on its generated `Rebuild for <dist>.` line, and its body
  content depends on what commits exist since the branch point (a
  gbp.conf commit shows up as a bullet; with *no* commits it may leave
  an `UNRELEASED` distribution instead). All of that is provisional —
  normalization synthesizes the clean period-less entry regardless. A
  backports branch's gbp.conf only needs `debian-branch` (it lives in
  the `debian/` namespace, so gbp's default `debian/%(version)s` tag is
  already correct — don't set `debian-tag`).
- **`gbp import-orig` prompts for the upstream version** when it can't
  be sure of it (e.g. a `0~`-mangled date version like `0~20260612`,
  where the upstream tag is the bare date) — `What is the upstream
  version? [<guess>]`. `dbranch` runs gbp with a **null stdin** (via
  `Command::output()`), so that prompt hits `EOFError` and aborts the
  whole import. The fix is **`--no-interactive`**: gbp then uses its own
  guessed version (from the uscan tarball name, which is correct) without
  asking. Same flag also stops it prompting for the package name.
- **`gbp import-orig` refuses to re-import** an already-imported
  upstream: with `--no-interactive` it reaches the tag check and aborts
  with `Upstream tag 'upstream/<v>' already exists`.
  `plan::import_already_done` matches that message specifically — **not**
  bare `already exists`, because a failed download also reports `Failed
  to download …: … already exists`, which is a real error we must not
  paper over. The `update` flow self-heals the tag case: it captures
  import-orig's output and, if `plan::import_already_done` matches the
  `already imported` phrase, treats the refusal as success and falls
  through to `gbp dch` — so a run that imported the upstream but died
  before writing the changelog (e.g. a bad `gbp dch` that got reverted)
  recovers on a plain re-run instead of dead-ending. The phrase match is
  the version-dependent bit; it's a deliberate exception to the
  "normalize, don't parse output" rule because gbp offers no
  machine-readable signal, and any other failure still propagates.
- **`gbp tag` refuses a dirty tree**, and `debuild -S` leaves a
  generated `debian/files`, so the `tag` stage removes it first. It
  runs `dh clean` only when the tree holds something else.
- **The tag stage ends with a push of the release**, because the push
  stage only sends the branch it built: the Debian tag, the upstream
  tag, `upstream` and `pristine-tar` stayed local until someone pushed
  them by hand, and a later contributor found them missing (#379).
  It pushes what `gbp push` (0.9.43, `gbp/scripts/push.py`) would: the
  Debian tag and branch, the upstream tag and the upstream branch up
  to it, and `pristine-tar` when gbp.conf turns it on.
- **The push is one `git push` the stage composes, not `gbp push`**,
  which pushes each ref on its own (`do_push`) and exits 1 on the
  first refusal, and refuses for cases the stage has to handle:
  - it resolves the upstream branch and tag before pushing anything,
    so either one missing locally, as after a plain `git clone`, stops
    the whole push (`get_push_src`);
  - it pushes each branch up to its tag, a rewind git refuses once
    the remote's branch is past it: someone pushed on top of the
    Debian branch, or the remote's upstream branch belongs to a later
    release (a backport, or upstream's own mainline);
  - it leaves out a `pristine-tar` commit the remote already has only
    when pushing to the remote the Debian branch tracks, and otherwise
    pushes it again, a rewind once the remote's has later entries.
  So `release_refspecs` pushes a branch only when the remote lacks it
  or has an ancestor of the commit pushed, and always the tags: git
  leaves a tag the remote has alone and refuses one of that name on
  another commit. The upstream branch goes up to the upstream tag
  (`<tag>^{commit}:refs/heads/<branch>`), as gbp pushes it.
  In a repository packaged from upstream's git there may be no
  upstream branch at all, only upstream's tags, so a missing one is
  left out without a warning there; elsewhere it is a warning, since
  the next import needs it.
- **The tag stage brings the release's branches in first, with git
  rather than `gbp pull --track-missing`.** After
  `git fetch --tags <remote>`, it stops if `<remote>`'s Debian branch
  has commits HEAD lacks, then tracks the upstream branch and
  `pristine-tar` (when gbp.conf turns it on) where only the remote has
  them, fast-forwards them where behind, and stops where they have
  diverged. What is still missing is left out of the push, with a
  warning. `gbp pull` (0.9.43, `gbp/scripts/pull.py`) did not fit
  three ways:
  - `--track-missing` fetches from the current branch's tracking
    remote, or `origin`, whatever remote it is given;
  - it fast-forwards the checked-out Debian branch by merging, so a
    push landing between a check and the pull would move HEAD off the
    commit built and uploaded, and `gbp tag` would tag that;
  - a branch that is not a fast-forward is skipped with a warning and
    exit status 2, without naming the remedy.
- **A remote Debian branch ahead of the local one stops a run that
  tags, before its first stage when it imports, merges, builds or
  uploads, and again before tagging.** Work done on a branch behind
  its remote has to be redone on top of it, and after an upload the
  remedy, merging the remote's commits, would leave the tag off the
  uploaded commit. The one exception is the tag stage's own check on a
  rerun, the Debian tag on the branch's tip already: the remote holding
  that commit and more means someone pushed on top of the release, and
  the stage pushes what the remote still lacks. The check before a
  run's first stage allows no exception, since before an import or a
  merge the tip still carries the previous release's tag.
- **`fixup` and an importing `update` catch the Debian branch up with
  its remote before anything else** (`catch_up`, #406). `fixup` goes by
  the top changelog entry, so on a branch that is behind it checked an
  old release, found it complete and said nothing (libkdumpfile
  0.5.6-1). It also commits to the branch (`salsa-ci.yml`), which would
  make the two diverge. `update` also makes the offer in a run with
  `source` and `tag`. One that uploads an earlier source package still
  stops: fast-forwarded, the tag would go on commits the package was not
  built from. The branch is compared with the remote it tracks, not a
  `pushRemote` such as a fork, which a run that tags checks as well.
  Later steps are told which remote was fetched and don't fetch it
  again; only the tag stage does, for anything pushed meanwhile.
- **`fixup` takes a branch named after a release for a rebuild branch
  even when its gbp.conf names it as `debian-branch`**, since `fixup`
  and the merge stage write that themselves (#439). Any other branch is
  the Debian one when its own gbp.conf says so, whichever branch is
  checked out. Where the name doesn't settle it, the gbp.conf checked
  out decides (`is_debian_branch`): `debian/trixie` can be a maintainer's
  branch for a stable release, and `ubuntu/devel` Ubuntu's own. So can
  one named just `trixie`, which is the Debian branch if its own gbp.conf
  names it as `debian-branch` and lacks the PPA tag format `dbranch`
  writes (#444).
- **`fixup` restores a missing upstream import from the commit the
  Debian branch merged, not by importing the tarball again**, so the
  restored tag points at the commit already in the Debian branch's
  history, and another clone's refs match (#380). `gbp import-orig
  --no-merge` would make a new upstream commit with another hash, which
  the Debian branch never merged; it is the fallback only when no merge
  names the tag. Each recreated ref copies what gbp records:
  - gbp's merge subject finds the commit (`Update upstream source from
    tag '<tag>'`, `merge_upstream` in gbp 0.9.43's
    `scripts/import_orig.py`, or git's own `Merge tag '<tag>' into
    <branch>` for a merge done by hand or by gbp's `merge-mode =
    merge`, which is plain `git merge`; git leaves out ` into
    <branch>` for the branches `merge.suppressDest` names, by default
    `master`), and its second parent is the upstream commit;
  - the commit's tree is checked against the archive's tarball the way
    gbp builds it (`commit_dir`: unpack, strip a single top directory,
    `git add -A -f .` into a scratch `GIT_INDEX_FILE`), so files a
    tarball's own `.gitignore` names still count;
  - the tag gets gbp's `Upstream version %(version)s` message, gbp's
    `sign-tags`, and the upstream commit's committer date, which gbp's
    tag shares since both are made in the same second; the identity
    stays git's own, as gbp's does;
  - the `pristine-tar` commit gets the same date, and its delta is made
    from the archive's tarball, the bytes the pool holds; checked on
    archlinux-keyring 0~20260909, whose regenerated tarball has the
    pool's sha256;
  - the fallback needs an upstream branch: gbp import-orig refuses a
    repository with commits and none (`no_upstream_branch_msg`, before
    `--create-missing-branches` is read), so `fixup` stops and names
    the remedy instead of running it;
  - the remote is looked at only when something is missing here, so a
    `fixup` run for another reason works offline; when it is needed and
    can't be picked, `fixup` stops rather than make refs the remote may
    already hold with other hashes, which the tag stage's push would
    then be refused;
  - `update`'s import stage runs the same restore first, asking
    (`RestoreFor::Update`), since `gbp import-orig` builds the new
    upstream commit on the upstream branch as it is (#384). Its tag
    stage pushes only the new release's tags, so the restored one is
    printed as a `git push` rather than added to that push, which
    stays what a release consists of;
  - `update` prints that `git push` when it ends, also after a failure,
    from what `git ls-remote` says the packaging remote has (#445).
    Working it out beforehand went wrong twice: what gets pushed, and
    where, depends on the stages, `--remote`, a `pushRemote`, whether
    the import wrote an NMU entry, and where the run stops. `fixup`
    pushes nothing, so it names the tag stage right away.
- **"Up to date" from uscan is told apart by the tags** (#386).
  `gbp import-orig --uscan` exits with `ExitCodes.uscan_up_to_date`
  (4, gbp 0.9.43, import-orig only) when uscan finds nothing newer than
  the top changelog version, which an earlier `--stage import` run has
  already moved to the new upstream. That version's upstream tag with
  no Debian tag is that earlier import, so the stage goes on without
  `gbp dch`, which would add a second entry; a Debian tag means there
  is nothing to update. The exit status, not gbp's log line, is what is
  matched.
- **An import linked to upstream's git tags fetches them first**
  (#390). With gbp.conf's `upstream-vcs-tag`, `gbp import-orig` fails
  after the download when the new version's tag isn't local. The tag's
  name depends on the version uscan finds, which only the import
  learns, so the import stage fetches the tags of every remote but the
  packaging one (the resolved remote, else the one the branch tracks,
  never a `pushRemote` such as a fork) rather than reacting to gbp's
  error. It does so before the restore of an incomplete import, whose
  `--no-merge` import is linked the same way, and `fixup` does it before
  that import too. A remote that can't be fetched only warns: it need
  not be upstream's, and gbp reports a tag still missing. An empty
  `upstream-vcs-tag =` turns a value from another file off, as in gbp
  (`upstream_vcs_tag_format`).
- **A gbp.conf setting is read as the gbp command `dbranch` stands in
  for would read it** (#381), with `gbpconf::read(repo, "<command>")`.
  It merges every file gbp reads, in gbp's order
  (`/etc/git-buildpackage/gbp.conf`, `~/.gbp.conf`, `.gbp.conf`,
  `debian/gbp.conf`, `.git/gbp.conf`, or those `GBP_CONF_FILES` lists),
  then puts the command's section over `[DEFAULT]`, so a `[tag]` in
  `~/.gbp.conf` wins over a `[DEFAULT]` in `debian/gbp.conf`.
  - Name the command whose work the code does: `import-orig` for an
    import or its restore, `tag` for the Debian tag's name, `push` for
    the refs the tag stage pushes. `pristine-tar` turned on for
    `import-orig` alone is pushed too, unless something turns it off for
    `push`, or the next clone would find the entry missing.
  - `read_on` answers for a branch that isn't checked out, and
    `read_repo` reads the repository's own files alone, whatever
    `GBP_CONF_FILES` lists, for what describes its layout: `upstream-tag` in `~/.gbp.conf` doesn't make
    every package with an `upstream` remote one packaged from git.
  - `parse` is for code that edits `debian/gbp.conf`, which wants what
    that one file says.
  - The ignored test `gbp_config_agrees` compares `read` with the
    installed `gbp config`; run it after a gbp release that changes
    `gbp/config.py`.
- **The tag stage names tags the way gbp does**, to see whether the
  Debian tag already tags HEAD (a rerun after a failed push) and
  whether the upstream tag exists. `gbpconf::version_to_tag` ports
  gbp's `version_to_tag` (0.9.43), DEP-14 sanitizing and the
  `%(hversion)s` and `%(version%A%B)s` forms included, and its tests
  are gbp's doctests. The Debian tag's format is `gbp tag`'s, which
  made it, even where `[push]` sets another. A tag of the version's name on a commit other than HEAD
  stops the stage, with the remedy, rather than leave it to `gbp tag`.
  So does a `gbp tag` that made another name, rather than push a tag
  that isn't there.
- **An NMU's release, or a sponsored one, is tagged but not pushed**:
  its packaging remote is the maintainer's repository, so the stage
  needs no remote and prints the `git push` command instead. Whether it
  is an NMU is judged
  from the branch being released, guessed from its committed files
  before the import and settled from the work tree after it, as
  `nmu_delay` does. The remote is resolved before any stage either
  way; only a run that looks like an NMU's goes on without one, so an
  NMU that only the import makes one still needs a remote.
- **After an upload, a failed tag stage is a warning, and the run
  fails at the end.** It must not read as a failed upload, which
  invites a second one, nor stop an NMU's follow-up or a bulk
  rebuild's next targets; but a run that left a release untagged or
  unpushed must not exit 0 either, so `build_pipeline` returns the
  failure and `update` and `rebuild` end with an error listing it.
- **Neither the source build nor the tag stage loads `debian/rules`
  on a clean tree.** `debuild -d` skips the build-dependency check but
  not the pre-clean, and `debian/rules clean` fails on a host without
  what the rules load: python-json-pointer (OpenStack team) includes
  openstack-pkg-tools' `pkgos.make` and uses `dh --with sphinxdoc`.
  The binary build runs in a chroot, so the host should need neither.
  `git::pristine` decides: nothing modified, staged, untracked or
  ignored besides `debian/files`, which is all a pre-clean of such a
  tree would have removed. Ignored files count, because `.gitignore`
  hides exactly the build products a clean removes. Anything else
  keeps the old commands (the clean, `dh clean`). A failed source
  build then says why the clean ran, and a failed `dh clean` says how
  to clean by hand. `dbranch` does not run `git clean` itself: deleting
  untracked files is the user's call.
- The codename is taken from the **branch name** (`codename_from_branch`),
  not gbp.conf's `debian-branch` — an unadjusted branch may still point
  that at the Debian branch.

### gbp reads `upstream-branch` even when dbranch never does

The stages `dbranch` runs itself get by on `debian-branch` and
`upstream-tag`, so a `debian/gbp.conf` missing `upstream-branch` looks
fine right up until someone runs `gbp push` by hand and gets
`revision 'refs/heads/upstream' not found`. gbp's default for that key
is a branch literally called `upstream`, which the upstream-git layout
never creates — upstream's history is the mainline the repository was
cloned from.

So `clone` writes the key and `fixup` repairs a repository that
predates it, reading the name from `refs/remotes/upstream/HEAD` rather
than assuming `main` or `master`. Both are deliberately narrow: an
existing value is the packager's, a local `upstream` branch makes
gbp's default correct, and a remote with no recorded HEAD is a
question `dbranch` cannot answer.

Watch out for the related trap in `git::local_branches`: git's
`%(refname:short)` is the shortest *unambiguous* name, so with a
remote called `upstream` a local branch of that name comes back as
`heads/upstream`. Ask for `%(refname)` and strip the prefix.

### dput over sftp (paramiko)

dput-ng's sftp uploader uses paramiko, which **reads**
`~/.ssh/known_hosts` but its trust prompt does **not save** accepted
keys — so it re-prompts every run — and it **ignores** ssh_config's
`StrictHostKeyChecking` (so `accept-new` won't help). Fix: seed the key
once with `ssh-keyscan <host> >> ~/.ssh/known_hosts`. Under `--quiet`
the captured dput has no stdin, so an un-seeded host fails the stage
(rather than hanging). `dbranch` does not auto-accept host keys.

### dput to unstable needs a Debian host

`update`'s upload stage `dput`s to the Debian archive's default target
(unstable). This works **only on a Debian host** — Ubuntu's `dput` does
not understand the `unstable`/Debian-archive target — so the upload
stage must be run from a Debian environment (import/build/lint are fine
on Ubuntu). The host check (`host::is_debian`) gates the whole proposed-update flow
(see the rebuild target-type note above) and, for `update`, the
default-target upload: `update` hard-fails early on a non-Debian host
when the `upload` stage is selected with no `--upload-target`.
`import`/`build`/`lint` run fine on Ubuntu (only the upload is gated,
unlike proposed-updates where the whole flow is), an explicit
`--upload-target` is exempt, and a `--dry-run` is exempt.

### Launchpad / EOL

Launchpad rejects uploads to an **EOL series' PPA**, so bulk
`--include-eol` is local-only and is rejected together with the
`upload` stage.

### Launchpad PPA pre-flight (upload safety)

Before a PPA upload, `ppa_preflight` queries the Launchpad API via
`curl -sfG …getPublishedSources&source_name=<pkg>&exact_match=true` and
reads `total_size` (`plan::published_source_count`). `> 0` → already in
the PPA, proceed; `0` → not there yet; a non-zero curl exit / unparseable
body (a typo'd PPA name 404s, and `-f` makes that a clean failure) →
can't verify. The last two confirm before uploading (`confirm_default_no`)
— catching a wrong `--ppa`, SSH-known-hosts style; a real first upload is
confirmed once. Only `ppa:` targets are checked (`plan::ppa_owner_name`
returns `None` for a dput host or the default target). The prompt is
interactive-only: `--yes`/non-tty warns and proceeds, `--dry-run` narrates
the `curl`. A missing `curl` (`tool_exists`) skips the check rather than
blocking — it's a safety nicety, not essential to the upload, so it isn't
in `ensure_tools`.

### `source` is a stage of its own (`debuild -S` vs pbuilder)

`source` (`debuild -S`) and `build` (`pbuilder-dist`) are separate
stages, like `fedpkg srpm` against `fedpkg mockbuild`. They produce and
consume different things: `build` scratch-builds the `.dsc`, `upload`
dputs the `.changes`, and the source package can need rebuilding —
because the tree moved on, or because the destination needs the orig
tarball — without the chroot build being redone. Keep the source build
out of `build_stage`; `all` runs both, so the everyday path is
unchanged.

### `debuild` runs lintian, then ignores its verdict

`debuild -S` lints the `_source.changes` it has just built and prints
the tags — and exits 0 whatever lintian found. An error-level source
tag therefore scrolls past in the middle of the source stage's output
and fails nothing, which is how fnlfmt reached Salsa CI with
`E: debian-watch-file-pubkey-file-is-missing`: the tag was in
`fnlfmt_0.4.0-1_source.build` all along, and every local stage passed.

So the `lint` stage lints the **source package as well as the
`.deb`s**, and propagates lintian's exit status for both. It takes the
`.dsc` rather than the `.changes` so the two kinds of target can go
into one invocation; lintian unpacks the source from the parent
directory, where the `.orig.tar` sits beside it. Do not go back to
trusting `debuild`'s pass — it is advisory output, not a gate, and
Salsa CI's lintian job runs `--fail-on error`.

### What the source stage puts in the `.changes` (`-sa` / `-si`)

`-si`/`-sa`/`-sd` are **`dpkg-genchanges`** options and decide what the
`.changes` *offers for upload*. They do not touch the `.dsc`, which
references the orig tarball either way, so they never affect the local
pbuilder build. Read them from `dpkg-genchanges(1)`, not
`dpkg-buildpackage(1)`: the current rule for `-si` is "include the orig
if the upstream version differs from the **previous changelog
entry's**", not the older "Debian revision is 0 or 1" wording.

`orig_required` decides, and the question is **whether the destination
is backed by the Debian archive's pool** — not which suite it is:

- dak resolves a file the `.dsc` names but the `.changes` doesn't offer
  by looking it up **pool-wide** (`_add_dsc_files` → `get_file` by
  filename, then `_copy_file` into the target archive/component). An
  upload whose orig is already in the archive with a matching checksum
  is accepted without it.
- Unstable, proposed-updates **and backports** are all that one pool.
  Backports has been in the main archive, going through the regular
  upload queue with packages in the regular pool, since
  wheezy-backports in 2013 — the separate backports archive and its
  special dput host are long gone. All three get `-si`.
- Anywhere with no such pool to fall back on gets `-sa`: a PPA,
  mentors, a Debusine personal repository. A PPA is the sharp case —
  the rebuild version reuses the upstream version, so `-si` omits the
  tarball and Launchpad rejects an upload for a file it can't find.
- A **security** upload is the same rule, not an exception to it: the
  developer's reference says to build `-sa` because security.debian.org
  is its own archive, so it isn't that pool either. Reaching it via
  `--upload-target` lands in the `-sa` arm on its own.

Do **not** "play it safe" by forcing `-sa` everywhere: an orig that
doesn't match the archive's byte for byte is itself a reject, so
including a locally regenerated tarball where the archive already has
one adds a failure mode rather than removing one.

Watch the reasoning, not just the conclusion, if this is revisited:
"backports needs `-sa`" is widespread advice that was true before 2013
and is repeated in plenty of still-published guides.

**Confirmed against real archives**, both on 2026-08-13: a `-2`
revision uploaded to unstable with no `.orig.tar` line in its
`.changes` was accepted by ftp-master, so dak does resolve the tarball
from the pool as the `-si` arm assumes; and a `resolute` PPA rebuild
built `-sa` was accepted by Launchpad, exercising the `-sa` arm and the
source/`ensure_source`/upload flow end to end. What that establishes is
that what `dbranch` sends is accepted — not that `-si` would be refused
by a PPA, which is the claim the `-sa` arm rests on and which nothing
here tests.

**Debusine confirmed on 2026-09-18:** opentmux 0.1-3 built `-sa` was
accepted by debusine.debian.net (artifact 4770413), its
`debian_pipeline` workflow built, tested and signed it, and the package
was published to the `sid-opentmux` suite — so the `-sa` arm holds
there too. **Mentors is still reasoned only:** its docs do not mention
`-sa` or the orig tarball — the `-sa` follows from the repository having
no Debian pool to resolve against, so a sponsor `dget`ing the `.dsc`
would find a file that isn't there. Confirm against a real upload
before treating it as settled.

Both flags are passed explicitly rather than letting `-si` be implicit,
so the narrated command records what the run decided — the tool teaches
the command, and an invisible default teaches nothing.

### The source package a stage is about to consume (`ensure_source`)

Stages are independently selectable, so `--stage build` or `--stage
upload` can find a source package built from a tree that has since
moved on — or none at all. `source_state` classifies what is on disk
before either stage spends anything on it, and `ensure_source` offers
the source stage as the fix. Rules for anything touching this:

- Compare mtime against the **committer** date (`git log -1
  --format=%ct`, `git::commit_time`), not the author date: the question
  is when this tree state came into being, and an amend or a rebase
  makes the author date older than the files legitimately are. Strict
  `<`, so a build in the same second as the commit — the normal order —
  never reads as stale.
- Uncertainty must not invent work: an unreadable mtime, an
  unresolvable HEAD, or a `.changes` that can't be read all count as
  `Ready`. `changes_includes_orig` is deliberately loose for the same
  reason — its false positives leave the upload alone.
- Only the `.changes` is stamped for staleness. `debuild -S` writes it
  together with every file it lists, so it stands for all of them;
  don't parse the `Files:` stanza to check each one's mtime.
- **Missing and stale are different questions.** Stale (or orig-less)
  is a refresh: default yes, and declining or running non-interactively
  carries on with what is there. Missing is a sequencing mistake:
  default **no**, and a non-interactive run *fails*, naming the stage
  to run. An automated workflow that reaches `upload` without a source
  package has its stages in the wrong order, and quietly building one
  hides that; `--yes` is still an explicit yes to both.
- Skip the check entirely when the source stage ran in the same
  invocation — the artifact is fresh by construction.

### An upload that leaves the orig out uses the archive's orig

libdeflate 1.25-1.1 was rejected on 2026-12-03: its `.dsc` named
`libdeflate_1.25.orig.tar.gz`, from the Salsa repository's
pristine-tar, and the archive has `libdeflate_1.25.orig.tar.xz`. With
`-si` and an unchanged upstream version the upload left the orig out,
and dak finds such a file in the pool by name only (dak at d46c9a48:
`_check_hashes` in `daklib/checks.py` rejects a missing file, and
`daklib/archive.py` rejects a pool name with other bytes). So the
`source` stage of a run that uploads to the archive compares the orig
it would use with the archive's (`crate::archiveorig`):

- **Only the archive's files, alone, will do.** The comparison covers
  every orig file the `.dsc` lists: the tarball, component tarballs
  (`.orig-<comp>.tar.*`) and `.asc` signatures. Another name, the same
  name with other bytes, a second orig beside the right one (which
  leaves dpkg-source to choose) or a stale signature all count as a
  mismatch.
- **The archive's orig replaces ours, not `-sa`.** dak seems to accept
  a second orig under another name (no check against it was found), so
  including ours would leave the pool with two tarballs for one
  upstream version. Every download goes to `<name>.dbranch-download`
  and is checked against the `.dsc`'s SHA-256 before anything of ours
  moves; a failure removes the downloads and leaves our files as they
  were. Only then are ours moved aside, not deleted, to a name no
  earlier run used (`.dbranch-replaced`, then `.1` and on), and the
  downloads take the real names.
- **Every archive version with this upstream counts.** dak only refuses
  one name with two contents, so two revisions of one upstream version
  (oldstable's 1.0-1, unstable's 1.0-2) can list differently compressed
  origs. A local set matching any of them is fine; otherwise the newest
  version's is used.
- **Built in one run, uploaded in another**: a run with `upload` but
  not `source` reads the `.dsc` already built and, when it names other
  orig files than the archive's, puts the local orig right and rebuilds
  the source package before the `build` stage, so the chroot builds
  what is uploaded. A binary-including upload whose source package was
  rebuilt that way needs its binaries built again, and stops to say
  so when `build` isn't in the run.
- **A swapped tarball can disagree with the tree**: when the archive's
  tarball has other contents than the tree's upstream (a release
  tarball with generated files, another repack), dpkg-source reports
  upstream changes; that failure says the orig was just replaced.
- **Read from the pool directly.** `rmadison -a source` gives the
  archive's version and area, and the `.dsc` and the orig come from
  `deb.debian.org`'s pool by `curl`, so no `deb-src` line is needed. A
  check that can't run (no rmadison or curl, the archive unreachable)
  is a warning, and the build goes on as before.
- **Not for a new upstream version**: when the archive has no source
  for it, the orig ships with the upload anyway.

### Uploads that go through NEW include binaries

dak holds an upload for ftp-master review when it brings a source
package or a binary package name the archive doesn't have, and such an
upload can't be source-only (Developer's Reference, "Source and binary
uploads"; wiki.debian.org/SourceOnlyUpload, "NEW uploads and uploads
with NEW binary packages currently cannot be source-only"). That holds
in every suite, as dak (ftp-team/dak at d46c9a48) applies it:
`ArchiveUpload::_final_suites` in `daklib/archive.py` calls an upload
NEW when a name has no override in the target suite's override suite,
and `NoSourceOnlyCheck` in `daklib/checks.py` rejects a source-only
upload that is NEW, since Debian's `config/debian/dak.conf` leaves
`Dinstall::AllowSourceOnlyNew` unset (only `linux` is exempt). `update`
and `rebuild`'s archive targets (backports and proposed-updates) decide
before the build, which passes `--debbuildopts -sa` for any
binary-including upload (pbuilder appends it to `DEBBUILDOPTS`, checked
with `--debug-echo`): a new source package needs the orig, and dak
accepts an orig it already holds when the file is the same, so `-sa`
is safe whether or not the check could tell:

- **One `rmadison` query** covers the source and every binary in
  `debian/control`, over the suites whose overrides dak checks the
  upload against, which follow the target rather than the changelog's
  distribution (`newqueue::UNSTABLE_SUITES`, `backports_suites`,
  `proposed_suites`), so a suite alias in the changelog can't turn into
  a suite name `rmadison` doesn't know:
  - `unstable,experimental` for `update`. Experimental counts because
    dak checks an experimental upload against unstable's overrides;
  - `<codename>-backports` alone for a backport: `docs/release.txt`
    gives the backports suites no override suite, so each has its own,
    and a package's first backport is NEW whatever the release holds;
  - `<codename>,<codename>-proposed-updates` for a proposed-update,
    whose suite uses stable's overrides (`overridesuite = 'stable'` in
    the same file); proposed-updates adds what was accepted since the
    last point release. These uploads also wait in
    `proposed-updates-new` for the stable release managers (Developer's
    Reference, "Special case: uploads to the stable and oldstable
    distributions"), a policy queue that is separate from NEW.

  A name counts as
  known as a source only from a row listing `source`, and as a binary
  only from a row listing another architecture, so a source package
  that used to build differently named binaries still reads its
  same-named binary as new.
- **Only uploads to the archive's own queue are checked**:
  `--upload-target ftp-master`, and dput's default target unless
  `~/.dput.cf` sets a `default_host_main` other than ftp-master (a
  sponsee's is often mentors, and dput-ng reads that file too).
  mentors and Debusine have no NEW, so they get binaries only from
  `--with-binaries`. A PPA refuses them outright: Launchpad builds
  PPA packages itself and accepts source uploads only, so `rebuild`
  rejects `--with-binaries` for a PPA target before any work.
- **An unknown answer never turns into a binary upload**: no
  `rmadison`, a failed query, output with lines that are not archive
  rows, and `--dry-run` all stay source-only with a note naming
  `--with-binaries`. Empty output is not unknown: it is what a name the
  archive never had gets. The dry run keeps the contract that it runs
  nothing, read-only queries included, like the PPA pre-flight, and
  names the `.changes` after the architecture `dbranch` was built for
  rather than asking dpkg.
- **The binaries should be built against the target suite**: a
  `rebuild` builds in its target release's chroot (for a backport, the
  base release with the backports suite enabled; see "A backport
  builds with its backports suite enabled"), and an `update` run that
  uploads builds against unstable, where one that doesn't uses testing
  (`plan::update_build_suite`). A binary-including upload with another
  `--build-suite` gets a warning naming `--build-suite unstable`. An
  experimental upload builds against unstable too: debootstrap has no
  `experimental` script, and `pbuilder-dist` adds no unstable sources to
  one (ubuntu-dev-tools, checked 2026-12-26).
- **`sid` and `unstable` share one chroot.** `pbuilder-dist` keeps a
  base tarball per name, so alternating between them builds in one that
  may be years old. `unstable` is the one used, and `sid` only when
  there is no `unstable` chroot, which saves creating a second.
- **The binaries are never rebuilt unasked.** The upload takes
  pbuilder's `<pkg>_<ver>_<arch>.changes` from the build suite's result
  directory; missing, older than `HEAD`, or without the orig a new
  source needs, it is an error naming `--stage build,upload`, unlike the
  source package, whose rebuild is cheap and offered.
- **The architecture is chosen in one place, `newqueue::binary_changes`**:
  the host's, or else the first by name, as `~/pbuilder` may be synced
  between machines. Lint takes the architecture of the `.changes` it
  returns, so what is linted is what is uploaded.
- **`dbranch check`'s checks run before a NEW upload**
  (`check_before_new`), since a rejection costs another wait in that
  queue. They come after the build and lint and before the push, so
  nothing has left the machine when they find a blocker. Its prompt
  defaults to no and `--yes` doesn't answer it: `--yes` accepts steps
  `dbranch` would take anyway, and this one goes past a problem found.
  `--skip-new-check` is the way around it for a run without a terminal.
  - Other uploads aren't checked: they don't wait for a review, and a
    fix is one more upload.
  - `--with-binaries` when `rmadison` can't answer counts as NEW
    (`Binaries::New`), because the messages say to pass it for such an
    upload.
  - The packages are the ones the `.changes` lists, so what is checked
    is what is sent. `-dbgsym` packages are left out.
- **Since August 2025 nothing follows acceptance for unstable**: dak
  throws away the maintainer-built binaries of a NEW upload targeting
  unstable and the buildds rebuild them, so no source-only upload is
  needed for migration (debian-devel-announce, 2025-08-10, "Throw away
  binaries for uploads to NEW targeting unstable"). Before that, the
  2019 no-maintainer-binaries rule meant a second upload and a version
  bump. The announcement covers unstable only, as does dak's
  `Dinstall::ThrowAwayNewBinarySuites` (the backports suites are listed
  there, commented out): binaries uploaded to experimental, a backports
  suite or proposed-updates stay as built, and the first upload to
  unstable after experimental is source-only, since the names are no
  longer new.

### The host check reads `os-release` under `$SANDOGASA_ETC`

Proposed-updates and backports refuse to run on a host that isn't
Debian (`host::is_debian`), which made their real (not dry) runs
untestable on CI's Ubuntu runners. The check reads
`$SANDOGASA_ETC/os-release` when the variable is set to something, the
variable the workspace already relocates `/etc` with, so a test can
point it at an `os-release` of its own.

- **Duplicated on purpose**: `sandogasa-config`'s `system_root` applies
  the same rule, but calling it would make that crate a runtime
  dependency of `dbranch`, which uses it only in tests, for three lines.
  Both places say so and point at each other; a de-duplication pass
  should leave them be, and a change to the rule goes in both.
- **A test can't mock the function instead**: integration tests run the
  built binary, which has no `cfg(test)` seam, and a unit test would
  need stand-in tools on `PATH` in the test process, which races with
  the other test threads (#316).

### A backport builds with its backports suite enabled

A backport's build stage used to run in the plain base release's
chroot (`pbuilder-dist trixie`), which was enough for a scratch build.
Once a backport new to its suite uploads its binaries (#321), they have
to come from where the backports buildds would build them: the release
with `<codename>-backports` enabled, so a build dependency only
backports carries is found.

- **`pbuilder-dist` takes release names only**: `trixie-backports`
  isn't one, but `--backports` adds `<codename>-backports` to the
  chroot's sources (ubuntu-dev-tools' `pbuilder-dist`, through
  `--othermirror`).
- **The line has to be in the base tarball.** pbuilder writes extra
  sources into the chroot at `create`, and at `update` with
  `--override-config` (which `pbuilder-dist update` always passes); a
  native `build` writes none and runs no `apt-get update` (pbuilder
  0.231.3, `pbuilder-modules`, `extractbuildplace`). So the build suite
  stays `<base>-backports`, and `plan`'s helpers turn it into
  `pbuilder-dist <base> <op> --backports` for create, update and build
  alike (`plan::backports_chroot_base`).
- **Its own `PBUILDFOLDER`**: the base tarball's name comes from the
  release, so `env PBUILDFOLDER=~/pbuilder/backports` keeps it, and the
  results, apart from the plain release's, which a proposed-update
  builds in. `pbuilder-dist` expands the `~` itself, so the narrated
  command works as typed in fish as in bash. The result directory, the
  base tarball's age and the `.deb`s lint and the upload read all go
  through `plan::pbuilder_result_dir` and `pbuilder_base_tgz`, which
  know the folder.
- **A versioned build dependency from backports resolves through
  aptitude**: backports is NotAutomatic, so apt's own resolver would
  keep the release's version, but pbuilder's default resolver,
  `pbuilder-satisfydepends`, is the aptitude one (a link to
  `pbuilder-satisfydepends-aptitude` in pbuilder 0.231.3), whose
  problem resolver also tries versions other than the candidate. A
  `~/.pbuilderrc` that sets `PBUILDERSATISFYDEPENDSCMD` to the apt
  resolver loses this.
- **Only Debian backports reach it**: a Debian backport is the only
  target whose codename ends in `-backports`, and `pbuilder-dist` adds
  the backports line only for Debian releases.
- **Debusine still gets the base release** (`debusine_suite_for`):
  backports publish under the release's suite there.

### A backport's `.changes` lists the changes since the archive's version

The backports team recommends that a backport's `.changes` carry every
changelog entry "since the last version on debian-backports or since
stable if it's the first version", with `-v<version>`
(backports-website `Contribute.mdwn` at 295ad2f). Since jessie it is no
longer required ("We drop -v switch hard requirement", in the same
repository's news), but it helps the reviewers, most of all for an
upload held in backports-NEW, which #321 made a binary-including one.

- **The archive's version, as the team words it**: the source's newest
  version in `<base>-backports`, or else in `<base>`
  (`since::since_version`), never the one being uploaded. rmadison
  answers with the suites' aliases (`stable`, `stable-backports`), not
  the codenames asked for, so a row counts as a backport by its
  `-backports` suffix; and it lists every version a suite holds
  (backports keeps earlier ones), sorted by version, oldest first, so
  the newest is the last row (both as the archive answered for `linux`
  on 2026-12-05). It needn't be in `debian/changelog`,
  which a backport branch merges from unstable and so lacks stable's
  `+debNNuM` point updates: dpkg warns about a version it doesn't have
  and uses the newest entry earlier than it
  (`Dpkg::Changelog::_sanitize_range`, dpkg-dev 1.23.12), which spares
  `dbranch` a version comparison.
- **One query per run**, made by `build_pipeline` when a stage builds
  (source or build), and passed to `debuild -S` and, as a second
  `--debbuildopts`, which pbuilder appends to the first, to the chroot
  build.
- **`-v` leaves the orig alone**: dpkg-genchanges decides `-si` from the
  previous changelog entry, parsed again without `since` (dpkg-dev
  1.23.12, `dpkg-genchanges`), so `-v` changes only the `Changes` field.
- **Recommended, so never blocking**: no `rmadison`, one that fails or
  can't start, or a package neither suite has builds without `-v` and
  says so. A dry run shows the query without running it, so its
  commands carry no `-v`, and an upload-only run that has to rebuild a
  missing source package builds it without `-v`.

### Non-maintainer uploads

`update` calls an upload an NMU the way `dch` does: the address that
signs the top changelog entry is in neither `Maintainer` nor
`Uploaders` of the source stanza (a binary stanza's `Maintainer` doesn't
count, and comment lines inside `Uploaders` are skipped). An entry
starting "Team upload." is a team member's, not an NMU, whatever the
two fields say. The Developer's Reference ("When and how to do an NMU") then
expects an NMU version, an entry starting "Non-maintainer upload.", a
delay, and two things on each closed bug: the debdiff, and a note once
the upload is in DELAYED.

- **The version and first line are warnings, not errors**: the
  reference's version rules have exceptions (a new upstream version is
  `-0.1`), so `dbranch` says what it expected and goes on.
- **An NMU never goes out with no delay by accident**: without
  `--delayed`, a terminal run asks, offering the reference's 0, 2, 5 and
  15 days and no delay, and any other run fails naming `--delayed
  <days>` and `--delayed none`. A DELAYED upload can be cancelled; one
  already in the archive can't. `none` is a value of the same flag
  rather than a `--no-delay`, so the two can't contradict each other,
  and 0 stays what dput means by it: the DELAYED queue with no wait,
  which differs from no delay.
- **The recommended delay is offered, not applied** (#325):
  `nmu::suggest_delay` picks a row of the reference's table from what
  `bts.rs` reads of the closed bugs, and the prompt marks it. A
  `--delayed` that differs either way is confirmed. Enter picks the
  longer delay, not always the recommendation: an upload can be
  rescheduled to a shorter queue, but not called back from the archive.
  - Severity, age, tags and reporter come from one `bts status` for all
    the bugs; it has no record of who replied. The logs come from
    `bugreport.cgi?mbox=yes`, all in one `curl`, which prints a marker
    line after each (`-w`) with that transfer's exit code. curl's own
    exit status is the last transfer's, and a log cut short lacks its
    newest messages, so it counts as not read. A mail can forge that
    line, so unless there is one per log, none counts as read.
  - 0 days needs "no maintainer activity" and "no indication that a fix
    is in progress". A log shows neither for certain: a team's members
    aren't in `debian/control`, and maintainers write from other
    addresses (libtool's, on #1118477). So any message in the last 7
    days from someone other than the reporter and the signer rules it
    out, people are matched by name as well as address, and a log that
    can't be read counts as recent activity. So do the archive's mail
    about an upload, and a reply to a merged bug (`mergedwith`) or its
    report, and a closed bug rules 0 days out. What a maintainer sends to
    `control@` alone isn't in the log.
  - Names in a log are whatever a sender put there: `Person`'s
    `Display` drops control characters, so print one only through it.
  - Both queries run under `timeout`: curl's `--max-time` is per log,
    and `bts` has no limit of its own.
- **Settled before the work**: `--delayed` with mentors, a PPA or
  Debusine, which have no DELAYED queue, fails before any stage runs,
  and `--delayed` without the upload stage gets a warning. The NMU
  check and its question come once the entry is written: after the
  import, when that stage runs (a dry run, which writes no entry,
  says it judges the one already there), and otherwise before any
  stage that builds on it.
- **The bug is told by one mail, sent by the person**: the upload's diff
  and the note that it waits in DELAYED go to `<bug>@bugs.debian.org`,
  which reaches the maintainer and the bug log (debbugs
  `html/Developer.html.in`, "Followup messages"), with `Control: tag -1
  + patch pending` in the same mail. `bts tag` alone would not do: a
  `tags` change sent to control@ notifies nobody
  (`html/server-control.html.in`). `update` opens the mail with
  `xdg-email` rather than sending it, so it is read and sent from the
  person's own client, and prints it where there is no desktop session
  or terminal.
  - Each bug gets only what it lacks. The diff counts as sent when the
    entry's signer sent a mail with `nmudiff`'s subject, or a diff named
    for this version, to the bug or one merged with it, after the
    changelog entry was signed: someone else's diff of the same version
    is another change, and so is an earlier try under this version. A closed bug is not told
    of the delay, and its tags are left alone. A bug tagged pending whose
    log can't be read gets a note instead of a second mail.
  - `nmudiff` itself is not run. Without mutt or a working sendmail (as
    in a container) it can only paste the diff into a `mailto:` body,
    where Evolution turns tabs into spaces; `xdg-email --attach` keeps
    the file as it is (checked with Evolution, 2026-12-24). It would also
    be a second mail, and it needs the replaced version's `.dsc` beside
    the repository.
  - That version comes from `debsnap`: the pool drops it soon after the
    NMU is accepted (libdeflate 1.25-1 was a 404 there by 2026-12-24),
    and a `.dsc` of that name beside the repository may be a local build,
    so it is only the fallback for when `debsnap` can't be run or gets no
    answer. A changelog entry the snapshots lack (`debsnap` says "No
    matching versions found"; its exit status 2 also covers failed
    fetches)
    was not accepted, as when an earlier NMU was cancelled, so the entry
    before it is tried. One accepted hours ago can be missing too, which
    makes the diff too long; the mail names the version compared with.
  - When the diff changes `debian/patches/debian-changes`, the package
    keeps its changes in git, and that part is a diff of a diff. It is
    made again with `debdiff --apply-patches --exclude debian-changes`,
    which shows the files themselves and applies to the maintainer's
    repository (checked with devscripts on a toy package, 2026-12-30).
    The package's first such change also adds the patch to
    `debian/patches/series`; that part is dropped, as it would name a
    file that isn't there.
    The sign is the diff, not `single-debian-patch`, which a
    `local-options` file leaves out of the source package. When that
    `debdiff` fails, the first diff is kept.
  - The day comes from the queue's `Delayed-Until`, not the number of
    days, since `notify` may run days after the upload. Once the upload
    has left the queue, a closed bug with the archive's "fixed in <package>
    <version>" mail in its log can still get the diff; any other can't,
    since the upload may just not be listed yet.
  - An NMU that closes no bug gets no mail; `nmudiff` would file a new
    bug for it.
  - `bts reply <bug> , tag + pending` looks like the tool for this and
    isn't, in devscripts 2.26.15: it addresses the reply only to the
    quoted message's author, without the bug's address, and fails
    unless `~/.cache/devscripts/bts` exists and `--cache-mode=mbox` is
    given (see TODO.md).
- **The follow-up is a stage of its own too (`notify`)**, so an upload
  made by hand, or in an earlier run, gets the same bookkeeping, and
  the packager can wait until the upload shows in the DELAYED queue
  before telling the bug. The `upload` stage runs it right after
  uploading, so the usual flow needs no second command.
- **The bug is not mailed before ftp-master lists the upload**: for a
  DELAYED upload, `notify` reads ftp-master's machine-readable deferred
  status (`/deferred/status`, stanzas with `Source`, `Version` and
  `Delayed-Until`) and mails the bug only when
  this version is listed, matching `Version` with or without the epoch
  (the status keeps it, from the `.changes`). It reports `Delayed-Until`
  alone: the status's `Delay-Remaining` keeps the value it had when the
  upload arrived (still `1 days 23:57` for libdeflate 40 minutes later,
  2026-12-01). The merge request note
  doesn't wait on it, and DELAYED/0, processed at the next queue run and
  rarely listed, skips the check. No mail came from ftp-master when libdeflate
  1.25-1.1 entered DELAYED/2 (2026-12-01), so this listing is the
  confirmation there is. Not listed means not yet, or already
  processed (when the upload's `Closes:` has told the bug), and the
  mail is skipped with a note; a fetch that fails leaves the answer
  unknown, so it warns and goes ahead.
- **The merge request note follows from evidence `dbranch` has**: the
  branch it just uploaded from. `glab mr list --source-branch` over each
  GitLab remote's project finds the MR, since GitLab matches the source
  branch across forks; GitHub remotes are skipped. Matching by name
  alone would also find another fork's MR from a branch of the same
  name (`debian/latest`), so only an MR whose head is `HEAD`, the commit
  uploaded, counts; any other is named and left out.
- **Neither step repeats itself**: a bug that has the diff and is tagged
  pending gets no mail, and a merge request whose notes (read through `glab api
  …/merge_requests/<iid>/notes`, which old and new glab both can call)
  include one starting "Uploaded as a non-maintainer upload of <package>
  <version>" gets no second note, so `notify` can be rerun safely. The JSON is read from glab's stdout alone, since
  glab writes notices to stderr. Posting is a forge
  write, so it asks at a terminal (default yes), posts under `--yes`, and
  prints the command otherwise. It posts with `glab mr note create`,
  which glab 1.93.0 added (still marked experimental) while deprecating
  `-m` on the bare `glab mr note`, and falls back to the bare form when
  `glab mr note --help` lists no `create` command, as on Debian's glab
  1.53. Asking `glab mr note create --help` would not tell: an older
  glab reads `create` as a merge request and prints `mr note`'s help. Neither step failing undoes the upload,
  so a failed query, a mail client that won't open, or any error in
  them is a warning, and the run's exit status stays the upload's.
- **The `dcut` commands are printed, never run**: whether to cancel or
  reschedule is settled with the maintainer, days after the run, and
  only the uploader can do it (Developer's Reference, "Using the
  `DELAYED/` queue"). They come with ftp-master's listing, whose
  `Changes-file` is the name `dcut` takes, and always name
  `ftp-master`, with a line saying when it is needed: `notify` may run
  on an Ubuntu host, whose default is Ubuntu's queue. It isn't shown as
  `[ftp-master]`, so the commands can be pasted as they are.
  - `dput` and `dput-ng` each ship a `dcut`, with different arguments:
    `cancel <changes>` and `reschedule <changes> <N>-day` for `dput`,
    `cancel -f <changes>` and `reschedule -f <changes> -d <N>` for
    `dput-ng`. `dbranch` tells them apart by reading the script for
    `dput-ng`'s `import dput.command`.
  - Never run `dcut` to ask which it is: `dput-ng` 1.48's has no
    `--version` of its own, takes it as an upload, says "Uploading
    commands file to ftp.upload.debian.org" and crashes for want of a
    command.

### Sponsored uploads (`sponsor.rs`)

A sponsor uploads what someone else prepared. The entry's signer becomes
the upload's `Changed-By`, who gets the credit and the archive's mail, so
`dbranch` must not write to the entry or the tree (#336).

- **Detected by default, because the mistake is silent.** Without the
  mode, the source stage commits a `debian/salsa-ci.yml` to the sponsee's
  package, and nothing in the result says so.
- **Your addresses are those on your signing key**, since people sign
  entries with several (a Debian one, a personal one) and the key lists
  them; revoked user IDs count. `DEBEMAIL`, `EMAIL` and git's
  `user.email` are asked first, which saves running gpg.
- **With no secret key found, nothing is detected.** An upload can't be
  signed there, and a build machine without keys must not start refusing
  stages. `--sponsor` still works, and fails for the missing key before
  anything is built.
- **devscripts' configuration is read by a shell**, as `debsign` does:
  the files are shell, and the variables in the environment are ignored.
- **`-k` is passed only when nothing is configured there.** `debsign`
  otherwise looks for a key of the `Changed-By`. A key that is configured
  stays out of the printed commands, which are the ones a person types.
- **A stage that could change the packaging is refused, not skipped**: a
  run that quietly left out `copyright` would read as having checked it.
  `push` is refused as it would send the sponsee's branch on.
- **An `UNRELEASED` entry that is only built is not sponsored**: on
  a team's package that is ordinary work on a colleague's entry.
- **The `.changes` is checked before it is uploaded**, for the sponsee's
  `Changed-By` and the sponsor's signature, and its `.dsc` for the
  signature, before a build from it too: ones the sponsee built can lie
  beside the repository, newer than the commit, and `debsign` offers to
  keep the signature a `.dsc` has.
- An NMU stays an NMU: `nmu::detect` compares the entry's signer, the
  sponsee, with the maintainers, whoever uploads it.

### Finding a bug for an NMU (`candidates.rs`)

`find-nmu` makes one request to UDD's bug search
(`https://udd.debian.org/bugs/?format=json`), seen on 2026-12-24:

- UDD ignores a filter or a value it doesn't know, without an error:
  `claimed=bogus` returned the same bugs as no `claimed`, and
  `release=duke_and_sid` slightly more than `forky_and_sid`. So
  whatever the answer shows (tags, `deferred`) is filtered here, which
  also gives the counts, and only the rest in the request.
- `release=<testing>_and_sid` leaves out packages that are only in
  unstable, although such a bug can say `affects_testing: true`
  (antimony, openqa-server). The codename comes from
  `debian-distro-info --testing`.
- Titles are encoded as UTF-8 two or three times (sway's and
  weechat's three); `undo_extra_utf8` undoes it.
- `source` can name several packages, separated by commas.
- `autormtime` is always set; only `autormdate` says that a removal is
  planned. `whykey` is empty unless it is a key package.

A bug's details (`details.rs`) come from these, at most four queries at
a time (`lookup::all`); a bug takes about 5 seconds, five about 8:

- `bts status`, one query for all the bugs, and their logs, five to a
  query, so a slow log only costs those beside it
- `rmadison`, one query for all the source packages
- UDD's maintainer dashboard (`https://udd.debian.org/dmd/?format=json`),
  one query for all of them, for the newer upstream release and the
  removal from testing. `upstream-status.json.cgi` has the former too,
  but ignores a package name: 13 MB, 25 seconds.
- `vcswatch`, one query per package. It compares the repository with the
  archive's newest version, experimental's included, so one at
  unstable's version can be `OLD` (grub2). It answers 404 with a page
  for a package it doesn't have.
- UDD's dashboard can lag behind the archive, so its newer upstream
  release is only used when the version it names as unstable's is.
- `reverse-depends -r sid` (its default is the host's development
  release), two per package: `-b`, whose autopkgtest-only section is
  left out, and `-R` (no Recommends), whose answer includes the
  package's own binary packages
- the package's `.dsc`, for the maintainers and those binary packages.
  Its URL needs `rmadison`'s answer, so this is a second round.

### Debusine uploads (`--debusine`)

Uploading to a [Debusine personal
repository](https://wiki.debian.org/DebusineDebianNet#Repositories) is
still a `dput` upload, steered by two profile overrides:

```
dput -O debusine_workspace=r-<name>-<srcpkg> \
     -O debusine_workflow=publish-to-<suite>-<srcpkg> \
     debusine.debian.net <pkg>_<ver>_source.changes
```

Landmines and decisions:

- **The dput profile ships in `debusine-client`, not dput-ng** —
  `/usr/share/dput-ng/profiles/debusine.debian.net.json` (admin
  overrides live under `/etc/dput.d/`). Without the package, dput
  fails with an unknown-host error. Its defaults target the shared
  `developers` workspace with an `upload-to-{distribution}` workflow
  derived from the `.changes` distribution; the two `-O` overrides
  redirect that at the personal repository. The upload triggers
  workflows through the Debusine API, which needs the token `debusine
  setup` writes to `~/.config/debusine/client/config.ini`.
  `ensure_debusine_ready` pre-flights both files before any expensive
  work.
- **Only dput-ng has `-O`, and debusine-client doesn't pull it in.**
  Classic dput rejects the option once everything is built, so
  `ensure_debusine_ready` looks for `--override` in `dput --help`
  first. Both dputs answer `--help` without reading a package (checked
  with dput 1.2.7 and dput-ng 1.48), and asking for the option rather
  than the package also works with a wrapper on `PATH`.
- **The workspace and its publish workflow have to exist before dput
  names them.** dput's debusine method only triggers a workflow in a
  workspace; it cannot create either, so a first upload to a new
  personal repository failed at the very end of the run, after the
  build. `ensure_debusine_workspace` asks the instance first with
  `curl -w %{http_code}`: the workflow template's page
  (`…/<workspace>/workflow-template/publish-to-<suite>-<project>/`,
  200 = everything dput needs is there), then the workspace's page
  (`https://debusine.debian.net/debian/<workspace>/`); 404 means
  missing, anything else is noted and the upload attempted anyway. The
  two-level check exists because the first live run left a
  half-created repository: **`create-repository` is a workflow, so it
  is asynchronous** — the workspace appears when the work request has
  run — and `archive suite create` issued right after it failed with
  "Workspace not found". `dbranch` now polls the workspace page (5 s, up
  to 3 min) after starting the workflow and before creating the suite,
  and a workspace that exists without its suite gets just the suite
  step. Creation follows the [wiki's
  recipe](https://wiki.debian.org/DebusineDebianNet#Repositories):
  `debusine workflow start --workspace developers --data -
  create-repository` with `suffix: "<name>-<project>"` on stdin (the
  client reads its data from a file or stdin, hence
  `Ui::run_required_with_input`, narrated as `echo '…' | debusine …`),
  then `debusine archive suite create --workspace <ws> --architecture
  all/amd64/arm64 --base-workflow-template upload-to-<dist>
  <suite>-<project>`, which also creates the `publish-to-<suite>-
  <project>` template dput names. `upload-to-unstable` for `sid`, else
  `upload-to-<suite>`. Default yes / `-y` unasked / non-interactive
  fails with the commands as remedy, per the fix-it prompt rules. The
  scope `debian` and the host are the instance's; both are constants
  next to `DEBUSINE_HOST`.
- **The workflow suite is the *base* release**, not the changelog
  distribution: a trixie backport (`~bpo13+1`, distribution
  `trixie-backports`) publishes via `publish-to-trixie-<srcpkg>` — the
  wiki's own example — and the Debian branch (unstable) via
  `publish-to-sid-<srcpkg>`. For rebuild targets this is the same value
  as the pbuilder build suite (`upload_dest_for` reuses
  `build_suite_for`).
- **The workspace/workflow embed a project name — by default the
  source package**, composed at upload time from the changelog
  (`r-<name>-<srcpkg>`); `--debusine` takes only the owner name, so it
  works across packages (and parsing a full workspace string back
  apart would be ambiguous — owner names may contain hyphens, e.g.
  `michel-slm`). `--debusine-project` overrides the project part for a
  shared workspace hosting several packages (Debusine's
  `r-YOURNAME-PROJECTNAME` naming doesn't require one workspace per
  package); it replaces `<srcpkg>` in **both** the workspace and the
  `publish-to-<suite>-*` workflow name.
- **Debian targets only**: debusine.debian.net hosts Debian suites, so
  `--debusine` is rejected for Ubuntu PPA targets and bulk runs (bulk
  selects PPA branches). The Debian-host guards are unchanged —
  debusine-client is a Debian package, and for `update` the `--debusine`
  upload is gated like the default-target upload.

### salsa-ci

salsa-ci builds against **Debian** (`RELEASE`), not Ubuntu (it doesn't
speak Ubuntu), and **defaults to sid** when `RELEASE` is unset — so
every rebuild target type needs a pin. The new-branch adjustment sets
`RELEASE` per type: `"unstable"` plus backports-style relaxations for a
PPA; the codename for a proposed-update; `"<codename>-backports"` for a
backport (an officially supported RELEASE whose image also enables the
backports apt repo) — the latter two with no relaxations. Keys are only
added when absent: a maintainer may pin `RELEASE` to an older Debian
suite for an old Ubuntu LTS (better signal), and that is left untouched.

- **No `variables:` block? Create one.** The current upstream template is
  just an `include:` of `recipes/debian.yml` (a single line — it replaced
  the older two-line `salsa-ci.yml` + `pipeline-jobs.yml` include) with no
  `variables:` block at all. `adjust_salsa_ci` used to bail ("unexpected
  format") in that case; it now appends a fresh `variables:` block instead
  of only extending an existing one.
- **No `salsa-ci.yml` at all? Create one** (`salsaci::new_config`, the
  upstream template plus the preset), mirroring the gbp.conf rule: the
  rebuilder often isn't the maintainer and must not touch the Debian
  branch, and without the file the push stage sits out `CREATE_TIMEOUT`
  waiting for a pipeline that never appears.
- **A Debian branch gets the plain template in the push stage.** The
  rebuild flow creates salsa-ci.yml (with its preset) in the merge
  stage, but `update` has no such stage, so its first push ran no CI —
  the `clone --salsa` project has the CI config path preset, which is
  only half of it. The push stage now creates the bare upstream template
  (an `include:` of `recipes/debian.yml`, no `variables:` — a Debian
  branch wants the default unstable) when the file is missing and
  `target_type` is `None`, then the CI config path check confirms the
  setting. Kept in the push stage, not `clone`: an adopted upstream
  packaging or a freshly written `debian/` is the packager's to review
  first, and the file only matters once something is pushed. The
  alternative of pointing the project at
  `recipes/debian.yml@salsa-ci-team/pipeline` with no file at all was
  considered and dropped: the Salsa CI team recommends against it (CI
  would run on every branch — `upstream`, `pristine-tar` — and nobody
  can see from the repo why), and `dbranch`'s PPA branches need their own
  file anyway.
- **CI needs the tag (or pristine-tar) on the packaging remote.**
  antifennel's first pipeline failed in `build source`: salsa-ci runs
  `gbp export-orig`, which found no `pristine-tar` branch and then
  "0.3.1 is not a valid treeish" — the branch had been pushed, upstream's
  tag had not (`git push -u origin <branch>` pushes no tags, and gbp's
  own manual warns against `--tags`, which would push every upstream tag).
  So for an upstream-git layout the push stage pushes the one tag the
  changelog version names (`plan::upstream_version` → `tag_of_version`,
  explicit `git push <remote> tag <tag>`) and the `pristine-tar` branch
  when it exists, *before* the branch, so the pipeline the branch push
  starts can build the orig. Idempotent: git answers "Everything
  up-to-date" on a re-run.
- **The file alone runs nothing: the project's CI config path must point
  at it.** Salsa has no instance default; a project that never had a
  salsa-ci.yml has `ci_config_path` unset (GitLab then looks for a root
  `.gitlab-ci.yml`), the push starts no pipeline, and fixing the setting
  afterwards needs a re-push. So the push stage checks
  `glab api projects/:id` *before* `git push` whenever the branch has the
  file (`ensure_ci_config_path`) and offers to `PUT ci_config_path`
  (default yes; `-y` unasked; non-interactive warns with the command).
  A path set to something else — e.g. a remote
  `recipes/debian.yml@salsa-ci-team/pipeline` include — is a deliberate,
  **project-wide** maintainer choice (switching it changes what the
  Debian branch runs too), so never override it; report it by branch
  type instead. On a `debian/*` branch the stock pipeline is a fair
  build and only the `RELEASE` pin goes unused: a note. On a PPA branch
  the stock pipeline lacks the backports-style relaxations and will
  likely fail the version-bump and lintian checks: a warning with the
  switch command. Best-effort throughout:
  glab absent, no Maintainer access or a failed query only warn, and the
  watch then ends with its benign "no CI pipeline found".

### ubuntu-distro-info

`--all` lists codenames in release order (oldest first); bulk uses that
to process **newest release first**. `--supported` (includes the devel
release) is the not-EOL set; the complement within `--all` is EOL.

### `dh_make` refuses any `debian/`, however little is in it

`dh_make` stops with "You already have a debian/ subdirectory in the
source tree. dh_make will not try to overwrite anything." and exits 1.
The check is on the *directory*, not its contents, so emptying it is
not enough -- it has to be gone.

That makes it useless for filling gaps in packaging that already
exists, and it also bit the path that creates packaging: `clone`
without upstream packaging writes `debian/gbp.conf`, and then printed
`dh_make -p <name>_<version> --createorig` as the next step. Running
exactly what it printed failed, every time, for as long as the message
existed. The line it prints now moves gbp.conf aside, removes the
directory, runs dh_make and puts gbp.conf back
(`plan::dh_make_shell_line`, pinned by a test).

The lesson is not about dh_make: a next-step message is a command the
user will run, so it is worth running once before printing it.

### A `---` in a commit message is lost on the next `gbp pq import`

`gbp pq export` writes the commit message into the patch header, so a
DEP-3 field in the message becomes a DEP-3 field in the patch. The
reverse is not symmetric. `gbp pq import` applies patches with
`git am`, which ends the message at the first `---`, and everything
below it is dropped.

This bites the obvious thing to do, which is to paste quilt's
`header -e --dep3` template into the commit message: it ends with

    ---
    This patch header follows DEP-3: http://dep.debian.net/deps/dep3/

and that trailer survives one export and is gone after the next
import. Measured on a fixture: export, re-import, and the message
comes back without it. The patch file and the commit then disagree,
and nothing in the symptom points at `git am`.

So the template `dbranch` offers (`plan::dep3_commit_template`) carries
the field lines and not the trailer. It also leaves out `Description:`
and `Author:`, which is a different reason -- not harm, just
duplication, since `gbp pq export` writes `Subject:` and `From:` and
DEP-3 reads those as exactly those two fields. The field lines
themselves are quilt's wording verbatim, so a packager meets the same
text whichever tool wrote the header; the only change is that they are
commented, because a quilt field left unedited stays in the patch as a
placeholder while git drops a commented line.

## Design decisions

### Packaging from upstream's git (`upstream.rs`: `clone`, merge-based `update`)

Some upstreams (antifennel) ask not to be packaged from tarballs — they
publish none of their own, and the forge-generated archives are not
release artifacts — but from something tied to their git tags. That is
gbp's "when upstream uses git, no tarballs" flow: the Debian branch
descends from upstream's release tag, a new release is `git merge
<tag>`, and the orig tarball is *generated* from the tag with
`gbp export-orig --pristine-tar-commit` (recorded on the pristine-tar
branch, so it is reproducible) rather than imported. tuiwidgets on salsa
is the halfway house — tarballs imported with `--upstream-vcs-tag` so
upstream's history is linked — and is what the tarball flow already
handles; this is the full version the debian-mentors regulars
recommended.

- **Detection is the remote plus the tag format.** `upstream::detect`
  wants a remote named `upstream` (or `--upstream-remote`) *and*
  gbp.conf's `upstream-tag`. No such remote → the tarball flow,
  unchanged. Remote but no `upstream-tag` → an error naming the key,
  since the release tags cannot be named. Only a plain `%(version)s`
  placeholder is supported; gbp's character-mangling variants
  (`%(version%~%.)s`) are refused rather than half-parsed.
- **The tag style is detected, not assumed.** antifennel tags `0.3.1`,
  most projects `v0.3.1`; `clone` writes whichever the newest
  version-looking tag uses. Newest is by `git tag --sort=-version:refname`
  (so `v0.10` beats `v0.9`), scoped by the format's glob (`v[0-9]*`).
- **The upstream remote is never a push candidate.** `remote_candidates`
  drops `upstream` (and the detected upstream remote) from the
  all-remotes fallback; a repo with only that remote gets "add the
  packaging remote" instead of a push to upstream.
- **Version comes from the tag**, so the changelog entry is
  `gbp dch -N <version>-1 …` rather than letting dch guess. A tag already
  merged (a re-run after a later failure) is noted and skipped, mirroring
  the tarball flow's `import_already_done`.
- **export-orig runs in the source stage**, not the import stage: it is
  what makes `debuild -S` find `../<pkg>_<v>.orig.tar.*`, and a source
  stage re-run on a fresh clone should regenerate it. gbp is therefore
  required for the source stage in this mode (`ensure_tools`). When the
  orig for that upstream version is already there (a `-2`), the step
  prints a plain "already there; skipped" note and **no command**: gbp
  would only rediscover the file, and a green `$ …` line is `dbranch`'s
  promise that this is what the user would type by hand — a no-op must
  not wear one (`orig_tarball` does the presence check by name, so a
  different upstream version's tarball does not count).
- **Upstream's own packaging branch is a starting point, not a
  remote.** antifennel's author keeps a `debian/latest` in the upstream
  repo (a complete, competent `debian/`, changelog 0.3.1-1, based one
  commit before the 0.3.1 tag). `clone` offers to start from it —
  `git checkout --no-track -b <ours> upstream/debian/latest`, then merge
  the tag — because starting *from* the branch keeps their commits in
  the history, so diverging is ordinary commits and their later changes
  merge or cherry-pick; copying files out of it would lose that. The
  `--no-track` matters: a tracking branch would make `branch_remote`
  answer `upstream` and turn it into the push target. Their gbp.conf is
  completed, not replaced: `debian-branch` set to ours, `upstream-tag`
  and the pristine-tar keys added only when absent (an existing
  `upstream-tag` is theirs to keep, even if it differs from the detected
  style — it is what their flow uses). Non-interactive runs start fresh
  with a warning; `--from-upstream-packaging` / `--fresh` decide unasked.
- **Packaging inside the tag's tree is warned about, not handled.**
  dpkg-source (3.0 quilt) drops the orig tarball's `debian/` at unpack,
  so a build works, but the tree being edited and the tarball shipped
  disagree and the tag's packaging can never be diverged from cleanly.
  The advice to such an upstream is a branch; `dbranch` says so and
  carries on.
- **`--salsa` creates the project through the API, not `glab repo
  create`.** Run inside the clone, `glab repo create` would resolve the
  host from the remotes (git.sr.ht is not GitLab) or fall back to the
  default host, and it adds the remote with glab's own protocol choice.
  Two explicit calls instead: `glab api --hostname salsa.debian.org
  namespaces?search=<ns>` (a substring search — match `full_path`
  exactly) for the id, then `POST projects` with `namespace_id`,
  `visibility=public` and `ci_config_path=debian/salsa-ci.yml` preset,
  so the first push carrying that file already runs a pipeline. `dbranch`
  adds `origin` itself from the reply's `ssh_url_to_repo` (the user's
  other salsa remotes are ssh). It does **not** push: a fresh branch is
  a lone gbp.conf, an adopted upstream packaging deserves a review
  (Maintainer, changelog) before it appears under the user's namespace,
  and neither carries a salsa-ci.yml, so the push would run no CI. The
  first push is `update --stage push`, one path that always adds the CI
  file first. An empty project cannot be given a default branch; GitLab
  makes the first pushed one the default.
- **`--mr` writes what the user's `.mrconfig` already looks like.**
  Sections are relative to the mrconfig's directory (`~/.mrconfig` →
  `src/debian/pkgs/<name>`), so `dbranch` passes `-c` explicitly and
  computes the relative path itself (`mr_section`; absolute when the
  clone is outside that tree). The commands follow the existing
  packaging entries: `gbp clone --all <salsa ssh url> <name> && cd
  <name> && git remote add upstream <url> && git fetch --tags upstream`
  with `update = gbp pull && git fetch --tags upstream`; without a salsa
  project the checkout is the `dbranch clone` invocation, flags
  included, that reproduces the setup. myrepos parses commands like
  these only from trusted files; `~/.mrconfig` is trusted by default, a
  `--mrconfig` elsewhere must be listed in `~/.mrtrust`.
- `clone` commits only `debian/gbp.conf` when starting fresh; the rest
  of `debian/` is the packager's and `dbranch` prints the
  `dh_make -p <name>_<version> --createorig` to run rather than running
  it — its class, license and copyright answers are theirs, and dh_make
  is interactive. `--createorig` breaks the chicken-and-egg between
  dh_make (wants an orig) and `gbp export-orig` (wants a changelog): the
  provisional orig it makes is replaced by the first tag-derived one. A
  `debian/watch` with `mode=git` is worth adding so the tracker sees new
  tags, but nothing in `dbranch` reads it.

### Which remote a branch belongs to (`resolve_remote`)

`origin` was hard-wired everywhere — `git push -u origin`, the
`origin/<branch>` remote-only check, glab's host — which broke the
common layout where `origin` is the team project the rebuilder cannot
configure and the rebuild branch lives on a fork (paperwm: `origin` =
gnome-team, `fork` = the user's). `remote_candidates` applies the most
specific rule that decides: an explicit `--remote` (validated against
`git remote`); the branch's `pushRemote`, else its upstream `remote`; the
remote(s) already holding `<remote>/<branch>`; else all remotes. One
candidate settles it; several go to `Ui::choose` when stdin is a
terminal, otherwise the run errors out asking for `--remote` — there is
no safe default, and `-y` does not pick one. The merge stage records the
answer for a branch it creates as `branch.<b>.pushRemote` so the push
stage, `watch-ci` and later runs need not ask (`git push -u` then sets
the upstream as usual). A `pushRemote` is not an upstream: git refuses
a plain `git push` from a branch with no `branch.<b>.merge` ("has no
upstream branch"), so the push stage uses a plain push only when the
branch has an upstream *and* pushes to the resolved remote, and `-u`
otherwise. Keying it on the remote alone made the first push of every
branch the merge stage created fail (damo's `ubuntu/stonking`,
2026-11-04). `classify_target` and `checkout_existing` use
the resolved remote, so a branch that exists only on the fork is
tracked from the fork, and the CI config path check / watch run against
the fork's project.

- **`rebuild` vs `update`.** Both share the `build → lint → push →
  upload → tag` tail (`build_pipeline`); only the head differs.
  `rebuild` (Ubuntu PPA) merges the Debian branch and **normalizes** the
  changelog (synthesized body). `update` (Debian branch) imports a new
  upstream (`gbp import-orig --uscan --pristine-tar`) and runs
  `gbp dch -c -R -D unstable`, leaving the changelog **as gbp writes
  it** — a real new-upstream entry, so post-release commits (e.g. a
  fixup) show up as bullets and nothing is normalized away. The
  distribution is pinned with `-D unstable` because dch's release
  heuristic otherwise fills in the *host's* distribution (an Ubuntu
  devel codename like `resolute`), which fails Debian CI. `update` also
  decouples the
  build suite (`--build-suite`; by default `unstable` when
  it uploads, else `testing`) from the changelog
  distribution, and uploads to dput's default target (no `--ppa`).
- **Rebuild target type (PPA vs proposed-update vs backports).**
  `rebuild`'s merge flow serves three target types, chosen by
  `classify_target_type` from the branch name: a `debian/<codename>`
  branch whose codename is a numbered Debian release
  (`debian-distro-info`, consulted only for `debian/` branches so plain
  PPA runs don't need it) is a Debian **proposed-update**; a
  `debian/<codename>-backports` branch (numbered release + suffix) is a
  Debian **backport**; everything else is an Ubuntu **PPA**. The type
  drives three things, all still funneled through the same merge →
  normalize → build machinery:
  - *version* — `changelog::rebuild_version` (`~<codename>+<N>`) vs
    `changelog::proposed_version` (`~deb<N>u<M>`) vs
    `changelog::backports_version` (`~bpo<N>+<M>`, the official
    backports scheme). All take the base from the merged changelog and
    bump a counter; `debian_base` strips
    all three suffix shapes. The proposed-update suffix uses `~` (not the
    `+deb<N>u<M>` that `gbp dch --stable` emits) so it sorts *older*
    than the plain build — the stable package must never shadow
    testing/unstable on upgrade. `dbranch` normalizes gbp's `+` to `~`.
  - *changelog command* — `gbp dch --bpo -D <distribution>` (PPA and
    backports) vs `gbp dch --stable` (proposed-update). gbp's output is
    provisional either way:
    `normalize_top_stanza` rewrites the version and synthesizes the body
    (`* Rebuild for <codename>`), so the merge delta gbp lists is
    discarded. `--stable` needs no `-D` (it targets the stable suite
    itself) and may require a newer gbp than older Ubuntu ships.
  - *salsa-ci preset* — `adjust_salsa_ci(text, release, add_backports)`:
    PPA gets `RELEASE: "unstable"` + the backports relaxations;
    proposed-update gets `RELEASE: "<codename>"` and backports
    `RELEASE: "<codename>-backports"`, both with **no** relaxations
    (they're real Debian builds facing the normal checks). See the
    salsa-ci landmines section for why the pin is mandatory.
  A proposed-update or backports run is gated on a **Debian host**
  (`host::is_debian`
  via `/etc/os-release`): `gbp dch --stable` needs a newer gbp than older
  Ubuntu ships, and the stable build chroot + `dput`-to-stable are
  Debian-only. The check hard-fails early (before any work) for a real
  run; `--dry-run` is exempt so the flow can still be shown as a tutorial
  anywhere. This supersedes the upload-only host gate *for those
  targets* — the whole flow needs Debian, not just the upload.
  Note `dbranch` shows and runs `gbp dch --stable` honestly rather than
  faking a portable command, per the transparency contract. The upload
  stage goes to `dput`'s default target (the Debian archive) for a
  proposed-update — the "upload needs a target" precondition is enforced
  per-target and applies only to PPA branches; an explicit
  `--upload-target` is still honored.
- **Idempotency / resume.** The packaging adjustments (`fixup` and the
  in-merge adjust), `push` (`git push -u` then plain `git push`), chroot
  create/refresh, and host-key trust are all idempotent. The **`merge`
  stage is not** — it generates a changelog entry, so re-running it from
  the top can add a duplicate. The **`import` stage** (update) is *partly*
  self-healing: `gbp import-orig` won't re-import (see above), so a
  re-run picks up at the changelog step — but `gbp dch` itself isn't
  idempotent, so a re-run *after* a fully-successful import can still add
  a stray stanza. Resume a failed run at the stage that stopped via
  `--stage`, not from the top.
- **Bulk is local-branch only, by design.** A local branch *is* the
  opt-in: check one out to include it in bulk, delete it to drop it.
  Remote-inclusive bulk was considered and rejected.
- **Bulk selection by codename.** A branch is a PPA target iff its
  codename is a real Ubuntu release (`ubuntu-distro-info`); this excludes
  the Debian branch, `master`/`main`, Debian suites, and gbp plumbing
  without an exclude-list. `select_ppa_branches` does **not** also
  exclude the merge source — the Debian branch already fails the codename
  filter, so excluding the source only ever dropped a *PPA* branch that
  happened to be checked out (it silently vanished from the set). Instead
  `resolve_bulk_targets` refuses a PPA-branch source up front **for the
  merge stage** (you can't merge a PPA into its siblings / itself); other
  stages don't use the source and run from any branch.
- **Branch taxonomy → target type** (drives the planned target-type /
  version-scheme work): `master`/`main`/`debian/unstable` → Debian
  unstable (`dput` default, or mentors for a new pkg / proposed NMU);
  `ubuntu/*` or an Ubuntu-release codename → PPA (`~<codename>+N`);
  `debian/<codename>` (e.g. archlinux-keyring's `debian/trixie`) →
  special (kept current in stable). Normal Debian backports/proposed
  would be `debian/<codename>-backports` (`~bpoN+M`) /
  `-proposed-updates` (`+debNuM`).
- **Naming: `codename` → `distribution` (planned).** The value passed to
  `pbuilder-dist`/`gbp dch -D`/the changelog field is the toolchain's
  "distribution"; "codename" is correct only for the `~<codename>+N`
  version suffix. The rename is deferred to the target-type refactor,
  where the two roles actually diverge.
- **Stage pipeline order:** `merge → build → lint → push → upload →
  tag`. `all` = `merge,build,lint,push` (upload/tag are deliberate
  publish/release steps, opt-in).

## Generated packaging is probed, never guessed

`autopkgtest` writes a test that runs each installed program, and the
verb it uses is established by running the program rather than
assumed. This is the rule for any packaging `dbranch` generates: a
generated file that is wrong fails for a reason the packager did not
cause and cannot easily read, which is worse than generating nothing.

The corollary is that a probe which finds no answer must say so in
the generated file. A program answering to none of `--help`, `help`
or `-h` becomes a comment naming what was tried — never a line that
would let the test pass while exercising nothing, which is the exact
state the test exists to prevent.

`HELP_VERBS` is ordered commonest-first, and `-h` is last on purpose:
on some programs it is not help at all, so it must only be reached
when the other two have been refused.

### A language's generated suite is not a test of the program

Every generator Debian ships exercises the *library*, never the
installed program, so `Testsuite:` being present says nothing about
whether `/usr/bin` works. Read from autodep8 0.31's own generators
rather than assumed:

- `autopkgtest-pkg-python` emits one stanza, `python3 -c "import M;
  print(M)"` for each supported interpreter, and marks it
  `superficial` — Debian's own word for a test that gives no real
  confidence.
- `autopkgtest-pkg-ruby` runs `gem2deb-test-runner`, which is more
  than an import: it runs the gem's own suite against the installed
  gem. But that is still the library's tests, and the stanza is
  `skippable`, so a gem with no suite silently tests nothing.
- debcargo's stanzas run `cargo-auto-test` against the crate, and a
  crate built binary-only gets no stanzas at all.

So `check` reports `no-program-test` rather than "no autopkgtest",
and names the suite when there is one: claiming a package has no
autopkgtest when it has one is false, and the useful statement is the
narrower one. It is also why `dbranch autopkgtest` keys off the
package's `/usr/bin` contents rather than its language — the gap is
identical in all of them, and so is the fix. damo carries a
hand-written `--help` smoke test beside `autopkgtest-pkg-python` for
exactly this reason.

### Generated packaging never overwrites written packaging

`plan` decides this, and the distinction it draws is the useful one: a
`Tests:` stanza names a script a person wrote, while debcargo's
`Test-Command:` stanzas run the crate's cargo tests and never touch
the installed program. The first means the job is already done and
better than probing could manage; the second means the gap is still
open, so the smoke test goes above them and both are kept.

A stray `debian/tests/smoke` with no control entry stops the command
too. Nothing runs it, so it looks disposable — but it is still
somebody's file, and the one thing a generator must never do is
destroy work it did not create. Any future generated file follows the
same rule, which is why there is no `--force` to argue about.

## Disagreeing with lintian is worse than duplicating it

The rule against reimplementing lintian has a sharper corollary: a
check that contradicts it is actively harmful, because the packager
now has two tools telling them different things and no way to know
which is right.

`patch-header-not-dep3` nearly shipped that way. DEP-3 is
RFC822-shaped, so in principle a blank line ends the field block and
anything below it stops being a field — which is what a reviewer
objected to in a real patch. But lintian reads those fields anyway:
a patch whose `Forwarded:` sits below two blank lines does *not*
raise `patch-not-forwarded-upstream`. And `gbp pq export` cannot
produce anything else, because it serializes the commit as a mail
message, so the blank line after `Subject` is structural. Flagging it
would have meant disagreeing with lintian, contradicting the only
tool that generates these patches, and telling people to break git's
convention of a blank line before `Signed-off-by`.

So the check keeps only what DEP-3 genuinely requires and lintian
does not check: that the patch says what it does and where it came
from.

Before adding a check in lintian's territory, run lintian on a real
package and see what it already says. `redundant-priority-optional-field`
and `package-uses-old-debhelper-compat-version` are both emitted
today, which retired another planned check before it was written.

## What gbp expects of a packaging branch

Checks in this area rest on facts worth writing down, because they
are easy to get backwards and `check` gave wrong advice on each of
them before they were looked up.

- **Patches stay unapplied on the packaging branch, in both gbp
  workflows.** The source format decides it, not where upstream's
  code came from: `debian/latest` holds patch *files*, and
  `patch-queue/debian/latest` holds them as commits. The documented
  order is `gbp pq import`, *then* edit and commit, then
  `gbp pq export`. Editing an upstream file on the packaging branch
  first and importing afterwards leaves the change committed there
  **and** re-exported as a patch.
- **A patched working tree has two quite different causes.**
  `dpkg-source` applies patches before a build and only unapplies
  them when `debian/source/local-options` sets `unapply-patches`, so
  a patched tree is usually a build leftover that `quilt pop -a`
  clears. But quilt's stack (`.pc/applied-patches`) can be *empty*
  while the content is still patched, and then the change is
  committed on the branch and popping does nothing. Read the stack
  before advising.
- **`debian/source/local-options` never ships.** dpkg-source
  excludes it from the generated source package by design, so
  recommending `unapply-patches` cannot affect anyone else's build.
- **With `single-debian-patch`, changes to upstream's files are
  committed directly** (`singlepatch.rs`, #449), and most advice about
  patches is wrong. Tried on a toy package with dpkg on forky,
  2026-12-30, where "reverted" means that the work tree lost the
  committed change, not the source package built from it:

  | Tree | Direct change after a build |
  |---|---|
  | The option alone, built repeatedly | kept |
  | With `unapply-patches` too | reverted |
  | With a quilt patch in `series` too | reverted |
  | Generated patch deleted, `.pc` left | kept, then reverted by the next build |
  | Generated patch and `.pc` deleted | kept |

  dpkg unapplies after a build whatever quilt records as applied, if it
  applied any patch before it or `unapply-patches` is set, and the
  generated patch is among them.
- **The generated patch says which kind of tree this is.** In a source
  package from the archive `local-options` is missing, so a patch named
  `debian-changes` in `series` without the option means that a direct
  change stops the build there. A committed one with the option set is
  the maintainer's choice, and not reported.
- **Commits that changed upstream's files are listed, not judged**
  (`directchanges.rs`, #449). A first commit or a large one is common
  and proves nothing, so the finding is a note with the facts.
  - The start is the newest changelog version with a tag in `HEAD`'s
    history, not the archive's version, which takes a remote query and
    may lack a tag. A tag on `HEAD` itself is skipped, so that the list
    is there after tagging too.
  - `git log --remerge-diff` shows what a merge changed beyond merging.
    Leaving merges out would hide a change slipped into one. git skips
    a merge of more than two branches there, with only a warning, so
    those are listed with their size unknown.
  - git leaves out a side branch whose changes a merge dropped
    altogether, as it simplifies history by path: the upload does not
    have them.
  - Tried on `anacron`: at 2.3-46 the list has the commit with the
    backdoor, +1680 lines in 11 files by an author with no earlier
    commit (2026-12-30).
- **The orig tarball's differences from git are listed, not judged**
  (`origcompare.rs`, #462). Tried on seven packages (2026-12-30): four
  tarballs were the same as `git archive` of the tag, `jq` and `xz-utils`
  had about 170 files more, and `libkdumpfile` had no tag where it was
  looked for.
  - Files a build runs or compiles are named one by one, as the altered
    `build-to-host.m4` of the xz backdoor was such a file. The list alone
    would not have given it away: a sound xz tarball has 16 `.m4` files
    that git lacks.
  - The tag is read into a temporary bare repository and archived there,
    so that `export-ignore` applies as on a forge, but no filter such as
    git-lfs.
  - A URL from `debian/upstream/metadata` has to be `https`, `http` or
    `git`: the package may be someone else's.
  - gbp's `upstream/1.0` is left out when looking for the tag: it holds
    the import of the tarball itself, so comparing with it would always
    find the two the same.
  - The remote is given to git by name, as its URL can have a token in
    it.
  - A snapshot has no tag, and one of the release before it would be the
    wrong thing to compare with, so it is an error.
- **An unpacked VCS tree records its upstream version nowhere.**
  There is no file to read it from, which is why the version check
  needs a `.deb` to compare the changelog against, and why the
  "could not establish" note is suppressed once there is one.

## The Policy checklist is read, never embedded

`check` lists the Policy changes since a package's `Standards-Version`
from Policy's own upgrading checklist (`policychecklist.rs`).

- **It comes from the installed `debian-policy`, or a file named with
  `--policy-checklist`.** A copy in `dbranch` would go stale against
  Policy. The flag can be set in the `[defaults]` table, so there is no
  setting or prompt of its own.
- **`Standards-Version` is never updated**, as Policy 4.1 makes that a
  statement that the changes were reviewed.
- **The changes `dbranch` checks itself are reported in the list, not as
  findings.** Lintian has a tag for both
  (`redundant-priority-optional-field` and `aliased-location`, lintian in
  Debian testing on 2026-12-26). The checks are keyed by Policy version
  and section, plus a phrase where a version lists a section twice.
- **Only the current major version's changes are listed**: after a major
  release, the earlier ones are better reviewed as a whole.
- **Section numbers are matched against today's manual** to make the
  links, through `rstdoc`. The checklist says its numbers still hold for
  the releases listed here.
- **An anchor is the label as Sphinx rewrites it**: `s-f-Priority` is
  `#s-f-priority`, and `s12.1` is `#s12-1`.

## A check is only as good as the command it hands back

`check` reports findings, and every finding carries the command that
shows the same thing. That is not decoration — it is the learning-tool
contract applied to a checker. A finding a person cannot reproduce is
one they have to take on trust, and a checker people take on trust is
one nobody notices has gone wrong.

Two rules this puts on new checks:

- **Prefer the question nothing else asks.** Lintian reads a finished
  package well; do not reimplement it, because the copy will drift and
  be worse. What lintian cannot do is compare the packaging against
  *the source it came from*, or run the program afterwards. That gap
  is where checks belong.
- **Say when a check did not run — but only when it could have.**
  A check that skips silently cannot be told from one that passed,
  which is the exact failure mode the whole command is aimed at. The
  qualifier matters as much as the rule: two notes were removed for
  failing it. `source-version-unknown` was *inapplicable* rather than
  skipped, since a packaging tree records its upstream version
  nowhere, so it fired on nearly every Debian package `dbranch` exists
  for. `packages-not-checked` reported a *mode*: checking before a
  build is the point of the source-only checks, and telling someone
  to pass `--deb` when they deliberately ran pre-build is nagging
  them for using the tool correctly. What survives is
  `patches-applied-in-tree`, which reports a question this tree
  genuinely cannot answer.

`Severity::Blocker` is reserved for what a sponsor would refuse over:
a program that does not start, packaging describing a different
source, a patch that no longer applies. It sets the exit status, so
widening it changes what fails a pipeline.

### `-C` moves the tree, not the `--deb` paths

`--deb` arguments resolve against the current directory like any
other file argument, while `-C` moves the tree being checked. So the
two can name different packages, and that is not a hypothetical: it
happened the first time `check` was pointed at a real package from
another repository's directory.

It has to be a hard failure rather than a finding, because of how
badly it degrades. Every package check compares the source tree
against the `.deb`, so a foreign one reports *every file the source
ships* as uninstalled — which reads like a catastrophically broken
package rather than like operator error, and is exactly the sort of
confident wrong answer that teaches people to ignore a tool.

The identity comes from `dpkg-deb -f`: `Source` when the binary
package is named differently from its source, and `Package` when they
agree, since dpkg omits `Source` then. It is compared against
`debian/changelog`'s own source name, before any other check runs.

### A false blocker costs more than a missed one

Both of these were found by running `check` against a real package
(fnlfmt), and both reported a blocker where the package was fine. A
checker that cries wolf gets ignored, and an ignored checker is worse
than no checker, so the bar for `Severity::Blocker` is that the
package is genuinely at fault.

**A patch already applied looks exactly like a stale one.** Forward
application fails with `1 out of 1 hunk FAILED` in both cases. The
`.pc/applied-patches` guard does not catch it, because a gbp tree has
its patches applied and no `.pc` directory at all. So each patch is
tried forwards and then *backwards*: reversing cleanly means it is
already in the source. The honest consequence is that such a tree
cannot answer the stale-patch question at all — a patch we carry and
a fix upstream has taken are indistinguishable there — so it reports
a `Note` saying so rather than silence, which would imply the
question had been settled.

**Exit 127 from an extracted package means the host lacks its
dependencies.** `dpkg-deb -x` unpacks files; it installs nothing, so
`#!/usr/bin/env lua5.4` fails on a host without lua5.4 and the
program never runs. That is not the package failing, and reporting it
as a blocker would fire on every interpreted package on a clean
machine. It becomes `Smoke::NotRun`, naming what was missing.

The limitation to remember: that is also why a smoke test here is a
cheap pre-check and not a substitute for autopkgtest, which installs
the package and its dependencies in a testbed. To reach a failure
like fnlfmt's missing `indentation.lua`, the package's `Depends` have
to be installed first.

### Reading `dpkg-deb -c` output

The last field is the path only for a plain file. A symlink line ends
`./usr/bin/x -> target`, so the last field is the target; a directory
line ends in `/` and is not something that can be run. `/usr/bin/` was
briefly reported as a program that would not start, which is what
`deb_entry_path` and its test exist to prevent.

### The smoke test asks every way, and says whose fault a failure is

Two things keep this from crying wolf, and both were learned by
running it rather than by testing it.

It tries every verb in `autopkgtest::HELP_VERBS`, not just `--help`.
The two commands have to agree on what "responds to help" means, or
`check` reports a working subcommand-style program as broken while
`autopkgtest` happily writes a test for it. The first refusal is the
one quoted, since `--help` is the convention and its complaint is the
most meaningful.

And exit 127 is answered with the dependencies the host lacks
(`depends.rs`), read from the `Depends` of the package that ships the
program and checked with `dpkg-query`, and with `dpkg --compare-versions`
where it asks for a version. A missing one excuses a failure, so the list
has to be right: a name another package provides isn't missing, nor is a
package of the same build, which is extracted beside it, and what
another package of the build lacks doesn't count. Any other failure
is the host's too while one is missing: a Python script without its
module exits 1, and so does a program built against unstable's libc on
stable. A program stopped by `timeout` (exit 124, or 137 when it had to
be killed) may be a daemon that ignores `--help`. Exit 126 for a program
with its execute bit set is the host's as well, such as a `/tmp` mounted
`noexec`. Extraction installs nothing, so an interpreted program
only finds its runtime by luck; naming `fennel, lua5.4` says plainly
that the verdict is about this machine and not about the package, and
points at autopkgtest, which installs them in a testbed. The probe is
best effort — a dependency dpkg cannot be asked about is simply not
listed, because this explains a failure rather than being another
check.

### The smoke test runs from an extraction, not an installation

`dpkg-deb -x` into a temporary root, then run each `/usr/bin` entry
there. Running from an extraction is the point: a program that needs a
file at an absolute path finds it only if that file was actually
packaged. Run against an *installed* copy, the host's existing files
would satisfy it and the bug would hide. The consequence to remember
is that a host which already has the package installed can mask the
finding, so a clean machine or a container is the honest place to run
it.

The programs run as the user, so `ask_for_help_argv` gives them the
extraction for a home and unsets the `XDG_*_HOME` variables. That keeps a
program that writes its configuration on starting away from the user's;
it is not a sandbox. `autopkgtest` runs them the same way.

### The source's version is compared as Debian would spell it

`stale-changelog-version` is a blocker, so `same_release` accepts what
Debian does to a version: a repack or snapshot suffix, `+really`, and
`~rc1` for `-rc.1`. A directory's name counts as a version only outside
a git clone, since `postgresql-17` is a package's name.


## Checks cite their sources

Every check's slug has an entry in `src/cite.rs` naming the documents
its rule comes from, and `dbranch check` prints them under each
finding. The Debian documents lag behind practice: the Developer's
Reference still recommends deborphan (6.9.7), which was removed from
Debian in April 2024 (#1065312). When `dbranch` and a document disagree,
the citation is what shows which one moved, and the disagreement then
belongs in a bug against the document or a patch to it, not in silent
drift.

Rules for new checks:

- **Every reportable slug has a table entry.** A test reads the slugs
  out of `check.rs` and `copyright.rs` (whose findings the copyright
  stage of `update` prints) and fails on one with no entry, and on an
  entry no check reports any more.
- **Cite the most specific source there is.** A Policy or Developer's
  Reference section by number, title and label; a man page narrowed
  with `under` to the option or heading that applies.
- **A check no document backs says so.** `Source::Practice` with a
  one-line reason. Those entries are the list of rules `dbranch` holds
  on its own, and so the first candidates for a documentation patch.
- **A known disagreement goes in `diverges`**, with the bug or patch
  that should settle it, and is printed with the citation.
- **The Developer's Reference's tools appendix is cited as a manual,**
  by its part ("Overview of Debian Maintainer Tools, cme") and URL.
  The appendix sits in a numbered toctree of its own, so its sections
  are numbered from 1 again, and the section check reads only the
  main one. Tools no Debian manual covers (`lrc`, `decopy`, neither of
  which ships a man page) are cited from the Debian wiki's
  CopyrightReviewTools page, by entry anchor.
- **BTS severities and tags are cited from the web,** at
  https://www.debian.org/Bugs/Developer#severities and `#tags`. The
  debbugs repository only has placeholders for them, filled with
  generic defaults; Debian's definitions are site configuration on
  bugs.debian.org.

Policy and Developer's Reference citations are checked against local
clones by an ignored test, which numbers the sections the way Sphinx
does (`src/rstdoc.rs`) and compares number, title and chapter by label.
Run it through the script, which first reports clones last fetched
more than `DBRANCH_DOCS_MAX_AGE_DAYS` (14) days ago or behind their
upstream, and at a terminal offers to refresh them:

    tools/dbranch/scripts/verify-citations.sh POLICY_CLONE DEVREF_CLONE

The refresh only fetches the upstream remote and only fast-forwards a
clean default branch, so a fork remote and local branches kept for
documentation patches are never touched. A fetch time comes from
`FETCH_HEAD` only when the last fetch was from the upstream's remote
(fetching a fork rewrites it too), and otherwise from the reflog's own
timestamps (not `%ct`, which is the commit's date); a fresh clone
records itself in `<remote>/HEAD`'s reflog, not the branch's. A clone
still stale when the test has run fails the run: a citation checked
against it proves nothing. Citations a clone cannot answer for (DEPs,
man pages, manuals) are listed as not checked rather than fetched, and
a manual with no public copy, such as Lintian's, is cited by where it
is installed rather than linked with a `file://` address that only
works on some machines.

Run it when Policy or the Developer's Reference has a new release, and
whenever a citation is added or changed.

## A test gives git an identity through one variable, not seven

`GIT_CONFIG_COUNT` with a key and value per setting needs seven
environment variables set together, and a test binary is
multi-threaded. A git spawned between the count and the last value sees
three settings and two values and dies with "missing config value
GIT_CONFIG_VALUE_2" — which is what failed the coverage gate on
2026-10-01 while `make check` passed on the same tree (issue #29). The
variables also leaked, since nothing unset them.

Write the identity into a temporary file and point `GIT_CONFIG_GLOBAL`
at it, as `git_identity` does. One variable cannot tear.

Make that file once per test binary and keep it until the binary exits
(`git_identity` holds it in a `static OnceLock`), and set the variable
once. With a file per test, the variable named whichever test set it
last, and that file was deleted when its test ended, so another test's
`git commit` read a missing global config and, on a CI runner with no
other identity, exited with 128 (issue #341).

The same applies to anything else a test has to tell a child process:
prefer one variable over several that only make sense together, and
prefer passing it to the command over setting it on the process.

## A stage that drives other tools is tested through the binary

The copyright stage runs `cme`, `lrc`, `decopy` and
`dfsg-author-check`, the bulk `rebuild`
reads `ubuntu-distro-info`, and `debusine-repo` asks `curl` and the
`debusine` client. None of them is in a packaging build, and a unit
test cannot swap them out without changing `PATH` for every test in
the process. So `tests/` runs the `dbranch` binary as a child process
with a `PATH` holding only stub shell scripts and a link to git: the
stubs answer what a test needs, and nothing the host has installed can
change the outcome. The stubs use shell builtins only (`read`, not
`cat`), since nothing else is on that `PATH`, and a stub given stdin
has to read it, or the writer gets a broken pipe. A fixture repository
sits one level inside its temporary directory, because the copyright
stage writes its scan beside the repository. Coverage from these runs
counts, since the binary links the same library.

`dbranch check` runs `cme`, `lrc` and `dfsg-author-check` as well, and
reads them with the same functions in `copyright.rs`, but never writes:
it takes the tree as it is, without applying `debian/patches`, and
leaves the offer to fix the file to the stage. `cme` 1.049 prints
`INFO:` lines about its own model for every package, and colors the rest
even in a pipe, so compare a new version's output for a valid file
before trusting that anything it prints is a problem.

## A step that reads the environment takes every path in some test run

`claim_packaging` sets `Maintainer` from `DEBFULLNAME`/`DEBEMAIL` and
`Vcs-*` from the packaging remote, and each is absent often enough to
matter: a packaging build has no `DEBEMAIL`, a clone without `--salsa`
has no remote, and a developer's shell usually has both.

So the clone fixtures do not pick a path — the environment running
them does. `clone_can_start_from_upstreams_packaging_branch` passed
for months with the step returning early on an unset `DEBEMAIL`, and
failed the moment it ran somewhere that had one: the fixture's
packaging branch carries `gbp.conf` and `changelog` but no
`debian/control`, and the step read it with `edit_file`, which is a
hard `NotFound`. The bug was in the step; the environment only chose
whether to reach it.

The rule that follows: a step reading the environment must degrade on
every combination, because no test run covers them all — and the one
that fails will be someone else's machine. Each field skips on its own
with a note (the maintainer is known without a remote, the URLs
without `DEBEMAIL`), a missing `debian/control` is a note rather than
an error, and `--dry-run` narrates regardless, since it is a tutorial
that has to run where the packaging tools do not.
