// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure helpers that turn branch names and versions into the exact
//! commands dbranch runs (and shows under `--explain`). Kept separate
//! from execution so every command can be asserted in tests.

/// The Ubuntu codename for a branch: the segment after a `namespace/`
/// prefix, or the whole name when unprefixed. `ubuntu/questing` →
/// `questing`, `noble` → `noble`.
pub fn codename_from_branch(branch: &str) -> &str {
    branch.rsplit('/').next().unwrap_or(branch)
}

/// The gbp `debian-tag` format for a PPA branch: the branch's
/// namespace (the part before the last `/`, e.g. `ubuntu/questing` →
/// `ubuntu`) plus `/%(version)s`, so tags land under that namespace
/// (`ubuntu/<version>`) rather than gbp's default `debian/<version>`.
/// A branch with no namespace defaults to `ubuntu`.
pub fn debian_tag_format(branch: &str) -> String {
    let namespace = branch.rsplit_once('/').map_or("ubuntu", |(ns, _)| ns);
    format!("{namespace}/%(version)s")
}

/// The PPA target branches for a no-argument bulk run: every local
/// branch except those in `exclude` (the current Debian branch and
/// gbp's plumbing branches — `upstream-branch` and the pristine-tar
/// branch).
pub fn ppa_branches(all: &[String], exclude: &[String]) -> Vec<String> {
    all.iter()
        .filter(|b| !exclude.iter().any(|e| e == *b))
        .cloned()
        .collect()
}

/// Strip a Debian epoch (`N:`) for filename use — `.dsc`/`.changes`
/// names never carry the epoch.
pub fn version_no_epoch(version: &str) -> &str {
    match version.split_once(':') {
        Some((_, rest)) => rest,
        None => version,
    }
}

/// The source `.dsc` filename for a package at a version.
pub fn dsc_filename(package: &str, version: &str) -> String {
    format!("{package}_{}.dsc", version_no_epoch(version))
}

/// The source `.changes` filename `debuild -S` produces (in the parent
/// directory) — what the upload stage hands to `dput`.
pub fn changes_filename(package: &str, version: &str) -> String {
    format!("{package}_{}_source.changes", version_no_epoch(version))
}

/// Turn a PPA name into a dput target, tolerating a `ppa:` prefix:
/// `michel/sugarjar` and `ppa:michel/sugarjar` both → `ppa:michel/sugarjar`.
pub fn ppa_target(ppa: &str) -> String {
    format!("ppa:{}", ppa.strip_prefix("ppa:").unwrap_or(ppa))
}

/// Split a dput target into a Launchpad `(owner, ppa_name)` when it's a
/// PPA target (`ppa:owner/name` → `("owner", "name")`); `None` for a
/// plain dput host (`mentors`, …) or the default target, which have no
/// Launchpad PPA to pre-check.
pub fn ppa_owner_name(target: &str) -> Option<(&str, &str)> {
    target.strip_prefix("ppa:")?.split_once('/')
}

/// The folder a backports chroot lives in, as `PBUILDFOLDER` names it
/// to `pbuilder-dist` (which expands the `~` itself).
pub const BACKPORTS_PBUILDFOLDER: &str = "~/pbuilder/backports";

/// The base release of a `<base>-backports` codename or build suite
/// (`trixie-backports` → `trixie`), which builds in a chroot of its own
/// with the backports suite enabled; `None` for any other suite.
///
/// `pbuilder-dist` only knows release names, so a backport builds in
/// the `<base>` chroot with `--backports`, which adds
/// `<base>-backports` to its sources. It does so when the chroot is
/// created or updated (`update` always passes `--override-config`); a
/// build installs no new sources and runs no `apt-get update` (pbuilder
/// 0.231.3, `pbuilder-modules`), so the base tarball itself has to
/// carry the line. It keeps that base tarball apart from the plain
/// release's by giving it another `PBUILDFOLDER`. Only Debian releases
/// get the backports line from `--backports`: a Debian backport is the
/// one target whose codename ends in `-backports`.
pub fn backports_chroot_base(suite: &str) -> Option<&str> {
    suite.strip_suffix("-backports").filter(|b| !b.is_empty())
}

/// The directory pbuilder-dist keeps a suite's chroot and results in:
/// `~/pbuilder`, or `~/pbuilder/backports` for a backports suite;
/// `None` if `$HOME` is unset.
fn pbuilder_folder(suite: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|home| pbuilder_folder_in(std::path::Path::new(&home), suite))
}

/// [`pbuilder_folder`] under a given home directory.
fn pbuilder_folder_in(home: &std::path::Path, suite: &str) -> std::path::PathBuf {
    let dir = home.join("pbuilder");
    match backports_chroot_base(suite) {
        Some(_) => dir.join("backports"),
        None => dir,
    }
}

/// pbuilder-dist's result directory for a build suite
/// (`~/pbuilder/<codename>_result`, or
/// `~/pbuilder/backports/<base>_result` for `<base>-backports`); `None`
/// if `$HOME` is unset.
pub fn pbuilder_result_dir(suite: &str) -> Option<std::path::PathBuf> {
    let name = backports_chroot_base(suite).unwrap_or(suite);
    pbuilder_folder(suite).map(|dir| dir.join(format!("{name}_result")))
}

/// `pbuilder-dist <suite> <rest…>`, or for `<base>-backports`
/// `env PBUILDFOLDER=~/pbuilder/backports pbuilder-dist <base> <rest…>
/// --backports` ([`backports_chroot_base`]).
fn pbuilder_dist_argv(suite: &str, rest: &[&str]) -> Vec<String> {
    match backports_chroot_base(suite) {
        Some(base) => {
            let mut v = vec![
                "env".to_string(),
                format!("PBUILDFOLDER={BACKPORTS_PBUILDFOLDER}"),
                "pbuilder-dist".to_string(),
                base.to_string(),
            ];
            v.extend(argv(rest));
            v.push("--backports".to_string());
            v
        }
        None => {
            let mut v = argv(&["pbuilder-dist", suite]);
            v.extend(argv(rest));
            v
        }
    }
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// `git checkout <branch>`.
pub fn checkout_argv(branch: &str) -> Vec<String> {
    argv(&["git", "checkout", branch])
}

/// `git checkout -b <branch> <start_point>` — create a new PPA branch
/// off the current Debian branch.
pub fn checkout_new_argv(branch: &str, start_point: &str) -> Vec<String> {
    argv(&["git", "checkout", "-b", branch, start_point])
}

/// `git merge --signoff --no-edit <source>` — merge the Debian branch
/// in; `--signoff` matches the merge commits in the damo history.
pub fn merge_argv(source: &str) -> Vec<String> {
    argv(&["git", "merge", "--signoff", "--no-edit", source])
}

/// `git add debian/changelog`.
pub fn add_changelog_argv() -> Vec<String> {
    argv(&["git", "add", "debian/changelog"])
}

/// `git commit -s --no-edit --cleanup=strip` — finalize a
/// conflict-resolved merge. `--cleanup=strip` drops the `# Conflicts:`
/// comment block git leaves in `MERGE_MSG` (with `--no-edit` the
/// default cleanup is `whitespace`, which would keep those `#` lines).
pub fn commit_merge_argv() -> Vec<String> {
    argv(&["git", "commit", "-s", "--no-edit", "--cleanup=strip"])
}

/// `git commit -s -m <message> debian/changelog`.
pub fn commit_changelog_argv(message: &str) -> Vec<String> {
    argv(&["git", "commit", "-s", "-m", message, "debian/changelog"])
}

/// `git commit -s -m <message> <file>` — commit a single file (used
/// for the one-time gbp.conf / salsa-ci.yml tweaks on a new branch).
pub fn commit_file_argv(message: &str, file: &str) -> Vec<String> {
    argv(&["git", "commit", "-s", "-m", message, file])
}

/// `wrap-and-sort -d debian --short-indent --wrap-always
/// --sort-binary-packages --trailing-comma` — normalize the packaging
/// files to one layout.
///
/// `-d` names the `debian` directory itself, not the package root
/// above it: pointed at the root, wrap-and-sort finds no control file
/// and silently does nothing.
pub fn wrap_and_sort_argv() -> Vec<String> {
    argv(&[
        "wrap-and-sort",
        "-d",
        "debian",
        "--short-indent",
        "--wrap-always",
        "--sort-binary-packages",
        "--trailing-comma",
    ])
}

/// `git commit --amend --no-edit <file>` — fold a file into the commit
/// just made, keeping its message.
///
/// For finishing a commit another tool started: `gbp dch -c` writes
/// the changelog entry and commits it in one go, so a line added
/// afterwards would either sit uncommitted -- enough to make `gbp pq
/// import` refuse the tree -- or need a second commit saying half of
/// what the first one said.
pub fn git_commit_amend_argv(file: &str) -> Vec<String> {
    argv(&["git", "commit", "--amend", "--no-edit", file])
}

/// `git add <file>` — stage a newly created file so it can be shown with
/// `git diff --cached` and committed (a brand-new file isn't picked up by
/// a bare `git commit <file>`).
pub fn git_add_argv(file: &str) -> Vec<String> {
    argv(&["git", "add", file])
}

/// `gbp dch --bpo -R -D <codename> -U <urgency> --spawn-editor=never` —
/// create the finalized rebuild stanza (with the correct date/maintainer
/// footer). `-R`/`--release` would otherwise spawn an editor by default;
/// dbranch normalizes the entry afterward (preserving the `-U` urgency in
/// the header), so suppress it. `urgency` is usually `medium`.
pub fn gbp_dch_argv(codename: &str, urgency: &str) -> Vec<String> {
    argv(&[
        "gbp",
        "dch",
        "--bpo",
        "-R",
        "-D",
        codename,
        "-U",
        urgency,
        "--spawn-editor=never",
    ])
}

/// `gbp dch --stable -R -U <urgency> --spawn-editor=never` — the
/// proposed-update analogue of [`gbp_dch_argv`] for a Debian stable
/// branch (`debian/<codename>`). `--stable` produces a `+deb<N>u<M>`
/// stable entry; dbranch then normalizes it — rewriting the version to
/// the `~deb<N>u<M>` form (so it sorts *older* than the plain build) and
/// synthesizing the body — so the exact distribution/number gbp picks
/// doesn't matter, and no `-D` is needed (`--stable` targets the stable
/// suite itself).
pub fn gbp_dch_stable_argv(urgency: &str) -> Vec<String> {
    argv(&[
        "gbp",
        "dch",
        "--stable",
        "-R",
        "-U",
        urgency,
        "--spawn-editor=never",
    ])
}

/// `gbp import-orig --uscan --pristine-tar --no-interactive` — pull the
/// new upstream release via uscan and import it onto the Debian branch,
/// recording the tarball with pristine-tar. The head of the `update`
/// flow. `--no-interactive` is essential: dbranch runs gbp with a null
/// stdin, so its "What is the upstream version?" prompt (raised when the
/// tarball version is ambiguous, e.g. a `0~`-mangled date version) would
/// otherwise hit `EOFError` and abort. With it, gbp uses its own guessed
/// version (taken from the uscan tarball name) without asking.
pub fn gbp_import_orig_argv() -> Vec<String> {
    argv(&[
        "gbp",
        "import-orig",
        "--uscan",
        "--pristine-tar",
        "--no-interactive",
    ])
}

/// The exit status `gbp import-orig --uscan` stops with when uscan
/// finds nothing newer than the top changelog version, printing
/// "package is up to date, nothing to do" (`ExitCodes.uscan_up_to_date`,
/// gbp 0.9.43, used by import-orig only).
pub const GBP_USCAN_UP_TO_DATE: i32 = 4;

/// Whether `gbp import-orig` failed only because the upstream is already
/// present — gbp aborts with `Upstream tag '<tag>' already exists` when
/// the version's tag is in the repo. Matching this (case-insensitive)
/// lets the `update` flow self-heal a run that imported the upstream but
/// died before writing the changelog: skip the import, regenerate the
/// changelog, rather than dead-ending. The match is deliberately scoped
/// to the *tag* message and **not** bare `already exists`, because a
/// failed download also reports `Failed to download …: … already exists`
/// — that is a real error we must not paper over.
pub fn import_already_done(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("upstream tag") && lower.contains("already exists")
}

/// `gbp dch -c -R -D unstable -U <urgency> --spawn-editor=never` —
/// generate, finalize, and commit the new-upstream changelog entry on
/// the Debian branch (`-c`/`--commit` commits it, `-R`/`--release`
/// finalizes the date). The distribution is pinned to `unstable`:
/// without `-D`, dch's release heuristic fills in the *host's*
/// distribution (e.g. an Ubuntu devel codename), which fails Debian CI.
/// `urgency` is usually `medium`, raised (e.g. `high`) for a security
/// upload. Not normalized — unlike a rebuild, this is a genuine
/// new-upstream entry.
pub fn gbp_dch_release_argv(urgency: &str) -> Vec<String> {
    argv(&[
        "gbp",
        "dch",
        "-c",
        "-R",
        "-D",
        "unstable",
        "-U",
        urgency,
        "--spawn-editor=never",
    ])
}

/// `debuild -S {-sa|-si} -d [-nc]` — build the source package. The
/// `-s` option decides what the `.changes` *offers for upload*, not
/// what the `.dsc` references (that always names the orig tarball):
/// `-sa` forces the orig tarball into the upload, `-si` — dpkg's
/// default — includes it only when the upstream version differs from
/// the previous changelog entry's. Both are passed explicitly so the
/// narrated command records which one this run decided on.
///
/// `-d` skips the build-dependency check, since the binary build runs
/// in a chroot. It does not provide them, though, and debuild's
/// pre-clean runs `debian/rules clean`, which fails when the rules
/// include a makefile or use a `dh --with` addon the host lacks.
/// `no_pre_clean` adds `-nc` to skip it, for a tree with nothing to
/// clean (see [`crate::git::pristine`]).
///
/// `since` adds `-v<version>`, so the `.changes` lists every changelog
/// entry newer than that version, as a backport's should
/// ([`crate::since`]).
///
/// `sign_key` adds `-k<fingerprint>`, which debuild hands to `debsign`,
/// for a sponsored upload whose sponsor has no key configured there.
pub fn debuild_argv(
    include_orig: bool,
    no_pre_clean: bool,
    since: Option<&str>,
    sign_key: Option<&str>,
) -> Vec<String> {
    let source = if include_orig { "-sa" } else { "-si" };
    let mut v = argv(&["debuild", "-S", source, "-d"]);
    if no_pre_clean {
        v.push("-nc".to_string());
    }
    if let Some(version) = since {
        v.push(format!("-v{version}"));
    }
    v.extend(sign_key.map(|key| format!("-k{key}")));
    v
}

/// Whether a `.changes` file offers an orig tarball for upload. Matches
/// any mention of a `.orig.tar` file, which is loose — the `Changes:`
/// field could in principle name one in prose. That bias is deliberate:
/// a false positive leaves the upload alone, while a false negative
/// would nag about rebuilding a source package that is already right.
pub fn changes_includes_orig(contents: &str) -> bool {
    contents.contains(".orig.tar")
}

/// `dh clean` — run the package's clean target, removing build cruft
/// like the `debian/files` `debuild -S` leaves, so the work tree is
/// clean for `gbp tag`.
pub fn dh_clean_argv() -> Vec<String> {
    argv(&["dh", "clean"])
}

/// `rm -f debian/files` — remove what `debuild -S` leaves behind,
/// without loading `debian/rules` as [`dh_clean_argv`] does, for a
/// tree that holds nothing else to clean.
pub fn rm_source_leftover_argv() -> Vec<String> {
    argv(&["rm", "-f", crate::git::SOURCE_BUILD_LEFTOVER])
}

/// `gbp tag` — tag the release on the current (Debian) branch, using
/// the version from `debian/changelog` and gbp's `debian-tag` format.
pub fn gbp_tag_argv() -> Vec<String> {
    argv(&["gbp", "tag"])
}

/// The tag `gbp import-orig` makes for an upstream version, on
/// `commit`: annotated with gbp's message, signed when `sign` (gbp's
/// `sign-tags`), and dated `date` (git's raw format), the import's own
/// time, so a recreated tag matches the one gbp would have made.
pub fn git_tag_upstream_argv(
    tag: &str,
    commit: &str,
    upstream_version: &str,
    sign: bool,
    date: &str,
) -> Vec<String> {
    argv(&[
        "env",
        &format!("GIT_COMMITTER_DATE={date}"),
        "git",
        "tag",
        if sign { "-s" } else { "-a" },
        "-m",
        &format!("Upstream version {upstream_version}"),
        tag,
        commit,
    ])
}

/// `git branch [-f] <branch> <commit>`: create a branch, or with
/// `force` move one (a fast-forward, which the caller checks).
pub fn git_branch_at_argv(branch: &str, commit: &str, force: bool) -> Vec<String> {
    let mut v = argv(&["git", "branch"]);
    if force {
        v.push("-f".to_string());
    }
    v.extend([branch.to_string(), commit.to_string()]);
    v
}

/// `pristine-tar commit <orig> <tag>`, its commit dated `date` (git's
/// raw format) as the upstream import was.
pub fn pristine_tar_commit_argv(orig: &str, tag: &str, date: &str) -> Vec<String> {
    argv(&[
        "env",
        &format!("GIT_AUTHOR_DATE={date}"),
        &format!("GIT_COMMITTER_DATE={date}"),
        "pristine-tar",
        "commit",
        orig,
        tag,
    ])
}

/// `gbp import-orig --no-merge <orig>`: import an upstream tarball onto
/// the upstream branch, with its tag and pristine-tar entry as gbp.conf
/// says, leaving the Debian branch alone.
pub fn gbp_import_orig_no_merge_argv(orig: &str) -> Vec<String> {
    argv(&["gbp", "import-orig", "--no-merge", orig])
}

/// `tar -xf <archive> -C <dir>`.
pub fn tar_extract_argv(archive: &str, dir: &str) -> Vec<String> {
    argv(&["tar", "-xf", archive, "-C", dir])
}

/// `git add -A -f .` of the directory `work_tree` into the index file
/// `index`, the way gbp commits an unpacked tarball (`commit_dir`).
pub fn git_add_tree_argv(git_dir: &str, work_tree: &str, index: &str) -> Vec<String> {
    argv(&[
        "env",
        &format!("GIT_INDEX_FILE={index}"),
        "git",
        "-C",
        work_tree,
        &format!("--git-dir={git_dir}"),
        "--work-tree=.",
        "add",
        "-A",
        "-f",
        ".",
    ])
}

/// `git write-tree` of the index file `index`.
pub fn git_write_tree_argv(git_dir: &str, index: &str) -> Vec<String> {
    argv(&[
        "env",
        &format!("GIT_INDEX_FILE={index}"),
        "git",
        &format!("--git-dir={git_dir}"),
        "write-tree",
    ])
}

/// `git push <remote> <refspec>...` — push several refs in one go.
pub fn git_push_argv(remote: &str, refspecs: &[String]) -> Vec<String> {
    let mut v = argv(&["git", "push", remote]);
    v.extend(refspecs.iter().cloned());
    v
}

/// `git branch --track <branch> <remote>/<branch>` — a local branch
/// for one that exists only on `remote`, as after a plain `git clone`.
pub fn git_branch_track_argv(branch: &str, remote: &str) -> Vec<String> {
    argv(&[
        "git",
        "branch",
        "--track",
        branch,
        &format!("{remote}/{branch}"),
    ])
}

/// `git fetch <remote> <branch>:<branch>` — fast-forward a branch that
/// isn't checked out to `remote`'s; git refuses anything else.
pub fn git_fetch_fast_forward_argv(remote: &str, branch: &str) -> Vec<String> {
    argv(&["git", "fetch", remote, &format!("{branch}:{branch}")])
}

/// `git merge --ff-only <remote>/<branch>` — the same for the branch
/// that is checked out, whose files move with it. `--no-stat`, as a new
/// upstream release changes hundreds of files.
pub fn git_merge_ff_only_argv(remote: &str, branch: &str) -> Vec<String> {
    argv(&[
        "git",
        "merge",
        "--ff-only",
        "--no-stat",
        &format!("{remote}/{branch}"),
    ])
}

/// [`gbp_dch_release_argv`] plus `-N <version>` and a `debian/` path:
/// the new-upstream entry for a release merged from upstream's git,
/// where the version comes from the tag rather than a tarball name.
///
/// The path argument is what keeps upstream's own history out of the
/// changelog. Merging a release tag puts every commit upstream made
/// since the last one onto this branch, and `gbp dch` writes them all
/// up -- on fnlfmt 0.4.0 that was twenty-odd lines of upstream
/// development, grouped by author, where the entry should say "New
/// upstream release" and list the packaging work. gbp's own manual
/// recommends it: "using debian/ is a good choice if upstream uses
/// Git and you don't want the upstream history to end up in
/// debian/changelog". Nothing is lost by it, because a change outside
/// `debian/` on this branch is one `dpkg-source` would refuse anyway.
pub fn gbp_dch_new_upstream_argv(version: &str, urgency: &str) -> Vec<String> {
    let mut a = gbp_dch_release_argv(urgency);
    a.extend(["-N".to_string(), version.to_string(), "debian/".to_string()]);
    a
}

/// `gbp export-orig --pristine-tar --pristine-tar-commit` — generate the
/// orig tarball from the upstream tag (`upstream-tag` in gbp.conf) into
/// `..` and record it on the pristine-tar branch, for a package built
/// from upstream's git rather than a downloaded tarball.
pub fn gbp_export_orig_argv() -> Vec<String> {
    argv(&[
        "gbp",
        "export-orig",
        "--pristine-tar",
        "--pristine-tar-commit",
    ])
}

/// `gbp export-orig` for a package someone else prepared: the orig
/// tarball without a commit to its pristine-tar branch. gbp fails when
/// told to use that branch and it has no entry for the tarball, so
/// `pristine_tar` says whether it has one.
pub fn gbp_export_orig_only_argv(pristine_tar: bool) -> Vec<String> {
    let source = match pristine_tar {
        true => "--pristine-tar",
        false => "--no-pristine-tar",
    };
    argv(&["gbp", "export-orig", source, "--no-pristine-tar-commit"])
}

/// `pbuilder-dist <codename> ../<pkg>_<version>.dsc [--debbuildopts -sa]`
/// — scratch-build the source package in the codename's chroot.
/// `include_orig` makes the build's `.changes` offer the orig tarball,
/// which an upload of those binaries needs when the source package is
/// new to the archive. `since` adds `--debbuildopts -v<version>`, which
/// pbuilder appends to the others, as [`debuild_argv`] does for the
/// source package.
pub fn pbuilder_argv(
    codename: &str,
    dsc_relpath: &str,
    include_orig: bool,
    since: Option<&str>,
) -> Vec<String> {
    let v_opt = since.map(|version| format!("-v{version}"));
    let mut rest = vec![dsc_relpath];
    if include_orig {
        rest.extend(["--debbuildopts", "-sa"]);
    }
    if let Some(v) = &v_opt {
        rest.extend(["--debbuildopts", v.as_str()]);
    }
    pbuilder_dist_argv(codename, &rest)
}

/// `debsign <changes>` — sign a `.changes` pbuilder left unsigned, so
/// the archive accepts the upload. `sign_key` is as for
/// [`debuild_argv`].
pub fn debsign_argv(changes: &str, sign_key: Option<&str>) -> Vec<String> {
    let mut v = argv(&["debsign"]);
    v.extend(sign_key.map(|key| format!("-k{key}")));
    v.push(changes.to_string());
    v
}

/// `pbuilder-dist <codename> create` — build the codename's base
/// chroot the first time (no `~/pbuilder/<codename>-base.tgz` yet).
pub fn pbuilder_create_argv(codename: &str) -> Vec<String> {
    pbuilder_dist_argv(codename, &["create"])
}

/// `pbuilder-dist <codename> update` — refresh an existing base chroot
/// so the build isn't against stale packages.
pub fn pbuilder_update_argv(codename: &str) -> Vec<String> {
    pbuilder_dist_argv(codename, &["update"])
}

/// Path to a build suite's pbuilder base tarball
/// (`~/pbuilder/<codename>-base.tgz`, or
/// `~/pbuilder/backports/<base>-base.tgz` for `<base>-backports`);
/// `None` if `$HOME` is unset.
pub fn pbuilder_base_tgz(codename: &str) -> Option<std::path::PathBuf> {
    let name = backports_chroot_base(codename).unwrap_or(codename);
    pbuilder_folder(codename).map(|dir| dir.join(format!("{name}-base.tgz")))
}

/// The suite `dbranch update` builds against: the one asked for, else
/// unstable for a run that uploads, as the upload goes there and its
/// binaries should be built there, and testing for one that doesn't.
///
/// An upload to experimental builds against unstable too: pbuilder-dist
/// can't make an experimental chroot (debootstrap has no script for it,
/// and experimental holds too few packages to be one on its own).
///
/// `sid` and `unstable` name the same suite, but pbuilder-dist keeps a
/// chroot for each. Either name gives `unstable`, unless `sid`'s is the
/// only chroot there is (`has_chroot` says whether a name has one).
pub fn update_build_suite(
    asked: Option<&str>,
    uploads: bool,
    has_chroot: impl Fn(&str) -> bool,
) -> String {
    let suite = asked.unwrap_or(match uploads {
        true => "unstable",
        false => "testing",
    });
    match suite {
        "sid" | "unstable" if !has_chroot("unstable") && has_chroot("sid") => "sid",
        "sid" => "unstable",
        other => other,
    }
    .to_string()
}

/// `lintian -I <target>...` — lint built artifacts. `-I` surfaces the
/// info-level (`I:`) tags too, not just warnings/errors.
pub fn lintian_argv(targets: &[String]) -> Vec<String> {
    let mut a = vec!["lintian".to_string(), "-I".to_string()];
    a.extend(targets.iter().cloned());
    a
}

/// `git push` — publish the checked-out branch to its already-set
/// upstream (the minimal command once tracking exists).
pub fn push_argv() -> Vec<String> {
    argv(&["git", "push"])
}

/// `git push -u <remote> <branch>` — publish the branch and set its
/// upstream. Used for the first push of a branch with no upstream yet
/// (you can't set tracking beforehand — the remote ref doesn't exist
/// until this push). Later pushes use the plain [`push_argv`].
pub fn push_set_upstream_argv(remote: &str, branch: &str) -> Vec<String> {
    argv(&["git", "push", "-u", remote, branch])
}

/// `git clone --no-checkout -o <remote> <url> <dir>` — clone upstream
/// with itself as remote `remote` (gbp's `-o upstream` convention), not
/// checked out yet so the Debian branch can be started at a tag.
pub fn git_clone_argv(url: &str, remote: &str, dir: &str) -> Vec<String> {
    argv(&["git", "clone", "--no-checkout", "-o", remote, url, dir])
}

/// `git checkout --no-track -b <branch> <start>` — start a branch from
/// a remote-tracking ref *without* tracking it: upstream's packaging
/// branch is a starting point, not where ours is pushed.
pub fn checkout_new_no_track_argv(branch: &str, start_point: &str) -> Vec<String> {
    argv(&["git", "checkout", "--no-track", "-b", branch, start_point])
}

/// `dh_make -p <name>_<version> --createorig` — the skeleton step for a
/// package with no packaging anywhere, printed rather than run (its
/// class, license and copyright answers are the packager's).
/// `--createorig` makes the provisional orig tarball dh_make wants;
/// the first `gbp export-orig` replaces it with the tag-derived one.
pub fn dh_make_argv(name: &str, version: &str) -> Vec<String> {
    let pkg = format!("{name}_{version}");
    argv(&["dh_make", "-p", &pkg, "--createorig"])
}

/// `lrc` — licenserecon, comparing debian/copyright against what
/// `licensecheck` finds in the source. Exits 0 when they agree and
/// non-zero (3, measured) when they disagree about a license.
pub fn lrc_argv() -> Vec<String> {
    argv(&["lrc"])
}

/// `cme check dpkg-copyright` — validate the file against the DEP-5
/// model.
///
/// Reports through its output: it exits 0 after a warning, so what it
/// prints is the finding, but for its `INFO:` lines. Measured on a `Files: debian/*` stanza carrying two
/// `Copyright:` fields: "double entry ... appending value", exit 0.
pub fn cme_check_copyright_argv() -> Vec<String> {
    argv(&["cme", "check", "dpkg-copyright"])
}

/// `cme update dpkg-copyright` — reconcile an existing
/// debian/copyright with the source.
///
/// It rewrites the whole file rather than the disputed field: header
/// order, `Upstream-Contact` layout and the copyright holder lines all
/// move, and the license text is restructured into a standalone
/// paragraph. Correct DEP-5, but not a small diff -- which is why it
/// is offered rather than applied, and lands in a commit of its own.
pub fn cme_update_copyright_argv() -> Vec<String> {
    argv(&["cme", "update", "dpkg-copyright"])
}

/// `dpkg-source --before-build .` / `--after-build .` — apply and
/// unapply `debian/patches` around a step that has to see the source
/// as it ships.
///
/// A 3.0 (quilt) tree keeps its patches unapplied in the packaging
/// repository, so anything reading the source -- a license check, a
/// copyright scan -- reads the unpatched files and misses a fix that
/// is already carried downstream. Both are no-ops for a package with
/// no patches.
pub fn dpkg_source_build_argv(before: bool) -> Vec<String> {
    argv(&[
        "dpkg-source",
        if before {
            "--before-build"
        } else {
            "--after-build"
        },
        ".",
    ])
}

/// The DEP-3 fields to offer as a git commit template, for a patch
/// being written on a `gbp pq` branch.
///
/// quilt's `header -e --dep3` templates every DEP-3 field, which is
/// right when the patch file is what you edit. Here the commit
/// message *becomes* the header -- `gbp pq export` writes `Subject:`
/// and `From:`, which DEP-3 reads as the description and the author
/// -- so templating those again would have the patch say each twice.
/// What is left is what a person forgets.
pub fn dep3_commit_template() -> String {
    // The field lines are quilt's own wording, from `quilt header -e
    // --dep3`, so a packager reads the same text whichever tool put
    // the header there. Three of quilt's lines are left out, because
    // the commit message is not a patch file:
    //
    //   Description / Author  -- `gbp pq export` writes Subject: and
    //     From: from this commit, and DEP-3 reads those as exactly
    //     these two fields. Templating them again has the patch say
    //     each twice.
    //   The `---` and its "follows DEP-3" trailer -- `git am` ends the
    //     message at `---`, so the line survives one export and is
    //     gone after the next import. Measured: a round trip drops it.
    //
    // Commented out, which quilt's are not: a field quilt leaves
    // unedited sits in the patch as a placeholder, while git drops
    // every line still commented.
    ("\n\
      # Subject and From come from this commit, which DEP-3 reads as its\n\
      # Description and Author, so neither is repeated below. Uncomment\n\
      # what applies: a line left commented is dropped by git and cannot\n\
      # reach the patch half filled in.\n\
      #\n\
      # The fields below come verbatim from quilt --dep3; note that per the\n\
      # DEP-3 documentation, Origin is actually optional if Author is set.\n\
      # https://dep-team.pages.debian.net/deps/dep3/\n\
      #\n\
      # Origin: <upstream|backport|vendor|other>, <URL, required except if Author is present>\n\
      # Bug: <URL to the upstream bug report if any, implies patch has been forwarded, optional>\n\
      # Bug-<Vendor>: <URL to the vendor bug report if any, optional>\n\
      # Forwarded: <URL|no|not-needed, useless if you have a Bug field, optional>\n\
      # Applied-Upstream: <version|URL|commit, identifies patches merged upstream, optional>\n\
      # Reviewed-by: <name and email of a reviewer, optional>\n\
      # Last-Update: <YYYY-MM-DD, last update of the meta-information, optional>\n")
        .to_string()
}

/// `sh -c "<line>"` — for the few steps whose real command is a shell
/// line rather than an argv, because it redirects. Shown as what it
/// is, so the narration stays something a reader can paste.
pub fn shell_argv(line: &str) -> Vec<String> {
    argv(&["sh", "-c", line])
}

/// `dfsg-author-check -json` — list the copyright holders the source
/// names, sorted by whether `debian/copyright` names them too.
pub fn author_check_argv() -> Vec<String> {
    argv(&["dfsg-author-check", "-json"])
}

/// `decopy > debian/copyright` — write a DEP-5 copyright from a scan
/// of the source.
///
/// Printed as the shell line it is, because decopy writes the file to
/// stdout; its progress bars go to stderr, so the redirect collects
/// the document alone.
pub fn decopy_shell_line() -> String {
    "decopy > debian/copyright".to_string()
}

/// `decopy -X 'debian/patches/.*' -o <out>` — scan the source for
/// copyright holders, writing the result where it will not land in
/// the source package.
///
/// `debian/patches` is excluded because a patch file carries copies
/// of upstream text, the lines it removes among them, and decopy
/// reads those as copyright statements: on fnlfmt a patch fixing a
/// malformed `Copyright ©` line went on reporting the malformed line,
/// out of its own diff, for as long as the patch existed.
pub fn decopy_scan_argv(out: &str, patched: bool) -> Vec<String> {
    match patched {
        true => argv(&["decopy", "-X", "debian/patches/.*", "-o", out]),
        // decopy warns that an exclusion matched nothing, which on a
        // package with no patches is a puzzle rather than a warning.
        false => argv(&["decopy", "-o", out]),
    }
}

/// The shell line that runs `dh_make` in a tree that already has a
/// `debian/`, as one dbranch has just put a gbp.conf in.
///
/// `dh_make` refuses outright when the directory is there -- "You
/// already have a debian/ subdirectory in the source tree. dh_make
/// will not try to overwrite anything." -- and emptying it is not
/// enough, because the check is on the directory itself. So gbp.conf
/// steps aside, the directory goes, and both come back afterwards.
pub fn dh_make_shell_line(name: &str, version: &str) -> String {
    format!(
        "mv debian/gbp.conf . && rmdir debian && {} && mv gbp.conf debian/",
        dh_make_argv(name, version).join(" ")
    )
}

/// `git remote add <name> <url>`.
pub fn git_remote_add_argv(name: &str, url: &str) -> Vec<String> {
    argv(&["git", "remote", "add", name, url])
}

/// `glab api --hostname <host> namespaces?search=<ns>` — look a
/// namespace (user or group) up by path, for its id.
pub fn glab_namespace_argv(host: &str, namespace: &str) -> Vec<String> {
    argv(&[
        "glab",
        "api",
        "--hostname",
        host,
        &format!("namespaces?search={namespace}"),
    ])
}

/// The id of the namespace whose `full_path` is exactly `namespace` in
/// a `namespaces?search=` listing (the search is a substring match).
pub fn namespace_id(json: &str, namespace: &str) -> Option<i64> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.as_array()?
        .iter()
        .find(|n| n.get("full_path").and_then(|p| p.as_str()) == Some(namespace))
        .and_then(|n| n.get("id")?.as_i64())
}

/// `glab api --hostname <host> -X POST projects -f name=… -f path=…
/// -f namespace_id=… -f visibility=public -f ci_config_path=…` —
/// create a public project with its CI config path preset, so the
/// first push of a branch carrying that file already runs a pipeline.
pub fn glab_create_project_argv(
    host: &str,
    name: &str,
    namespace_id: &str,
    ci_config_path: &str,
) -> Vec<String> {
    argv(&[
        "glab",
        "api",
        "--hostname",
        host,
        "-X",
        "POST",
        "projects",
        "-f",
        &format!("name={name}"),
        "-f",
        &format!("path={name}"),
        "-f",
        &format!("namespace_id={namespace_id}"),
        "-f",
        "visibility=public",
        "-f",
        &format!("ci_config_path={ci_config_path}"),
    ])
}

/// A created project's `ssh_url_to_repo` from the API's JSON.
pub fn project_ssh_url(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(v.get("ssh_url_to_repo")?.as_str()?.to_string())
}

/// `mr -c <mrconfig> config <section> checkout=<cmd> update=<cmd>` —
/// register a repository with myrepos. `section` is the directory
/// relative to the mrconfig's own directory.
pub fn mr_config_argv(mrconfig: &str, section: &str, checkout: &str, update: &str) -> Vec<String> {
    argv(&[
        "mr",
        "-c",
        mrconfig,
        "config",
        section,
        &format!("checkout={checkout}"),
        &format!("update={update}"),
    ])
}

/// `git push <remote> tag <tag>` — push one tag by name (the explicit
/// form, so a branch of the same name is never meant).
pub fn push_tag_argv(remote: &str, tag: &str) -> Vec<String> {
    argv(&["git", "push", remote, "tag", tag])
}

/// The upstream part of a Debian version: no epoch, no revision
/// (`1:0.3.1-1` → `0.3.1`; a native `0.3.1` stays).
pub fn upstream_version(version: &str) -> &str {
    let v = version.split_once(':').map(|(_, v)| v).unwrap_or(version);
    v.rsplit_once('-').map(|(u, _)| u).unwrap_or(v)
}

/// `git fetch --tags <remote>` — bring in upstream's release tags.
pub fn git_fetch_tags_argv(remote: &str) -> Vec<String> {
    argv(&["git", "fetch", "--tags", remote])
}

/// The repository name a git URL clones into by default: the last path
/// segment without `.git` (`https://h/g/thing.git` → `thing`,
/// `git@h:g/thing` → `thing`, `/tmp/thing.git` → `thing`).
pub fn repo_name_from_url(url: &str) -> String {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or(url);
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// `git config <key> <value>` — e.g. record a new branch's chosen
/// remote as `branch.<b>.pushRemote` so later stages need not ask.
pub fn git_config_argv(key: &str, value: &str) -> Vec<String> {
    argv(&["git", "config", key, value])
}

/// `dput [<target>] <changes>` — upload a `.changes` to its archive.
/// `Some(target)` is a dput host (e.g. `mentors`, `ftp-master`) or a
/// PPA (`ppa:<user>/<name>`, see [`ppa_target`]); `None` omits the
/// target so dput uses its configured default (the Debian archive) —
/// used by the Debian-branch `update` flow.
pub fn dput_argv(target: Option<&str>, changes: &str) -> Vec<String> {
    dput_delayed_argv(target, None, changes)
}

/// `dput [--delayed <days>] [<target>] <changes>` — upload, to the
/// `DELAYED/<days>` queue when `days` is given. The long form of `-e`
/// (dput and dput-ng both take either), so the printed command says
/// what it does.
pub fn dput_delayed_argv(target: Option<&str>, days: Option<u8>, changes: &str) -> Vec<String> {
    let mut v = argv(&["dput"]);
    if let Some(days) = days {
        v.extend(["--delayed".to_string(), days.to_string()]);
    }
    v.extend(target.map(str::to_string));
    v.push(changes.to_string());
    v
}

/// The dput host for Debusine uploads. Its dput-ng profile ships in
/// debusine-client (`/usr/share/dput-ng/profiles/debusine.debian.net.json`).
pub const DEBUSINE_HOST: &str = "debusine.debian.net";

/// A Debusine personal-repository workspace: `r-<name>-<project>`
/// (wiki.debian.org/DebusineDebianNet#Repositories). `name` is the
/// repository owner's Debusine name, `project` the source package.
pub fn debusine_workspace(name: &str, project: &str) -> String {
    format!("r-{name}-{project}")
}

/// A personal repository's publish workflow:
/// `publish-to-<suite>-<project>`. The suite is the *base* release the
/// repository serves — `sid` for unstable, `trixie` for a trixie
/// backport (the wiki's `~bpo13+1` example publishes to `trixie`, not
/// `trixie-backports`).
pub fn debusine_workflow(suite: &str, project: &str) -> String {
    format!("publish-to-{suite}-{project}")
}

/// The scope debusine.debian.net keeps Debian work in; personal
/// repositories are child workspaces of its `developers` workspace.
pub const DEBUSINE_SCOPE: &str = "debian";

/// The wiki page describing personal repositories: naming, the
/// `create-repository` workflow and `archive suite create`.
pub const DEBUSINE_WIKI: &str = "https://wiki.debian.org/DebusineDebianNet#Repositories";

/// A workspace's page on the instance (`https://debusine.debian.net/
/// debian/r-<name>-<project>/`), whose HTTP status says whether the
/// workspace exists — dput cannot create one.
pub fn debusine_workspace_url(workspace: &str) -> String {
    format!("https://{DEBUSINE_HOST}/{DEBUSINE_SCOPE}/{workspace}/")
}

/// A workflow template's page in a workspace
/// (`…/<workspace>/workflow-template/<name>/`): 200 means the
/// `publish-to-` workflow dput will name exists, which is the whole of
/// what an upload needs.
pub fn debusine_workflow_template_url(workspace: &str, workflow: &str) -> String {
    format!("https://{DEBUSINE_HOST}/{DEBUSINE_SCOPE}/{workspace}/workflow-template/{workflow}/")
}

/// `curl -s -o /dev/null -w %{http_code} <url>` — just the HTTP status
/// of a URL, for an existence check.
pub fn http_status_argv(url: &str) -> Vec<String> {
    argv(&["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", url])
}

/// The `create-repository` workflow's input: the suffix of the
/// workspace it creates (`r-<suffix>`), as the YAML the client reads
/// from stdin.
pub fn debusine_create_repository_data(workspace: &str) -> String {
    let suffix = workspace.strip_prefix("r-").unwrap_or(workspace);
    format!("suffix: \"{suffix}\"\n")
}

/// `debusine workflow start --workspace developers --data -
/// create-repository` — create the personal repository workspace
/// (its suffix arrives on stdin, see
/// [`debusine_create_repository_data`]). From the wiki's recipe.
pub fn debusine_create_repository_argv() -> Vec<String> {
    argv(&[
        "debusine",
        "workflow",
        "start",
        "--workspace",
        "developers",
        "--data",
        "-",
        "create-repository",
    ])
}

/// A personal repository's suite name, `<suite>-<project>` (the wiki
/// recommends the base Debian suite plus an own suffix), whose publish
/// workflow is then [`debusine_workflow`].
pub fn debusine_suite(suite: &str, project: &str) -> String {
    format!("{suite}-{project}")
}

/// `debusine archive suite create --workspace <ws> --architecture all
/// --architecture amd64 --architecture arm64 --base-workflow-template
/// upload-to-<dist> <suite>` — create the suite in a personal
/// repository, which also creates its `publish-to-<suite>` workflow
/// template from the shared `upload-to-*` one (`unstable` for `sid`,
/// else the suite's own name).
pub fn debusine_create_suite_argv(workspace: &str, base_suite: &str, suite: &str) -> Vec<String> {
    let dist = if base_suite == "sid" {
        "unstable"
    } else {
        base_suite
    };
    let template = format!("upload-to-{dist}");
    argv(&[
        "debusine",
        "archive",
        "suite",
        "create",
        "--workspace",
        workspace,
        "--architecture",
        "all",
        "--architecture",
        "amd64",
        "--architecture",
        "arm64",
        "--base-workflow-template",
        &template,
        suite,
    ])
}

/// `dput -O debusine_workspace=<ws> -O debusine_workflow=<wf>
/// debusine.debian.net <changes>` — upload to a Debusine personal
/// repository. The `-O` overrides replace the profile's defaults (the
/// shared `developers` workspace and its distribution-derived
/// `upload-to-*` workflow) with the personal repository's names.
pub fn dput_debusine_argv(workspace: &str, workflow: &str, changes: &str) -> Vec<String> {
    argv(&[
        "dput",
        "-O",
        &format!("debusine_workspace={workspace}"),
        "-O",
        &format!("debusine_workflow={workflow}"),
        DEBUSINE_HOST,
        changes,
    ])
}

/// `curl -sfG <launchpad-archive> --data-urlencode …` — query the
/// Launchpad API for published source packages named `source` in
/// `ppa:<owner>/<ppa>`. `-f` makes a missing PPA (HTTP 404) a non-zero
/// exit (no body), distinct from a real `{"total_size": 0}` answer. Used
/// to pre-flight a PPA upload: catch a wrong/typo'd `--ppa` before dput.
pub fn launchpad_sources_argv(owner: &str, ppa: &str, source: &str) -> Vec<String> {
    argv(&[
        "curl",
        "-sfG",
        &format!("https://api.launchpad.net/1.0/~{owner}/+archive/ubuntu/{ppa}"),
        "--data-urlencode",
        "ws.op=getPublishedSources",
        "--data-urlencode",
        "exact_match=true",
        "--data-urlencode",
        &format!("source_name={source}"),
    ])
}

/// The `total_size` from a Launchpad `getPublishedSources` JSON response
/// — the number of published source-package entries matching the query.
/// `None` when the body isn't the expected JSON (e.g. curl failed, or a
/// 404 "no such PPA" page), which the caller treats as "couldn't
/// verify" rather than "zero".
pub fn published_source_count(json: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .get("total_size")?
        .as_u64()
}

/// `glab ci list --sha <sha> -F json` — list the CI pipeline(s) for an
/// exact commit, as JSON. dbranch polls this (see [`crate::rebuild`])
/// to watch the pipeline for the commit it just pushed: targeting the
/// SHA dodges the post-push race where `glab ci status -b <branch>`
/// would report the *previous* commit's pipeline (the new one not yet
/// created), and dodges `--live`, which needs a TTY and won't wait
/// unattended. glab finds the GitLab host/project from the git remote
/// itself (e.g. salsa.debian.org). Run with stdin on `/dev/null` (see
/// [`crate::ui::Ui::run_query`]).
pub fn glab_ci_list_sha_argv(project: &GitLabProject, sha: &str) -> Vec<String> {
    argv(&[
        "glab",
        "ci",
        "list",
        "-R",
        &project.url,
        "--sha",
        sha,
        "-F",
        "json",
    ])
}

/// The GitLab project behind a git remote, for pointing glab at it
/// explicitly (`-R <url>` for `glab ci`, `--hostname` + the encoded
/// project path for `glab api`). Left to guess among several remotes
/// glab prefers `origin`, which is wrong when the branch lives on a
/// fork.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLabProject {
    /// The remote URL as configured.
    pub url: String,
    /// The GitLab host (`salsa.debian.org`).
    pub host: String,
    /// The project path (`group/sub/repo`, no `.git`).
    pub path: String,
}

impl GitLabProject {
    /// Parse a remote URL — scp-like (`git@host:group/repo.git`),
    /// `ssh://[user@]host[:port]/group/repo.git` or
    /// `https://[user@]host/group/repo.git`. `None` without a host or
    /// a path.
    pub fn from_remote_url(url: &str) -> Option<Self> {
        let (scheme, rest) = match url.split_once("://") {
            Some((s, r)) => (Some(s), r),
            None => (None, url),
        };
        let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
        let host_end = rest.find(['/', ':'])?;
        let host = &rest[..host_end];
        let mut path = &rest[host_end + 1..];
        // With a scheme, a `:` after the host starts a port, not the path.
        if scheme.is_some() && rest.as_bytes()[host_end] == b':' {
            path = path.split_once('/').map(|(_, p)| p)?;
        }
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        (!host.is_empty() && !path.is_empty()).then(|| Self {
            url: url.to_string(),
            host: host.to_string(),
            path: path.to_string(),
        })
    }

    /// The project's REST id: its path with `/` percent-encoded.
    fn api_id(&self) -> String {
        self.path.replace('/', "%2F")
    }
}

/// `glab api --hostname <host> <endpoint>` against `project`'s host.
fn glab_api_argv(project: &GitLabProject, endpoint: &str) -> Vec<String> {
    argv(&["glab", "api", "--hostname", &project.host, endpoint])
}

/// `glab mr list -R <project> --source-branch <branch> -F json` — the
/// open merge requests a branch is the source of, in that project.
/// GitLab filters by branch name across forks, so a fork's branch is
/// found from the team project it targets.
pub fn glab_mr_list_argv(project: &GitLabProject, branch: &str) -> Vec<String> {
    argv(&[
        "glab",
        "mr",
        "list",
        "-R",
        &project.url,
        "--source-branch",
        branch,
        "-F",
        "json",
    ])
}

/// `glab mr note create <iid> -R <project> -m <message>` — comment on a
/// merge request. `create` is the current form; glab releases without
/// it take the deprecated `glab mr note <iid> -m`, which `create: false`
/// gives (see [`glab_has_note_create`]). `iid` is a merge request's
/// number, or a placeholder in a dry run.
pub fn glab_mr_note_argv(
    project: &GitLabProject,
    iid: &str,
    message: &str,
    create: bool,
) -> Vec<String> {
    let mut v = argv(&["glab", "mr", "note"]);
    if create {
        v.push("create".to_string());
    }
    v.extend(argv(&[iid, "-R", &project.url, "-m", message]));
    v
}

/// `glab api --hostname <host> --paginate <project>/merge_requests/<iid>/notes`
/// — a merge request's notes, through the API, which old and new glab
/// releases alike can call (`glab mr note list` is new and experimental).
pub fn glab_mr_notes_argv(project: &GitLabProject, iid: u64) -> Vec<String> {
    let endpoint = format!(
        "projects/{}/merge_requests/{iid}/notes?per_page=100",
        project.api_id()
    );
    argv(&[
        "glab",
        "api",
        "--hostname",
        &project.host,
        "--paginate",
        &endpoint,
    ])
}

/// Whether any note in `glab api` notes output starts with `prefix`
/// as a whole: what follows is the end, a space, a comma, or a final
/// `.`, so the prefix for version `1-1.1` doesn't match a note for
/// `1-1.10`. The output can be several JSON arrays, one per page.
pub fn notes_start_with(json: &str, prefix: &str) -> bool {
    let whole = |body: &str| {
        body.trim().strip_prefix(prefix).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with([' ', ','])
                || (rest.starts_with('.') && rest[1..].starts_with(char::is_whitespace))
                || rest == "."
        })
    };
    serde_json::Deserializer::from_str(json)
        .into_iter::<serde_json::Value>()
        .map_while(Result::ok)
        .filter_map(|page| page.as_array().cloned())
        .flatten()
        .any(|note| note.get("body").and_then(|b| b.as_str()).is_some_and(whole))
}

/// `glab mr note --help` — lists `create` among its commands where
/// glab has it (1.93.0 and later).
pub fn glab_mr_note_help_argv() -> Vec<String> {
    argv(&["glab", "mr", "note", "--help"])
}

/// Whether `glab mr note --help` lists a `create` command. Asking
/// `glab mr note create --help` instead would not tell: an older glab
/// takes `create` as a merge request and prints `mr note`'s help.
pub fn glab_has_note_create(help: &str) -> bool {
    help.lines()
        .map(str::trim_start)
        .any(|l| l == "create" || l.starts_with("create "))
}

/// An open merge request, from `glab mr list -F json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenMr {
    pub iid: u64,
    pub web_url: String,
    /// The head commit of its source branch.
    pub sha: String,
}

/// The merge requests in `glab mr list -F json` output; empty when the
/// JSON is empty or unparseable.
pub fn open_mrs(json: &str) -> Vec<OpenMr> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|mr| {
            Some(OpenMr {
                iid: mr.get("iid")?.as_u64()?,
                web_url: mr.get("web_url")?.as_str()?.to_string(),
                sha: mr.get("sha")?.as_str()?.to_string(),
            })
        })
        .collect()
}

/// One CI pipeline's identity and state, parsed from glab's JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineInfo {
    pub id: i64,
    pub status: String,
    pub web_url: String,
}

/// The most recent pipeline from `glab ci list ... -F json` output
/// (the list is newest-first). `None` if the JSON is empty/unparseable
/// — i.e. no pipeline exists for the commit yet.
pub fn latest_pipeline(json: &str) -> Option<PipelineInfo> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let first = value.as_array()?.first()?;
    Some(PipelineInfo {
        id: first.get("id")?.as_i64()?,
        status: first.get("status")?.as_str()?.to_string(),
        web_url: first
            .get("web_url")
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string(),
    })
}

/// `glab api projects/<project>/pipelines/<id>/jobs?per_page=100` —
/// list a pipeline's jobs as raw API JSON; `per_page=100` avoids
/// needing pagination for any realistic pipeline. Used to report
/// per-job progress while watching (see [`crate::rebuild`]).
pub fn glab_pipeline_jobs_argv(project: &GitLabProject, pipeline_id: i64) -> Vec<String> {
    let endpoint = format!(
        "projects/{}/pipelines/{pipeline_id}/jobs?per_page=100",
        project.api_id()
    );
    glab_api_argv(project, &endpoint)
}

/// `glab api projects/<project>/jobs/<id>/trace` — a CI job's log, read
/// to tell a script that failed on salsa or the network from one that
/// failed in what it builds or tests ([`infrastructure_log_line`]).
pub fn glab_job_trace_argv(project: &GitLabProject, job_id: i64) -> Vec<String> {
    let endpoint = format!("projects/{}/jobs/{job_id}/trace", project.api_id());
    glab_api_argv(project, &endpoint)
}

/// `glab ci retry <job-id> -R <project>` — rerun one failed CI job in
/// its pipeline. GitLab reruns the later-stage jobs it had skipped
/// along with it.
pub fn glab_ci_retry_argv(project: &GitLabProject, job_id: i64) -> Vec<String> {
    argv(&[
        "glab",
        "ci",
        "retry",
        &job_id.to_string(),
        "-R",
        &project.url,
    ])
}

/// One CI job's identity and state, parsed from glab's jobs JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobInfo {
    pub id: i64,
    pub name: String,
    pub stage: String,
    pub status: String,
    /// GitLab's `failure_reason` for a failed job (`script_failure`,
    /// `runner_system_failure`, …); empty otherwise.
    pub failure_reason: String,
    /// Whether the job may fail without failing the pipeline.
    pub allow_failure: bool,
    /// For a `script_failure`, the line of its log that puts the
    /// failure on salsa or the network ([`infrastructure_log_line`]).
    /// Filled in only when the watch reads the log, before offering a
    /// retry.
    pub log_evidence: Option<String>,
}

/// Whether GitLab's `failure_reason` for a job puts the failure on the
/// CI infrastructure rather than on the job's own script, so that
/// running it again can pass. `script_failure`, a build or test that
/// failed, is not one, and neither is `job_execution_timeout`, which a
/// hanging test also causes. A runner that cannot pull the job's image
/// (salsa's registry answering 503) reports `runner_system_failure`.
pub fn is_infrastructure_failure(reason: &str) -> bool {
    matches!(
        reason,
        "api_failure"
            | "data_integrity_failure"
            | "runner_system_failure"
            | "scheduler_failure"
            | "stuck_or_timeout_failure"
            | "unknown_failure"
    )
}

/// The line of a failed job's log that shows its script failed on
/// salsa or the network rather than in what it builds or tests, if
/// there is one: a git fetch cut off with a 50x (salsa-ci's `gbp pull`
/// on 2026-12-23), salsa's busy page, or apt unable to reach or resolve
/// a mirror. Only the output of the command the script stopped at is
/// read, the last `$ …` the log echoes in GitLab's command color before
/// the after-script, all its lines, and
/// only when that command fetches ([`is_fetch_command`]): a build or
/// test that fails offline prints the same errors. The line is
/// returned without the API's timestamp prefix and colors.
pub fn infrastructure_log_line(trace: &str) -> Option<String> {
    let parts: Vec<LogPart> = trace.lines().flat_map(log_parts).collect();
    let end = parts
        .iter()
        .position(|p| {
            let l = &p.text;
            (l.starts_with("section_end:") && l.ends_with(":step_script"))
                || (l.starts_with("section_start:") && l.contains(":after_script"))
                || l == "Running after_script"
        })
        .unwrap_or(parts.len());
    let start = parts[..end].iter().rposition(|p| p.command_start)?;
    // The command runs on to the line GitLab closes its color on.
    let last = (start..end)
        .find(|&i| parts[i].command_end)
        .unwrap_or(start);
    let command: Vec<&str> = parts[start..=last]
        .iter()
        .map(|p| p.text.as_str())
        .collect();
    if !is_fetch_command(&command.join(" ")) {
        return None;
    }
    parts[last + 1..end]
        .iter()
        .map(|p| &p.text)
        .find(|l| is_infrastructure_log_line(l))
        .cloned()
}

/// Whether a job failed on the CI infrastructure: by GitLab's
/// `failure_reason` ([`is_infrastructure_failure`]), or a
/// `script_failure` whose log shows salsa or the network failed it.
pub fn fails_on_infrastructure(job: &JobInfo) -> bool {
    is_infrastructure_failure(&job.failure_reason)
        || (job.failure_reason == "script_failure" && job.log_evidence.is_some())
}

/// Parse the jobs array from `glab api .../jobs`, sorted by id
/// (ascending ≈ stage/creation order, for readable progress output).
/// Empty on unparseable/empty input.
pub fn parse_jobs(json: &str) -> Vec<JobInfo> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    let mut jobs: Vec<JobInfo> = array
        .iter()
        .filter_map(|j| {
            Some(JobInfo {
                id: j.get("id")?.as_i64()?,
                name: j.get("name")?.as_str()?.to_string(),
                stage: j
                    .get("stage")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                status: j.get("status")?.as_str()?.to_string(),
                failure_reason: j
                    .get("failure_reason")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                allow_failure: j
                    .get("allow_failure")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false),
                log_evidence: None,
            })
        })
        .collect();
    jobs.sort_by_key(|j| j.id);
    jobs
}

/// Where Salsa's README recommends pointing a project's CI config path,
/// and the file dbranch creates / adjusts on a rebuild branch.
pub const SALSA_CI_PATH: &str = "debian/salsa-ci.yml";

/// `glab api projects/<project>` — the project's settings as JSON,
/// read for its `ci_config_path`.
pub fn glab_project_argv(project: &GitLabProject) -> Vec<String> {
    glab_api_argv(project, &format!("projects/{}", project.api_id()))
}

/// `glab api -X PUT projects/<project> -f ci_config_path=<path>` — point
/// the project's CI config path at `path`. Needs Maintainer there.
pub fn glab_set_ci_config_path_argv(project: &GitLabProject, path: &str) -> Vec<String> {
    let endpoint = format!("projects/{}", project.api_id());
    let field = format!("ci_config_path={path}");
    argv(&[
        "glab",
        "api",
        "--hostname",
        &project.host,
        "-X",
        "PUT",
        &endpoint,
        "-f",
        &field,
    ])
}

/// The project's `ci_config_path` from `glab api projects/:id` JSON;
/// `None` when unset (`null` / empty — GitLab then looks for a root
/// `.gitlab-ci.yml`, so a Salsa project runs nothing) or on junk.
pub fn ci_config_path(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let path = v.get("ci_config_path")?.as_str()?.trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// Whether a pipeline status is terminal (the pipeline has finished);
/// the complement of the in-progress states glab keeps polling
/// through. Mirrors GitLab's pipeline status vocabulary.
pub fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "success" | "failed" | "canceled" | "skipped" | "manual"
    )
}

/// The host of a git remote URL — scp-like (`git@host:path`),
/// `ssh://[user@]host/path`, or `https://[user@]host/path` →
/// `host`. `None` if it can't be parsed.
pub fn host_from_remote_url(url: &str) -> Option<String> {
    // Drop any `scheme://` prefix; scp-like URLs have none.
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    // Drop `user@` (or `git@`) credentials before the host.
    let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
    // The host runs up to the first `/` (path) or `:` (scp path/port).
    let host: String = rest
        .chars()
        .take_while(|c| *c != '/' && *c != ':')
        .collect();
    (!host.is_empty()).then_some(host)
}

/// The gbp-style commit subject for a changelog release commit.
pub fn changelog_commit_message(version: &str) -> String {
    format!("Update changelog for {version} release")
}

/// One part of a trace line, as the job page shows it.
struct LogPart {
    /// Without ANSI colors, trimmed.
    text: String,
    /// Whether GitLab echoes a script command here, in its command
    /// color (`ESC[32;1m$ …`): output that only looks like one, a test
    /// printing `$ git fetch`, is not colored so.
    command_start: bool,
    /// Whether the command color closes here (`…ESC[0;m`), on the last
    /// line of a command echoed over several.
    command_end: bool,
}

/// A trace line without the trace API's `<timestamp> <stream>` prefix,
/// split at each carriage return (GitLab puts a section marker and the
/// text after it on one line, `\r` between them), empty parts left out.
fn log_parts(line: &str) -> Vec<LogPart> {
    without_trace_prefix(line)
        .split('\r')
        .filter_map(|raw| {
            let text = without_ansi(raw).trim().to_string();
            if text.is_empty() {
                return None;
            }
            let mut colored = raw.trim_start();
            while let Some(rest) = colored.strip_prefix("\u{1b}[0K") {
                colored = rest;
            }
            Some(LogPart {
                command_start: colored.starts_with("\u{1b}[32;1m$ "),
                command_end: raw.trim_end().ends_with("\u{1b}[0;m"),
                text,
            })
        })
        .collect()
}

/// The text of a trace line's parts ([`log_parts`]).
#[cfg(test)]
fn plain_log_lines(line: &str) -> Vec<String> {
    log_parts(line).into_iter().map(|p| p.text).collect()
}

/// A trace line without its `2026-12-23T22:29:30.754425Z 01E ` prefix:
/// a timestamp, then the stream (01, stdout O or stderr E, `+` for a
/// continued line), which may run into the text.
fn without_trace_prefix(line: &str) -> &str {
    let Some((stamp, rest)) = line.split_once(' ') else {
        return line;
    };
    if !(stamp.len() > 20 && stamp.ends_with('Z') && stamp.as_bytes()[10] == b'T') {
        return line;
    }
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    match rest[digits..].strip_prefix(['O', 'E']) {
        Some(text) if digits > 0 => text.strip_prefix('+').unwrap_or(text),
        _ => rest,
    }
}

/// `text` without ANSI escape sequences (ESC `[` parameters, then a
/// final letter).
pub(crate) fn without_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Whether a script command, as the log echoes it (`$ gbp pull …`),
/// only fetches from salsa or a mirror: git, gbp, or apt updating or
/// installing packages. Every command of a compound one must
/// (`apt-get update && eatmydata apt-get upgrade -y`), since one that
/// goes on to build or test prints its errors under the same `$ …`.
fn is_fetch_command(command: &str) -> bool {
    let command = command.strip_prefix("$ ").unwrap_or(command);
    command
        .split(['&', '|', ';'])
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .all(|c| {
            let mut words = c.split_whitespace().peekable();
            while words
                .next_if(|w| ["eatmydata", "sudo"].contains(w))
                .is_some()
            {}
            let c = words.collect::<Vec<_>>().join(" ");
            FETCH_COMMANDS.iter().any(|f| c.starts_with(f))
        })
}

/// The commands [`is_fetch_command`] takes as fetching, as they begin.
const FETCH_COMMANDS: [&str; 11] = [
    "gbp pull",
    "git fetch",
    "git clone",
    "git pull",
    "apt-get update",
    "apt-get upgrade",
    "apt-get install",
    "apt-get dist-upgrade",
    "apt update",
    "apt upgrade",
    "apt install",
];

/// Whether one plain log line is salsa or the network failing a job's
/// script. Each pattern is git's, curl's or apt's message for a server
/// error or an unreachable host, or salsa's busy page; a test or build
/// failure prints none of them.
fn is_infrastructure_log_line(line: &str) -> bool {
    let l = line.to_lowercase();
    // git over HTTP: "error: RPC failed; HTTP 504 curl 22 The requested
    // URL returned error: 504", then "fatal: expected 'packfile'".
    l.contains("rpc failed; http 5")
        || l
            .split("the requested url returned error: ")
            .skip(1)
            .any(starts_with_5xx)
        || l.contains("fatal: expected 'packfile'")
        || l.contains("the site is busy right now")
        || l.contains("could not resolve host")
        || l.contains("temporary failure resolving")
        // apt: "E: Failed to fetch <url>  503  Service Unavailable". Its
        // "W:" form is a warning apt carries on after.
        || (l.starts_with("e: failed to fetch") && l.split_whitespace().any(starts_with_5xx))
}

/// Whether `s` starts with a three-digit 5xx HTTP status.
fn starts_with_5xx(s: &str) -> bool {
    let code: Vec<char> = s.chars().take(4).collect();
    code.len() >= 3
        && code[0] == '5'
        && code[1..3].iter().all(char::is_ascii_digit)
        && code.get(3).is_none_or(|c| !c.is_ascii_digit())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn codename_strips_namespace() {
        assert_eq!(codename_from_branch("ubuntu/questing"), "questing");
        assert_eq!(codename_from_branch("noble"), "noble");
        assert_eq!(codename_from_branch("ubuntu/resolute"), "resolute");
    }

    #[test]
    fn import_already_done_matches_only_the_tag_message() {
        // The upstream-tag-exists abort: recoverable.
        assert!(import_already_done(
            "gbp:error: Upstream tag 'upstream/0_20260612' already exists"
        ));
        // Case-insensitive.
        assert!(import_already_done("UPSTREAM TAG 'x' ALREADY EXISTS\n"));
        // A failed download also says "already exists" but is a real
        // error — must NOT be treated as already-imported.
        assert!(!import_already_done(
            "gbp:error: Failed to download https://e/x.tar.gz: ../x.tar.gz already exists"
        ));
        // Other unrelated failures.
        assert!(!import_already_done(
            "gbp:error: uscan failed: no watch file"
        ));
        assert!(!import_already_done(""));
    }

    #[test]
    fn debian_tag_format_uses_branch_namespace() {
        assert_eq!(debian_tag_format("ubuntu/questing"), "ubuntu/%(version)s");
        // No namespace → default to `ubuntu`.
        assert_eq!(debian_tag_format("noble"), "ubuntu/%(version)s");
    }

    #[test]
    fn ppa_branches_excludes_listed() {
        let all: Vec<String> = [
            "master",
            "upstream",
            "pristine-tar",
            "noble",
            "ubuntu/questing",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let exclude: Vec<String> = ["master", "upstream", "pristine-tar"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            ppa_branches(&all, &exclude),
            vec!["noble", "ubuntu/questing"]
        );
    }

    #[test]
    fn dsc_filename_drops_epoch() {
        assert_eq!(
            dsc_filename("damo", "3.2.8-1~questing+1"),
            "damo_3.2.8-1~questing+1.dsc"
        );
        assert_eq!(
            dsc_filename("damo", "1:3.2.8-1~questing+1"),
            "damo_3.2.8-1~questing+1.dsc"
        );
    }

    #[test]
    fn changes_includes_orig_reads_the_files_stanza() {
        // A `-sa` upload: the orig tarball is offered alongside the
        // .dsc and the debian tarball.
        let full = "Files:\n \
                    a1 12 devel optional damo_3.2.8-1~questing+1.dsc\n \
                    b2 34 devel optional damo_3.2.8.orig.tar.gz\n \
                    c3 56 devel optional damo_3.2.8-1~questing+1.debian.tar.xz\n";
        assert!(changes_includes_orig(full));
        // A `-si`/`-sd` upload of a later revision: no orig on offer,
        // which an archive that doesn't already have it will reject.
        let diff_only = "Files:\n \
                         a1 12 devel optional damo_3.2.8-1~questing+1.dsc\n \
                         c3 56 devel optional damo_3.2.8-1~questing+1.debian.tar.xz\n";
        assert!(!changes_includes_orig(diff_only));
    }

    #[test]
    fn changes_filename_and_dput_and_ppa() {
        assert_eq!(
            changes_filename("damo", "1:3.2.8-1~questing+1"),
            "damo_3.2.8-1~questing+1_source.changes"
        );
        assert_eq!(ppa_target("michel/sugarjar"), "ppa:michel/sugarjar");
        // A leading `ppa:` is tolerated, not doubled.
        assert_eq!(ppa_target("ppa:michel/sugarjar"), "ppa:michel/sugarjar");
        assert_eq!(
            dput_argv(Some("ppa:michel/sugarjar"), "../damo_1_source.changes"),
            ["dput", "ppa:michel/sugarjar", "../damo_1_source.changes"]
        );
        // No target → dput's configured default (Debian archive).
        assert_eq!(
            dput_argv(None, "../damo_1_source.changes"),
            ["dput", "../damo_1_source.changes"]
        );
        let team =
            GitLabProject::from_remote_url("https://salsa.debian.org/deflate-team/libdeflate.git")
                .unwrap();
        assert_eq!(
            glab_mr_list_argv(&team, "fix-ftbfs"),
            [
                "glab",
                "mr",
                "list",
                "-R",
                "https://salsa.debian.org/deflate-team/libdeflate.git",
                "--source-branch",
                "fix-ftbfs",
                "-F",
                "json"
            ]
        );
        assert_eq!(
            glab_mr_note_argv(&team, "7", "Uploaded.", true)[..5],
            ["glab", "mr", "note", "create", "7"]
        );
        assert_eq!(glab_mr_note_help_argv(), ["glab", "mr", "note", "--help"]);
        assert_eq!(
            glab_mr_notes_argv(&team, 7),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "--paginate",
                "projects/deflate-team%2Flibdeflate/merge_requests/7/notes?per_page=100"
            ]
        );
        let pages = r#"[{"body": "LGTM"}][{"body": "Uploaded as x 1-1.1 to DELAYED/2."}]"#;
        assert!(notes_start_with(pages, "Uploaded as x 1-1.1"));
        assert!(!notes_start_with(pages, "Uploaded as x 1-1.2"));
        assert!(!notes_start_with("", "Uploaded"));
        // A longer version that starts with this one is another upload.
        let later = r#"[{"body": "Uploaded as x 1-1.10 to DELAYED/2."}]"#;
        assert!(!notes_start_with(later, "Uploaded as x 1-1.1"));
        assert!(notes_start_with(later, "Uploaded as x 1-1.10"));
        for body in ["Uploaded as x 1-1.1.", "Uploaded as x 1-1.1, closing y."] {
            let page = format!(r#"[{{"body": "{body}"}}]"#);
            assert!(notes_start_with(&page, "Uploaded as x 1-1.1"), "{body}");
        }
        assert!(glab_has_note_create(
            "  COMMANDS\n    create [<id> | <branch>] [--flags]   Create a comment\n"
        ));
        assert!(!glab_has_note_create(
            "Add a comment or note to merge request\n\nUSAGE\n  glab mr note [<id> | <branch>] [flags]\n"
        ));
        assert_eq!(
            glab_mr_note_argv(&team, "7", "Uploaded.", false),
            [
                "glab",
                "mr",
                "note",
                "7",
                "-R",
                "https://salsa.debian.org/deflate-team/libdeflate.git",
                "-m",
                "Uploaded."
            ]
        );
        assert_eq!(
            open_mrs(
                r#"[{"iid": 7, "web_url": "https://x/-/merge_requests/7", "sha": "abc"},
                    {"iid": "bad"}]"#
            ),
            [OpenMr {
                iid: 7,
                web_url: "https://x/-/merge_requests/7".to_string(),
                sha: "abc".to_string()
            }]
        );
        assert!(open_mrs("").is_empty());
        assert!(open_mrs("{}").is_empty());
        assert_eq!(
            dput_delayed_argv(None, Some(2), "../libdeflate_1.25-1.1_source.changes"),
            [
                "dput",
                "--delayed",
                "2",
                "../libdeflate_1.25-1.1_source.changes"
            ]
        );
        assert_eq!(
            dput_delayed_argv(Some("ftp-master"), Some(0), "../x_1_source.changes"),
            [
                "dput",
                "--delayed",
                "0",
                "ftp-master",
                "../x_1_source.changes"
            ]
        );
    }

    #[test]
    fn debusine_workspace_setup_commands() {
        assert_eq!(
            debusine_workspace_url("r-michelin-opentmux"),
            "https://debusine.debian.net/debian/r-michelin-opentmux/"
        );
        assert_eq!(
            debusine_workflow_template_url("r-m-p", "publish-to-sid-p"),
            "https://debusine.debian.net/debian/r-m-p/workflow-template/publish-to-sid-p/"
        );
        assert_eq!(
            http_status_argv("https://x/y/"),
            [
                "curl",
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "https://x/y/"
            ]
        );
        assert_eq!(
            debusine_create_repository_data("r-michelin-opentmux"),
            "suffix: \"michelin-opentmux\"\n"
        );
        assert_eq!(
            debusine_create_repository_argv(),
            [
                "debusine",
                "workflow",
                "start",
                "--workspace",
                "developers",
                "--data",
                "-",
                "create-repository"
            ]
        );
        assert_eq!(debusine_suite("sid", "opentmux"), "sid-opentmux");
        let sid = debusine_create_suite_argv("r-michelin-opentmux", "sid", "sid-opentmux");
        assert_eq!(
            &sid[..6],
            [
                "debusine",
                "archive",
                "suite",
                "create",
                "--workspace",
                "r-michelin-opentmux"
            ]
        );
        assert!(sid.contains(&"upload-to-unstable".to_string()));
        assert_eq!(sid.last().map(String::as_str), Some("sid-opentmux"));
        let trixie = debusine_create_suite_argv("r-m-p", "trixie", "trixie-p");
        assert!(trixie.contains(&"upload-to-trixie".to_string()));
    }

    #[test]
    fn debusine_names_and_dput_overrides() {
        // The wiki's personal-repository pattern, with the user's real
        // iptstate upload as the reference command.
        assert_eq!(
            debusine_workspace("michelin", "iptstate"),
            "r-michelin-iptstate"
        );
        assert_eq!(
            debusine_workflow("sid", "iptstate"),
            "publish-to-sid-iptstate"
        );
        assert_eq!(
            debusine_workflow("trixie", "iptstate"),
            "publish-to-trixie-iptstate"
        );
        assert_eq!(
            dput_debusine_argv(
                "r-michelin-iptstate",
                "publish-to-sid-iptstate",
                "../iptstate_2.3.0-1_source.changes"
            ),
            [
                "dput",
                "-O",
                "debusine_workspace=r-michelin-iptstate",
                "-O",
                "debusine_workflow=publish-to-sid-iptstate",
                "debusine.debian.net",
                "../iptstate_2.3.0-1_source.changes"
            ]
        );
    }

    #[test]
    fn ppa_owner_name_splits_only_ppa_targets() {
        assert_eq!(
            ppa_owner_name("ppa:michel/sugarjar"),
            Some(("michel", "sugarjar"))
        );
        // A plain dput host is not a PPA.
        assert_eq!(ppa_owner_name("mentors"), None);
        // A `ppa:` with no `/` is malformed → None.
        assert_eq!(ppa_owner_name("ppa:michel"), None);
    }

    #[test]
    fn launchpad_sources_argv_builds_the_query() {
        assert_eq!(
            launchpad_sources_argv("michel-slm", "kernel-utils", "sugarjar"),
            [
                "curl",
                "-sfG",
                "https://api.launchpad.net/1.0/~michel-slm/+archive/ubuntu/kernel-utils",
                "--data-urlencode",
                "ws.op=getPublishedSources",
                "--data-urlencode",
                "exact_match=true",
                "--data-urlencode",
                "source_name=sugarjar",
            ]
        );
    }

    #[test]
    fn published_source_count_reads_total_size() {
        assert_eq!(
            published_source_count(r#"{"start": 0, "total_size": 3, "entries": []}"#),
            Some(3)
        );
        assert_eq!(
            published_source_count(r#"{"total_size": 0, "entries": []}"#),
            Some(0)
        );
        // Not the expected JSON (e.g. a 404 page / curl failure) → None.
        assert_eq!(published_source_count("<html>404</html>"), None);
        assert_eq!(published_source_count(""), None);
    }

    #[test]
    fn a_backports_suite_builds_in_its_own_chroot_with_backports_enabled() {
        assert_eq!(backports_chroot_base("trixie-backports"), Some("trixie"));
        assert_eq!(backports_chroot_base("trixie"), None);
        assert_eq!(backports_chroot_base("-backports"), None);
        let env = [
            "env",
            "PBUILDFOLDER=~/pbuilder/backports",
            "pbuilder-dist",
            "trixie",
        ];
        let with = |rest: &[&str]| -> Vec<String> {
            env.iter()
                .chain(rest)
                .chain(&["--backports"])
                .map(|s| s.to_string())
                .collect()
        };
        assert_eq!(pbuilder_create_argv("trixie-backports"), with(&["create"]));
        assert_eq!(pbuilder_update_argv("trixie-backports"), with(&["update"]));
        assert_eq!(
            pbuilder_argv("trixie-backports", "../f_1.dsc", true, None),
            with(&["../f_1.dsc", "--debbuildopts", "-sa"])
        );
    }

    #[test]
    fn update_builds_against_unstable_only_when_it_uploads() {
        let none = |_: &str| false;
        assert_eq!(update_build_suite(None, true, none), "unstable");
        assert_eq!(update_build_suite(None, false, none), "testing");
        // What was asked for wins either way.
        assert_eq!(update_build_suite(Some("testing"), true, none), "testing");
        assert_eq!(
            update_build_suite(Some("unstable"), false, none),
            "unstable"
        );
    }

    #[test]
    fn sid_and_unstable_share_one_chroot() {
        let both = |_: &str| true;
        let only_sid = |s: &str| s == "sid";
        for asked in ["sid", "unstable"] {
            let suite = |has: &dyn Fn(&str) -> bool| update_build_suite(Some(asked), false, has);
            assert_eq!(suite(&both), "unstable");
            assert_eq!(suite(&|_| false), "unstable");
            assert_eq!(suite(&only_sid), "sid");
        }
        assert_eq!(update_build_suite(None, true, only_sid), "sid");
        assert_eq!(update_build_suite(None, false, only_sid), "testing");
    }

    #[test]
    fn a_backports_suite_keeps_its_chroot_and_results_apart() {
        let home = std::path::Path::new("/h");
        assert_eq!(
            pbuilder_folder_in(home, "trixie-backports"),
            home.join("pbuilder/backports")
        );
        assert_eq!(pbuilder_folder_in(home, "trixie"), home.join("pbuilder"));
        // The file names inside drop the suffix, as pbuilder-dist names
        // them after the release.
        if let Some(dir) = pbuilder_result_dir("trixie-backports") {
            assert!(dir.ends_with("pbuilder/backports/trixie_result"), "{dir:?}");
        }
        if let Some(tgz) = pbuilder_base_tgz("trixie-backports") {
            assert!(
                tgz.ends_with("pbuilder/backports/trixie-base.tgz"),
                "{tgz:?}"
            );
        }
    }

    #[test]
    fn since_adds_v_to_the_source_and_chroot_builds() {
        assert_eq!(
            debuild_argv(false, false, Some("0.3.0-2"), None),
            ["debuild", "-S", "-si", "-d", "-v0.3.0-2"]
        );
        assert_eq!(
            pbuilder_argv("trixie", "../f_1.dsc", true, Some("0.3.0-2")),
            [
                "pbuilder-dist",
                "trixie",
                "../f_1.dsc",
                "--debbuildopts",
                "-sa",
                "--debbuildopts",
                "-v0.3.0-2"
            ]
        );
    }

    #[test]
    fn command_builders_match_the_real_commands() {
        assert_eq!(checkout_argv("noble"), ["git", "checkout", "noble"]);
        assert_eq!(
            checkout_new_argv("ubuntu/plucky", "debian/unstable"),
            ["git", "checkout", "-b", "ubuntu/plucky", "debian/unstable"]
        );
        assert_eq!(
            merge_argv("master"),
            ["git", "merge", "--signoff", "--no-edit", "master"]
        );
        // The merge commit strips git's `# Conflicts:` comment block.
        assert_eq!(
            commit_merge_argv(),
            ["git", "commit", "-s", "--no-edit", "--cleanup=strip"]
        );
        assert_eq!(
            gbp_dch_argv("questing", "medium"),
            [
                "gbp",
                "dch",
                "--bpo",
                "-R",
                "-D",
                "questing",
                "-U",
                "medium",
                "--spawn-editor=never"
            ]
        );
        assert_eq!(
            gbp_dch_stable_argv("high"),
            [
                "gbp",
                "dch",
                "--stable",
                "-R",
                "-U",
                "high",
                "--spawn-editor=never"
            ]
        );
        assert_eq!(
            debuild_argv(true, false, None, None),
            ["debuild", "-S", "-sa", "-d"]
        );
        assert_eq!(
            debuild_argv(false, false, None, None),
            ["debuild", "-S", "-si", "-d"]
        );
        assert_eq!(
            debuild_argv(true, true, None, None),
            ["debuild", "-S", "-sa", "-d", "-nc"]
        );
        assert_eq!(dh_clean_argv(), ["dh", "clean"]);
        assert_eq!(rm_source_leftover_argv(), ["rm", "-f", "debian/files"]);
        assert_eq!(gbp_tag_argv(), ["gbp", "tag"]);
        assert_eq!(
            git_push_argv(
                "origin",
                &["tag".into(), "debian/1.0-1".into(), "main".into()]
            ),
            ["git", "push", "origin", "tag", "debian/1.0-1", "main"]
        );
        assert_eq!(
            git_branch_track_argv("upstream", "origin"),
            ["git", "branch", "--track", "upstream", "origin/upstream"]
        );
        assert_eq!(
            git_fetch_fast_forward_argv("origin", "pristine-tar"),
            ["git", "fetch", "origin", "pristine-tar:pristine-tar"]
        );
        assert_eq!(
            gbp_import_orig_argv(),
            [
                "gbp",
                "import-orig",
                "--uscan",
                "--pristine-tar",
                "--no-interactive"
            ]
        );
        assert_eq!(
            gbp_dch_release_argv("high"),
            [
                "gbp",
                "dch",
                "-c",
                "-R",
                "-D",
                "unstable",
                "-U",
                "high",
                "--spawn-editor=never"
            ]
        );
        assert_eq!(
            pbuilder_argv("questing", "../damo_3.2.8-1~questing+1.dsc", false, None),
            [
                "pbuilder-dist",
                "questing",
                "../damo_3.2.8-1~questing+1.dsc"
            ]
        );
        assert_eq!(
            pbuilder_argv("testing", "../foofmt_0.3.2-1.dsc", true, None),
            [
                "pbuilder-dist",
                "testing",
                "../foofmt_0.3.2-1.dsc",
                "--debbuildopts",
                "-sa"
            ]
        );
        assert_eq!(
            debsign_argv("/p/foofmt_0.3.2-1_amd64.changes", None),
            ["debsign", "/p/foofmt_0.3.2-1_amd64.changes"]
        );
        assert_eq!(
            debsign_argv("/p/x.changes", Some("ABCD")),
            ["debsign", "-kABCD", "/p/x.changes"]
        );
        assert_eq!(
            debuild_argv(false, true, None, Some("ABCD")),
            ["debuild", "-S", "-si", "-d", "-nc", "-kABCD"]
        );
        assert_eq!(
            pbuilder_create_argv("questing"),
            ["pbuilder-dist", "questing", "create"]
        );
        assert_eq!(
            pbuilder_update_argv("questing"),
            ["pbuilder-dist", "questing", "update"]
        );
        assert_eq!(
            lintian_argv(&["/r/damo_3.2.8-1~questing+1_arm64.deb".to_string()]),
            ["lintian", "-I", "/r/damo_3.2.8-1~questing+1_arm64.deb"]
        );
        assert_eq!(
            changelog_commit_message("3.2.8-1~questing+1"),
            "Update changelog for 3.2.8-1~questing+1 release"
        );
        assert_eq!(
            commit_file_argv("Adjust gbp.conf for noble", "debian/gbp.conf"),
            [
                "git",
                "commit",
                "-s",
                "-m",
                "Adjust gbp.conf for noble",
                "debian/gbp.conf"
            ]
        );
        assert_eq!(push_argv(), ["git", "push"]);
        assert_eq!(
            push_set_upstream_argv("origin", "noble"),
            ["git", "push", "-u", "origin", "noble"]
        );
        assert_eq!(
            git_config_argv("branch.noble.pushRemote", "fork"),
            ["git", "config", "branch.noble.pushRemote", "fork"]
        );
    }

    #[test]
    fn upstream_git_argvs() {
        assert_eq!(
            git_clone_argv("https://h/g/thing.git", "upstream", "thing"),
            [
                "git",
                "clone",
                "--no-checkout",
                "-o",
                "upstream",
                "https://h/g/thing.git",
                "thing"
            ]
        );
        assert_eq!(
            git_fetch_tags_argv("upstream"),
            ["git", "fetch", "--tags", "upstream"]
        );
        assert_eq!(
            checkout_new_no_track_argv("debian/latest", "upstream/debian/latest"),
            [
                "git",
                "checkout",
                "--no-track",
                "-b",
                "debian/latest",
                "upstream/debian/latest"
            ]
        );
        assert_eq!(
            dh_make_argv("examplepkg", "0.3.1"),
            ["dh_make", "-p", "examplepkg_0.3.1", "--createorig"]
        );
        // dh_make will not run with a debian/ present, and dbranch has
        // just created one holding gbp.conf, so the line it prints has
        // to move that aside -- and remove the directory, since the
        // check is on the directory and not on what is in it.
        // The patch exclusion is only passed when there are patches:
        // decopy warns when an exclusion matches nothing, and on a
        // package without them that reads as a fault rather than a
        // note.
        assert_eq!(
            decopy_scan_argv("../x.decopy", true),
            ["decopy", "-X", "debian/patches/.*", "-o", "../x.decopy"]
        );
        assert_eq!(
            decopy_scan_argv("../x.decopy", false),
            ["decopy", "-o", "../x.decopy"]
        );
        assert_eq!(
            dh_make_shell_line("examplepkg", "0.3.1"),
            "mv debian/gbp.conf . && rmdir debian && \
             dh_make -p examplepkg_0.3.1 --createorig && mv gbp.conf debian/"
        );
        assert_eq!(
            push_tag_argv("origin", "0.3.1"),
            ["git", "push", "origin", "tag", "0.3.1"]
        );
        assert_eq!(upstream_version("0.3.1-1"), "0.3.1");
        assert_eq!(upstream_version("1:0.3.1-2~bpo13+1"), "0.3.1");
        assert_eq!(upstream_version("0.3.1"), "0.3.1");
        assert_eq!(upstream_version("2026.09-1-1"), "2026.09-1");
        assert_eq!(
            git_remote_add_argv("origin", "git@h:ns/thing.git"),
            ["git", "remote", "add", "origin", "git@h:ns/thing.git"]
        );
        assert_eq!(
            glab_namespace_argv("salsa.debian.org", "michel"),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "namespaces?search=michel"
            ]
        );
        let create = glab_create_project_argv("salsa.debian.org", "thing", "12468", SALSA_CI_PATH);
        assert_eq!(
            &create[..7],
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "-X",
                "POST",
                "projects"
            ]
        );
        assert!(create.contains(&"namespace_id=12468".to_string()));
        assert!(create.contains(&"path=thing".to_string()));
        assert!(create.contains(&"visibility=public".to_string()));
        assert!(create.contains(&"ci_config_path=debian/salsa-ci.yml".to_string()));
        assert_eq!(
            mr_config_argv(
                "/h/.mrconfig",
                "src/x/thing",
                "git clone u thing",
                "git pull"
            ),
            [
                "mr",
                "-c",
                "/h/.mrconfig",
                "config",
                "src/x/thing",
                "checkout=git clone u thing",
                "update=git pull"
            ]
        );
    }

    #[test]
    fn salsa_json_helpers() {
        // The search is a substring match: pick the exact full_path.
        let ns = r#"[{"id": 1, "kind": "group", "full_path": "michel-team"},
                     {"id": 12468, "kind": "user", "full_path": "michel"}]"#;
        assert_eq!(namespace_id(ns, "michel"), Some(12468));
        assert_eq!(namespace_id(ns, "nobody"), None);
        assert_eq!(namespace_id("[]", "michel"), None);
        assert_eq!(
            project_ssh_url(
                r#"{"id": 7, "ssh_url_to_repo": "git@salsa.debian.org:michel/thing.git"}"#
            )
            .as_deref(),
            Some("git@salsa.debian.org:michel/thing.git")
        );
        assert_eq!(project_ssh_url(r#"{"message": "403 Forbidden"}"#), None);
        assert_eq!(repo_name_from_url("https://h/g/thing.git"), "thing");
        assert_eq!(repo_name_from_url("git@h:g/thing"), "thing");
        assert_eq!(repo_name_from_url("/tmp/thing.git/"), "thing");
        assert_eq!(
            repo_name_from_url("https://git.example.org/~upstream/examplepkg"),
            "examplepkg"
        );
        let dch = gbp_dch_new_upstream_argv("0.3.1-1", "medium");
        assert!(dch.starts_with(&gbp_dch_release_argv("medium")));
        // The trailing `debian/` keeps upstream's own commits, which a
        // release-tag merge brings onto this branch, out of the entry.
        assert_eq!(&dch[dch.len() - 3..], ["-N", "0.3.1-1", "debian/"]);
        assert_eq!(
            gbp_export_orig_argv(),
            [
                "gbp",
                "export-orig",
                "--pristine-tar",
                "--pristine-tar-commit"
            ]
        );
    }

    #[test]
    fn latest_pipeline_parses_newest_first() {
        let json = r#"[
            {"id": 1111431, "status": "running",
             "web_url": "https://salsa.debian.org/x/-/pipelines/1111431",
             "sha": "ea4102c40f70ec2f7c1df38624b19818d7b1363e"},
            {"id": 1106046, "status": "success",
             "web_url": "https://salsa.debian.org/x/-/pipelines/1106046",
             "sha": "270aea27409e80c6592a93f0e81234cd32180306"}
        ]"#;
        let p = latest_pipeline(json).unwrap();
        assert_eq!(p.id, 1111431);
        assert_eq!(p.status, "running");
        assert_eq!(p.web_url, "https://salsa.debian.org/x/-/pipelines/1111431");
        // Empty list (no pipeline yet) / junk → None.
        assert_eq!(latest_pipeline("[]"), None);
        assert_eq!(latest_pipeline("not json"), None);
    }

    #[test]
    fn parse_jobs_extracts_and_sorts_by_id() {
        let json = r#"[
            {"id": 20, "name": "lintian", "stage": "test", "status": "running"},
            {"id": 18, "name": "build source", "stage": "build", "status": "success"}
        ]"#;
        let jobs = parse_jobs(json);
        assert_eq!(jobs.len(), 2);
        // Sorted ascending by id.
        assert_eq!(jobs[0].name, "build source");
        assert_eq!(jobs[0].stage, "build");
        assert_eq!(jobs[0].status, "success");
        assert_eq!(jobs[1].name, "lintian");
        assert_eq!(jobs[1].status, "running");
        assert!(parse_jobs("not json").is_empty());
        assert!(parse_jobs("{}").is_empty());
    }

    /// The jobs of salsa pipeline 1246279 (archlinux-keyring
    /// 0~20261204-1, 2026-12-23), trimmed to the fields read: every job
    /// that failed did so on the runner, the lintian ones because the
    /// runner could not pull the lintian image from salsa's registry.
    pub(crate) const SALSA_RUNNER_FAILURES: &str = r#"[
        {"id": 10905398, "name": "lintian", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905396, "name": "build i386", "stage": "build", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905370, "name": "build", "stage": "build", "status": "success",
         "failure_reason": null, "allow_failure": false},
        {"id": 10905369, "name": "piuparts", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905368, "name": "debrebuild", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905367, "name": "blhc", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905366, "name": "autopkgtest", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905365, "name": "test-uscan", "stage": "test", "status": "failed",
         "failure_reason": "runner_system_failure", "allow_failure": false},
        {"id": 10905363, "name": "test-build-all", "stage": "test", "status": "success",
         "failure_reason": null, "allow_failure": false},
        {"id": 10905362, "name": "build source", "stage": "build", "status": "success",
         "failure_reason": null, "allow_failure": false}
    ]"#;

    #[test]
    fn parse_jobs_reads_failure_reason_and_allow_failure() {
        let jobs = parse_jobs(SALSA_RUNNER_FAILURES);
        let lintian = jobs.iter().find(|j| j.name == "lintian").unwrap();
        assert_eq!(lintian.failure_reason, "runner_system_failure");
        assert!(!lintian.allow_failure);
        let build = jobs.iter().find(|j| j.name == "build").unwrap();
        assert_eq!(build.failure_reason, "");
        let optional = parse_jobs(
            r#"[{"id": 1, "name": "reprotest", "status": "failed",
                 "failure_reason": "script_failure", "allow_failure": true}]"#,
        );
        assert!(optional[0].allow_failure);
        assert_eq!(optional[0].stage, "");
    }

    #[test]
    fn infrastructure_failures_exclude_the_jobs_own() {
        for r in [
            "api_failure",
            "data_integrity_failure",
            "runner_system_failure",
            "scheduler_failure",
            "stuck_or_timeout_failure",
            "unknown_failure",
        ] {
            assert!(is_infrastructure_failure(r), "{r}");
        }
        for r in [
            "script_failure",
            "job_execution_timeout",
            "missing_dependency_failure",
            "",
        ] {
            assert!(!is_infrastructure_failure(r), "{r}");
        }
    }

    /// The end of salsa job 10906072's log (`build source`, pipeline
    /// 1246361, 2026-12-23) as the trace API serves it, its artifact
    /// tokens redacted: `gbp pull` timed out fetching the package from
    /// salsa.
    const SALSA_GBP_PULL_504: &str = include_str!("../tests/data/salsa-gbp-pull-504.log");

    #[test]
    fn a_git_fetch_cut_off_by_salsa_is_found_in_the_log() {
        assert_eq!(
            infrastructure_log_line(SALSA_GBP_PULL_504).as_deref(),
            Some(
                "gbp:error: Error running git fetch: error: RPC failed; HTTP 504 curl 22 \
                 The requested URL returned error: 504"
            )
        );
    }

    #[test]
    fn a_log_line_loses_its_timestamp_stream_and_colors_and_splits_at_markers() {
        assert_eq!(
            plain_log_lines(
                "2026-12-23T22:29:35.760330Z 00O \u{1b}[31;1mERROR: Job failed: exit code 1\u{1b}[0;m"
            ),
            ["ERROR: Job failed: exit code 1"]
        );
        assert_eq!(
            plain_log_lines(
                "2026-12-23T22:29:31.003155Z 00O+\u{1b}[0K\u{1b}[36;1mRunning after_script"
            ),
            ["Running after_script"]
        );
        assert_eq!(
            plain_log_lines(
                "section_start:1:step_2[collapsed=true]\r\u{1b}[0K\u{1b}[32;1m$ if true; then\u{1b}[0;m"
            ),
            ["section_start:1:step_2[collapsed=true]", "$ if true; then"]
        );
        assert_eq!(plain_log_lines("  no prefix here \r"), ["no prefix here"]);
    }

    /// A command as GitLab echoes it, in its command color.
    fn echoed(command: &str) -> String {
        format!("\u{1b}[32;1m$ {command}\u{1b}[0;m")
    }

    #[test]
    fn a_collapsed_command_and_untimestamped_markers_are_found() {
        // A fetch that passed, then a collapsed build command on its
        // section marker's line, whose offline test fails.
        let build = format!(
            "{}\n\
             gbp:info: Fetching from default remote for each branch\n\
             section_start:2:step_9[collapsed=true]\r\u{1b}[0K\u{1b}[32;1m$ if sbuild; then\n\
             exit 1\n\
             fi\u{1b}[0;m\n\
             curl: (6) Could not resolve host: proxy.golang.org\n\
             section_end:3:step_script\r\u{1b}[0Ksection_start:3:after_script\r\u{1b}[0K\
             \u{1b}[36;1mRunning after_script\n\
             {}\n\
             fatal: expected 'packfile'\n",
            echoed("gbp pull"),
            echoed("git fetch origin")
        );
        assert_eq!(infrastructure_log_line(&build), None);
        // No timestamps: the after-script's fetch does not count either.
        let fetch = format!(
            "{}\n\
             error: RPC failed; HTTP 504 curl 22\n\
             section_end:3:step_script\r\u{1b}[0Ksection_start:3:after_script\r\
             Running after_script\n\
             {}\n",
            echoed("gbp pull"),
            echoed("du -sh")
        );
        assert_eq!(
            infrastructure_log_line(&fetch).as_deref(),
            Some("error: RPC failed; HTTP 504 curl 22")
        );
    }

    #[test]
    fn a_multi_line_command_counts_whole_and_its_echo_is_not_output() {
        // A fetch continued into a build: not only a fetch.
        let build = "\u{1b}[32;1m$ gbp pull \\\n\
             && grep -q 'Could not resolve host' log \\\n\
             && dpkg-buildpackage\u{1b}[0;m\n\
             dpkg-buildpackage: error: debian/rules build subprocess returned exit status 2\n";
        assert_eq!(infrastructure_log_line(build), None);
        // A multi-line fetch: its echoed lines are not its output.
        let fetch = "\u{1b}[32;1m$ apt-get update \\\n\
             && apt-get install -y 'could not resolve host'\u{1b}[0;m\n\
             E: Unable to locate package foo\n";
        assert_eq!(infrastructure_log_line(fetch), None);
    }

    #[test]
    fn output_that_only_looks_like_a_command_is_not_one() {
        // A test printing a `$ git fetch` while sbuild runs offline.
        let log = format!(
            "{}\n\
             $ git fetch origin\n\
             fatal: unable to access 'https://x/': Could not resolve host: x\n",
            echoed("sbuild -d unstable")
        );
        assert_eq!(infrastructure_log_line(&log), None);
    }

    #[test]
    fn a_command_is_a_fetch_only_when_all_of_it_fetches() {
        assert!(is_fetch_command(
            "$ gbp pull --ignore-branch --pristine-tar --track-missing"
        ));
        assert!(is_fetch_command(
            "$ apt-get update && eatmydata apt-get upgrade -y"
        ));
        assert!(!is_fetch_command(
            "$ apt-get install -y foo && ./debian/tests/run"
        ));
        assert!(!is_fetch_command("$ sbuild -d unstable"));
        assert!(!is_fetch_command("$ make check | tee log"));
    }

    #[test]
    fn salsa_and_network_failures_match_and_build_failures_do_not() {
        for line in [
            "error: RPC failed; HTTP 502 curl 22 The requested URL returned error: 502",
            "fatal: unable to access 'https://salsa.debian.org/x.git/': The requested URL \
             returned error: 503",
            "fatal: expected 'packfile'",
            "The site is busy right now. Please try again in a minute.",
            "fatal: unable to access 'https://salsa.debian.org/x.git/': Could not resolve host: \
             salsa.debian.org",
            "Err:1 http://deb.debian.org/debian sid InRelease  Temporary failure resolving \
             'deb.debian.org'",
            "E: Failed to fetch http://deb.debian.org/debian/pool/main/g/gcc/gcc_16.deb  \
             503  Service Unavailable [IP: 151.101.2.132 80]",
        ] {
            assert!(is_infrastructure_log_line(line), "{line}");
        }
        for line in [
            "fatal: unable to access 'https://x/': The requested URL returned error: 404",
            "E: Failed to fetch http://deb.debian.org/debian/pool/x.deb  404  Not Found",
            "W: Failed to fetch http://deb.debian.org/debian/dists/sid/InRelease  503  \
             Service Unavailable",
            "E: Failed to fetch http://deb.debian.org/debian/pool/x_5001.deb  Hash Sum mismatch",
            "make: *** [Makefile:12: all] Error 2",
            "FAIL: test_retries_after_http_503",
            "dpkg-buildpackage: error: debian/rules binary subprocess returned exit status 2",
        ] {
            assert!(!is_infrastructure_log_line(line), "{line}");
        }
    }

    /// A log whose script stopped at `command`, which printed `output`.
    fn log_stopping_at(command: &str, output: &str) -> String {
        format!(
            "2026-12-23T22:27:20.462565Z 01O $ apt-get update\n\
             2026-12-23T22:27:21.000000Z 01E W: Failed to fetch http://x/InRelease  503  \
             Service Unavailable\n\
             2026-12-23T22:28:29.784950Z 01O \u{1b}[32;1m$ {command}\u{1b}[0;m\n\
             2026-12-23T22:29:30.754425Z 01E {output}\n\
             2026-12-23T22:29:31.001942Z 00O section_end:1798064971:step_script\r\u{1b}[0K\n\
             2026-12-23T22:29:31.003155Z 00O+\u{1b}[0K\u{1b}[36;1mRunning after_script\n\
             2026-12-23T22:29:31.223218Z 01O $ git fetch origin\n\
             2026-12-23T22:29:31.223219Z 01E fatal: expected 'packfile'\n"
        )
    }

    #[test]
    fn only_the_output_of_the_fetch_the_script_stopped_at_counts() {
        let resolve = "curl: (6) Could not resolve host: proxy.golang.org";
        // A build or test that fails offline prints the same errors.
        assert_eq!(
            infrastructure_log_line(&log_stopping_at("sbuild -d unstable", resolve)),
            None
        );
        // Nor does an apt warning earlier in the log, or the after-script.
        assert_eq!(
            infrastructure_log_line(&log_stopping_at("lintian", "E: lintian tag")),
            None
        );
        assert_eq!(
            infrastructure_log_line(&log_stopping_at("git fetch origin", resolve)).as_deref(),
            Some(resolve)
        );
        // No command echoed at all: nothing to go by.
        assert_eq!(
            infrastructure_log_line("fatal: expected 'packfile'\n"),
            None
        );
    }

    #[test]
    fn a_script_failure_counts_as_the_infrastructures_only_with_log_evidence() {
        let mut job = parse_jobs(
            r#"[{"id": 1, "name": "build", "status": "failed", "failure_reason": "script_failure"}]"#,
        )
        .remove(0);
        assert!(!fails_on_infrastructure(&job));
        job.log_evidence = Some("fatal: expected 'packfile'".to_string());
        assert!(fails_on_infrastructure(&job));
        // Evidence on a job_execution_timeout does not make it retryable.
        job.failure_reason = "job_execution_timeout".to_string();
        assert!(!fails_on_infrastructure(&job));
    }

    #[test]
    fn glab_job_trace_argv_names_the_job_and_project() {
        assert_eq!(
            glab_job_trace_argv(&fork(), 10906072),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "projects/michel%2Fpaperwm/jobs/10906072/trace"
            ]
        );
    }

    #[test]
    fn glab_ci_retry_argv_names_the_job_and_project() {
        assert_eq!(
            glab_ci_retry_argv(&fork(), 10905398),
            [
                "glab",
                "ci",
                "retry",
                "10905398",
                "-R",
                "git@salsa.debian.org:michel/paperwm.git"
            ]
        );
    }

    fn fork() -> GitLabProject {
        GitLabProject::from_remote_url("git@salsa.debian.org:michel/paperwm.git").unwrap()
    }

    #[test]
    fn gitlab_project_parses_remote_url_forms() {
        let p = fork();
        assert_eq!(p.host, "salsa.debian.org");
        assert_eq!(p.path, "michel/paperwm");
        assert_eq!(p.api_id(), "michel%2Fpaperwm");
        let nested = GitLabProject::from_remote_url(
            "https://salsa.debian.org/gnome-team/shell-extensions/paperwm.git",
        )
        .unwrap();
        assert_eq!(nested.path, "gnome-team/shell-extensions/paperwm");
        // ssh with a user and a port: the port is not part of the path.
        let port = GitLabProject::from_remote_url("ssh://git@host.example:2222/g/r/").unwrap();
        assert_eq!(
            (port.host.as_str(), port.path.as_str()),
            ("host.example", "g/r")
        );
        assert_eq!(GitLabProject::from_remote_url("https://host.example"), None);
        assert_eq!(GitLabProject::from_remote_url("nonsense"), None);
    }

    #[test]
    fn glab_ci_config_path_argvs() {
        assert_eq!(
            glab_project_argv(&fork()),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "projects/michel%2Fpaperwm"
            ]
        );
        assert_eq!(
            glab_set_ci_config_path_argv(&fork(), SALSA_CI_PATH),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "-X",
                "PUT",
                "projects/michel%2Fpaperwm",
                "-f",
                "ci_config_path=debian/salsa-ci.yml"
            ]
        );
        assert_eq!(
            glab_ci_list_sha_argv(&fork(), "abc"),
            [
                "glab",
                "ci",
                "list",
                "-R",
                "git@salsa.debian.org:michel/paperwm.git",
                "--sha",
                "abc",
                "-F",
                "json"
            ]
        );
    }

    #[test]
    fn ci_config_path_unset_is_none() {
        assert_eq!(
            ci_config_path(r#"{"id": 1, "ci_config_path": "debian/salsa-ci.yml"}"#).as_deref(),
            Some("debian/salsa-ci.yml")
        );
        // A remote include is a real, different setting.
        assert_eq!(
            ci_config_path(r#"{"ci_config_path": "recipes/debian.yml@salsa-ci-team/pipeline"}"#)
                .as_deref(),
            Some("recipes/debian.yml@salsa-ci-team/pipeline")
        );
        // Unset comes back as null or "" depending on the GitLab version.
        assert_eq!(ci_config_path(r#"{"ci_config_path": null}"#), None);
        assert_eq!(ci_config_path(r#"{"ci_config_path": ""}"#), None);
        assert_eq!(ci_config_path(r#"{"id": 1}"#), None);
        assert_eq!(ci_config_path("not json"), None);
    }

    #[test]
    fn glab_pipeline_jobs_argv_targets_the_project() {
        assert_eq!(
            glab_pipeline_jobs_argv(&fork(), 1111431),
            [
                "glab",
                "api",
                "--hostname",
                "salsa.debian.org",
                "projects/michel%2Fpaperwm/pipelines/1111431/jobs?per_page=100"
            ]
        );
    }

    #[test]
    fn terminal_status_covers_finished_states() {
        for s in ["success", "failed", "canceled", "skipped", "manual"] {
            assert!(is_terminal_status(s), "{s} should be terminal");
        }
        for s in ["created", "pending", "running", "preparing", "scheduled"] {
            assert!(!is_terminal_status(s), "{s} should be in-progress");
        }
    }

    #[test]
    fn host_from_remote_url_parses_each_form() {
        assert_eq!(
            host_from_remote_url("git@salsa.debian.org:python-team/packages/damo.git").as_deref(),
            Some("salsa.debian.org")
        );
        assert_eq!(
            host_from_remote_url("ssh://git@salsa.debian.org/python-team/packages/damo.git")
                .as_deref(),
            Some("salsa.debian.org")
        );
        assert_eq!(
            host_from_remote_url("https://salsa.debian.org/python-team/packages/damo.git")
                .as_deref(),
            Some("salsa.debian.org")
        );
        assert_eq!(
            host_from_remote_url("https://user@gitlab.com/foo/bar.git").as_deref(),
            Some("gitlab.com")
        );
        assert_eq!(host_from_remote_url("").as_deref(), None);
    }
}
