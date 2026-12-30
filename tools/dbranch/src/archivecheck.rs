// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch check --archive`: whether the packaging remote can still
//! produce what the archive has.
//!
//! Someone else's clone of the packaging repository, and debaudit,
//! start from the version in unstable: they look for its tag, and
//! recreate its orig tarball from the `pristine-tar` branch. A tag or
//! an entry left out of a push stays missing unnoticed, since a push
//! covers the top changelog entry only and the next upload has its own.
//!
//! So everything is read from the remote, not from what is here, and
//! nothing is changed on either side: the tarball is recreated in a
//! temporary repository that holds what a fresh clone would, since an
//! object that only this clone has would hide that others can't.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::archiveorig as ao;
use crate::bts::printable;
use crate::check::{Finding, Severity, query_harmless, run_harmless};
use crate::gbpconf::{self, GbpConfig};
use crate::git;
use crate::lookup::status_line;
use crate::ui::Ui;

/// Where debaudit's results are.
const DEBAUDIT: &str = "https://debaudit.debian.net";

/// debaudit's audits of a package's git repository: whether it gives
/// the archive's orig tarball, and the archive's source package.
const AUDITS: [&str; 2] = ["git2orig", "git2dsc"];

const PRISTINE_TAR: &str = "refs/heads/pristine-tar";

/// The attributes `gbp clone` turns off, as in its `repo_setup.py`.
const DEFUSED: &str = "* -text -eol -crlf -ident -filter -working-tree-encoding \
                       -export-subst -export-ignore\n";

/// The tools the comparison runs, for [`sandogasa_cli::require_tools`].
pub const TOOLS: [(&str, &str, Option<&str>); 2] = [
    ("curl", "sudo apt install curl", None),
    ("rmadison", "sudo apt install devscripts", None),
];

/// What the comparison needs to know about the package.
struct Package<'a> {
    source: &'a str,
    /// The version in unstable.
    version: &'a str,
    /// The packaging remote.
    remote: &'a str,
}

impl Package<'_> {
    fn upstream(&self) -> &str {
        ao::upstream_version(self.version)
    }

    /// The component a tarball is for (`docs` in
    /// `foo_1.0.orig-docs.tar.xz`), or none for the main one.
    fn component<'b>(&self, orig: &'b ao::Orig) -> Option<&'b str> {
        orig.name
            .strip_prefix(&format!("{}_{}.orig-", self.source, self.upstream()))?
            .split_once(".tar.")
            .map(|(component, _)| component)
    }
}

/// One of debaudit's results.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct AuditResult {
    source: String,
    version: String,
    dsc_sha256: String,
    /// A code and what it means: `907 - tarballs identical (…)`.
    diagnostic: String,
    /// When it was checked, as an ISO 8601 time.
    ts: String,
}

impl AuditResult {
    /// Its codes from 800 are for identical results, some only after
    /// normalization.
    fn passed(&self) -> bool {
        self.diagnostic
            .split(' ')
            .next()
            .and_then(|code| code.parse::<u16>().ok())
            .is_some_and(|code| code >= 800)
    }

    fn line(&self, audit: &str) -> String {
        let day = self.ts.split('T').next().unwrap_or_default();
        printable(&format!(
            "{audit}: {}, checked {day}, {DEBAUDIT}/{audit}/result/{}",
            self.diagnostic, self.dsc_sha256
        ))
    }
}

/// Compare the packaging remote with the version of `source` in
/// unstable, adding to `findings`. An error is a comparison that could
/// not be finished; what was found until then is in `findings`.
/// `changelog` is the version of the top changelog entry.
pub fn run(
    ui: &Ui,
    repo: &Path,
    source: &str,
    changelog: &str,
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    ui.step("Look up the version in unstable");
    status_line(ui, &format!("Looking up {source} in unstable ..."));
    let out = query(ui, &ao::rmadison_argv(source), repo)?;
    let Some(archive) = in_unstable(&out, source)? else {
        eprintln!("note: {source} is not in unstable, so there is nothing to compare with");
        return Ok(());
    };

    let branch = git::current_branch(repo).map_err(|e| e.to_string())?;
    let branch = branch.strip_prefix("patch-queue/").unwrap_or(&branch);
    let remote = crate::rebuild::packaging_remote(repo, branch, None, None)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            format!(
                "cannot tell which remote has the packaging; make {branch} track its \
                 branch there (git branch -u <remote>/{branch})"
            )
        })?;
    let package = Package {
        source,
        version: &archive.version,
        remote: &remote,
    };
    // The repository's own files only: `pristine-tar = True` in
    // ~/.gbp.conf doesn't say this package has such a branch.
    let conf = gbpconf::read_repo(repo, "buildpackage");
    let is_here = |tag: &str| git::rev_parse(repo, &format!("refs/tags/{tag}")).is_some();

    ui.step(&format!("List the tags and branches {remote} has"));
    status_line(
        ui,
        &format!(
            "Comparing {remote} with {} in unstable ...",
            archive.version
        ),
    );
    let refs = remote_refs(&query(ui, &argv(&["git", "ls-remote", &remote]), repo)?);
    findings.extend(debian_tag_finding(&package, &conf, &refs, is_here));

    ui.step("Read which orig tarballs the archive has");
    let dsc = query(ui, &ao::curl_argv(&ao::dsc_url(&archive, source)), repo)?;
    let mut origs = ao::dsc_origs(&dsc, source, package.upstream());
    origs.retain(|orig| !orig.name.ends_with(".asc"));
    if !origs.is_empty() {
        findings.extend(upstream_tag_finding(&package, &conf, &refs, is_here));
        // The setting is for the release being packaged.
        if ao::upstream_version(changelog) == package.upstream() {
            let gbp = gbpconf::read(repo, "buildpackage");
            findings.extend(compression_finding(&package, &gbp, &origs));
        }
        if conf.pristine_tar == Some(true) {
            let remote = Remote {
                package: &package,
                refs: &refs,
                upstream_tag: gbpconf::version_to_tag(
                    conf.upstream_tag_format(),
                    package.upstream(),
                ),
                pool: format!(
                    "{}/{}",
                    ao::MIRROR,
                    ao::pool_dir(&archive.component, source)
                ),
                components: origs.iter().filter_map(|o| package.component(o)).collect(),
            };
            pristine_tar(ui, repo, &remote, &origs, findings)?;
        }
    } else if !is_native(&dsc, source) {
        return Err(format!(
            "could not read the orig tarball from {source}'s {} .dsc",
            archive.version
        ));
    }
    debaudit(ui, repo, &package, findings)
}

/// Whether a `.dsc` without an orig tarball is a native package's: its
/// one tarball has no `.orig`. The version doesn't tell, since a
/// `3.0 (native)` one can have a revision.
fn is_native(dsc: &str, source: &str) -> bool {
    dsc.lines()
        .filter_map(|line| line.split_whitespace().nth(2))
        .any(|name| {
            name.starts_with(&format!("{source}_"))
                && name.contains(".tar.")
                && !name.contains(".debian.tar.")
                && !name.contains(".orig")
        })
}

/// The version of `source` in unstable, from `rmadison -a source`
/// output: the last one listed, which is the newest. Anything but rows
/// is an error: an error page would read as "not in unstable".
fn in_unstable(rmadison: &str, source: &str) -> Result<Option<ao::ArchiveSource>, String> {
    let mut newest = None;
    for line in rmadison.lines().filter(|line| !line.trim().is_empty()) {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, version, suite, _] = fields[..] else {
            return Err(format!(
                "could not read rmadison's answer: {}",
                printable(line)
            ));
        };
        let (suite, component) = suite.split_once('/').unwrap_or((suite, "main"));
        if name == source && suite == "unstable" {
            newest = Some(ao::ArchiveSource {
                version: version.to_string(),
                component: component.to_string(),
            });
        }
    }
    Ok(newest)
}

/// The refs `git ls-remote` lists, by name.
pub(crate) fn remote_refs(out: &str) -> BTreeMap<String, String> {
    out.lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, name)| name.starts_with("refs/"))
        .map(|(sha, name)| (name.to_string(), sha.to_string()))
        .collect()
}

/// The Debian tag for the archive's version, if the remote lacks it.
/// `is_here` says whether this clone has a tag.
fn debian_tag_finding(
    package: &Package,
    conf: &GbpConfig,
    refs: &BTreeMap<String, String>,
    is_here: impl Fn(&str) -> bool,
) -> Option<Finding> {
    // dbranch names the tags of its PPA branches ubuntu/, which an
    // upload to unstable isn't tagged with.
    let format = match conf.debian_tag_format() {
        ubuntu if ubuntu.starts_with("ubuntu/") => gbpconf::DEFAULT_DEBIAN_TAG,
        own => own,
    };
    let tag = gbpconf::version_to_tag(format, package.version);
    let finding = Finding::new(
        "archive-debian-tag-missing",
        Severity::Warning,
        format!(
            "{} has no tag {tag}, for the version in unstable, so nobody can tell \
             which commit was uploaded.",
            package.remote
        ),
    );
    (!has_tag(refs, &tag)).then(|| {
        with_tag_push(
            finding,
            package.remote,
            &tag,
            is_here(&tag),
            "tag the commit that was uploaded, then push the tag.",
        )
    })
}

/// The upstream tag for the archive's version, if the remote lacks it
/// and the packaging says it has such tags.
fn upstream_tag_finding(
    package: &Package,
    conf: &GbpConfig,
    refs: &BTreeMap<String, String>,
    is_here: impl Fn(&str) -> bool,
) -> Option<Finding> {
    if conf.pristine_tar != Some(true) && conf.upstream_tag.is_none() {
        return None;
    }
    let tag = gbpconf::version_to_tag(conf.upstream_tag_format(), package.upstream());
    let finding = Finding::new(
        "archive-upstream-tag-missing",
        Severity::Warning,
        format!(
            "{} has no tag {tag}, the upstream release the version in unstable is \
             built from.",
            package.remote
        ),
    );
    (!has_tag(refs, &tag)).then(|| {
        with_tag_push(
            finding,
            package.remote,
            &tag,
            is_here(&tag),
            "tag the commit the Debian branch merged for it, then push the tag. \
             `dbranch fixup` can do that for a tarball import in the top changelog \
             entry.",
        )
    })
}

/// `finding` about a missing tag, with the push when the tag is here
/// and with `advice` when it is not.
fn with_tag_push(
    mut finding: Finding,
    remote: &str,
    tag: &str,
    is_here: bool,
    advice: &str,
) -> Finding {
    if is_here {
        return finding.with_command(format!("git push {remote} tag {tag}"));
    }
    finding.message += &format!(" It is not here either: {advice}");
    finding
}

fn has_tag(refs: &BTreeMap<String, String>, tag: &str) -> bool {
    refs.contains_key(&format!("refs/tags/{tag}"))
}

/// A `compression` set in gbp.conf that is not the archive's: the next
/// revision's orig would then have another name than the archive's.
fn compression_finding(package: &Package, conf: &GbpConfig, origs: &[ao::Orig]) -> Option<Finding> {
    let set = conf.compression.as_deref().filter(|c| *c != "auto")?;
    let ours = match set {
        "gzip" => "gz",
        "bzip2" => "bz2",
        other => other,
    };
    let main = format!("{}_{}.orig.tar.", package.source, package.upstream());
    let theirs = origs.iter().find_map(|o| o.name.strip_prefix(&main))?;
    (ours != theirs).then(|| {
        Finding::new(
            "archive-compression-differs",
            Severity::Warning,
            format!(
                "gbp's configuration has compression = {set}, and the archive's orig \
                 tarball is a .tar.{theirs}. Until the next upstream release, gbp \
                 would make one the archive does not have."
            ),
        )
        .with_command("gbp config buildpackage.compression".to_string())
    })
}

/// The packaging remote as `pristine-tar` needs it.
struct Remote<'a> {
    package: &'a Package<'a>,
    refs: &'a BTreeMap<String, String>,
    upstream_tag: String,
    /// The URL of the package's directory in the archive's pool.
    pool: String,
    /// The components with a tarball besides the main one.
    components: Vec<&'a str>,
}

impl Remote<'_> {
    fn name(&self) -> &str {
        self.package.remote
    }

    /// The commit or tag object the remote has at a ref.
    fn sha(&self, name: &str) -> Option<&str> {
        self.refs.get(name).map(String::as_str)
    }

    fn upstream_tag_sha(&self) -> Option<&str> {
        self.sha(&format!("refs/tags/{}", self.upstream_tag))
    }

    /// Whether this clone's `pristine-tar` branch, `ours`, includes the
    /// remote's, so that it can be pushed.
    fn includes_remote(&self, repo: &Path, ours: &str) -> bool {
        self.sha(PRISTINE_TAR).is_none_or(|theirs| {
            git::rev_parse(repo, &format!("{theirs}^{{commit}}")).is_some()
                && git::is_ancestor(repo, theirs, ours)
        })
    }

    /// `finding` about `orig`'s entry, with the commands that commit
    /// the archive's tarball and push it, where a few can.
    fn with_commit(
        &self,
        mut finding: Finding,
        repo: &Path,
        ours: Option<&str>,
        orig: &ao::Orig,
    ) -> Finding {
        let tag = &self.upstream_tag;
        let remote = self.name();
        if !self.components.is_empty() {
            // gbp commits each against a tree of its own.
            finding.message += &format!(
                " With several orig tarballs, download the archive's from {}/ and see \
                 gbp-pristine-tar(1), --component.",
                self.pool
            );
            return finding;
        }
        let mut first = String::new();
        let own_tag = git::rev_parse(repo, &format!("refs/tags/{tag}"));
        if let (Some(own), Some(theirs)) = (own_tag.as_deref(), self.upstream_tag_sha())
            && own != theirs
        {
            finding.message += &format!(
                " The tag {tag} here is not {remote}'s, which the entry has to be \
                 made from: settle which one is right first."
            );
            return finding;
        }
        if own_tag.is_none() {
            if self.upstream_tag_sha().is_none() {
                finding.message += &format!(" That takes the tag {tag} first.");
                return finding;
            }
            first += &format!("git fetch {remote} tag {tag} && ");
        }
        // Creates the branch or fast-forwards it, and stops at one that
        // has diverged, so that the push isn't refused.
        let pushable = match ours {
            Some(ours) => self.includes_remote(repo, ours),
            None => self.sha(PRISTINE_TAR).is_none(),
        };
        if !pushable {
            first += &format!("git fetch {remote} pristine-tar:pristine-tar && ");
        }
        finding.with_command(format!(
            "{first}curl -fLo /tmp/{orig} {pool}/{orig} && pristine-tar commit \
             /tmp/{orig} refs/tags/{tag} && git push {remote} pristine-tar",
            orig = orig.name,
            pool = self.pool,
        ))
    }
}

/// Check that the remote's `pristine-tar` branch gives each of the
/// archive's orig tarballs, byte for byte.
fn pristine_tar(
    ui: &Ui,
    repo: &Path,
    remote: &Remote,
    origs: &[ao::Orig],
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    let name = remote.name();
    let mut fresh = FreshClone::new(ui, repo, remote)?;
    let there = fresh.entries_there()?;
    let ours = git::rev_parse(repo, PRISTINE_TAR);
    // Where this clone's own branch has something else to push.
    let here: BTreeSet<String> = match &ours {
        Some(sha) if Some(sha.as_str()) != remote.sha(PRISTINE_TAR) => {
            git::top_level_names(repo, sha).into_iter().collect()
        }
        _ => BTreeSet::new(),
    };

    let tools = ["pristine-tar", "sha256sum"];
    let missing_tool = tools.iter().find(|t| !sandogasa_cli::tool_exists(t));
    if let Some(tool) = missing_tool {
        eprintln!("note: {tool} not found, so no orig tarball was recreated to compare");
    }
    for orig in origs {
        let entry = format!("{}.delta", orig.name);
        let mut attempt = |from: Side| match missing_tool {
            None => fresh.recreate(from, orig),
            Some(_) => Ok(Attempt::Untried),
        };
        let mut finding = if there.contains(&entry) {
            match attempt(Side::Remote)? {
                Attempt::Right | Attempt::Untried => continue,
                Attempt::Wrong(why) => Finding::new(
                    "archive-orig-not-recreated",
                    Severity::Warning,
                    format!(
                        "{name}'s pristine-tar branch does not give the archive's {}, \
                         which has the SHA-256 {}: {why}.",
                        orig.name, orig.sha256
                    ),
                ),
            }
        } else {
            Finding::new(
                "archive-orig-not-in-pristine-tar",
                Severity::Warning,
                format!(
                    "{name}'s pristine-tar branch has no entry for {}, so the archive's \
                     tarball cannot be recreated from git.",
                    orig.name
                ),
            )
        };
        let ours = ours.as_deref();
        let own = match here.contains(&entry) {
            true => attempt(Side::Here)?,
            false => Attempt::Wrong(String::new()),
        };
        findings.push(match (own, ours) {
            (Attempt::Right, Some(sha)) if remote.includes_remote(repo, sha) => {
                finding.with_command(format!("git push {name} pristine-tar"))
            }
            (Attempt::Right, _) => {
                finding.message += &format!(
                    " The branch here gives it, but does not include {name}'s: merge \
                     that into it, then push."
                );
                finding
            }
            (Attempt::Untried, _) => {
                finding.message += " The branch here has an entry, which could not be \
                                    tried: check again with pristine-tar installed.";
                finding
            }
            (Attempt::Wrong(_), ours) => remote.with_commit(finding, repo, ours, orig),
        });
    }
    Ok(())
}

/// Whose `pristine-tar` branch.
#[derive(Clone, Copy)]
enum Side {
    Remote,
    Here,
}

/// What came of recreating a tarball.
enum Attempt {
    Right,
    /// What is wrong with it.
    Wrong(String),
    Untried,
}

/// A temporary repository that gets from the remote what a fresh
/// clone would, as far as it is needed.
struct FreshClone<'a> {
    ui: &'a Ui,
    remote: &'a Remote<'a>,
    /// The package's own repository.
    repo: PathBuf,
    /// The remote, as `git fetch` takes it: its name or, where its URL
    /// is a path relative to `repo`, the whole path.
    from: String,
    dir: tempfile::TempDir,
    has_upstream: bool,
    has_all: bool,
}

impl<'a> FreshClone<'a> {
    fn new(ui: &'a Ui, repo: &Path, remote: &'a Remote<'a>) -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(|e| format!("could not make a temp dir: {e}"))?;
        let repo = std::path::absolute(repo).map_err(|e| e.to_string())?;
        let url = git::remote_url(&repo, remote.name())
            .ok_or_else(|| format!("could not read the URL of {}", remote.name()))?;
        let from = match repo.join(&url) {
            path if path.exists() => path.display().to_string(),
            _ => remote.name().to_string(),
        };
        ui.step("Set up a temporary repository to recreate the orig tarballs in");
        let path = dir.path().display().to_string();
        query(ui, &argv(&["git", "init", "--quiet", &path]), &repo)?;
        Ok(FreshClone {
            ui,
            remote,
            repo,
            from,
            dir,
            has_upstream: false,
            has_all: false,
        })
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Run git here. The command as printed names this repository, so
    /// that it never changes the package's own.
    fn git(&self, words: &[&str]) -> Result<String, String> {
        let mut command = argv(&["git", "-C", &self.path().display().to_string()]);
        command.extend(argv(words));
        query(self.ui, &command, self.path())
    }

    /// Fetch with the package's own git configuration, so that the
    /// remote's name works, along with settings such as an SSH command.
    /// The name also keeps a token in the URL out of what is printed.
    fn fetch(&self, from: &str, depth: &str, refs: &[&str]) -> Result<(), String> {
        let config = git::rev_parse(&self.repo, "--git-common-dir")
            .map(|dir| self.repo.join(dir).join("config"))
            .ok_or("could not find the repository's git configuration")?;
        let include = format!("include.path={}", config.display());
        let mut words = vec!["-c", &include, "fetch", "--quiet", "--no-tags"];
        // A partial clone's filter would leave files out here too.
        words.extend(["--no-filter", "--refmap=", "--update-shallow", depth, from]);
        words.extend(refs);
        self.git(&words).map(|_| ())
    }

    /// Get the remote's `name` as `to`. Where this clone has a ref at
    /// the same commit, that has the same content and is much faster;
    /// only what the ref reaches is copied.
    fn fetch_theirs(&self, name: &str, to: &str) -> Result<(), String> {
        let tracking = name
            .strip_prefix("refs/heads/")
            .map(|branch| format!("refs/remotes/{}/{branch}", self.remote.name()));
        let same = [Some(name.to_string()), tracking]
            .into_iter()
            .flatten()
            .find(|own| git::rev_parse(&self.repo, own).as_deref() == self.remote.sha(name));
        if let Some(own) = same {
            let repo = self.repo.display().to_string();
            // A partial clone may not have it all.
            if self
                .fetch(&repo, "--depth=1", &[&format!("+{own}:{to}")])
                .is_ok()
            {
                return Ok(());
            }
        }
        status_line(
            self.ui,
            &format!("Getting {name} from {} ...", self.remote.name()),
        );
        self.fetch(&self.from, "--depth=1", &[&format!("+{name}:{to}")])
    }

    /// The files of the remote's `pristine-tar` branch.
    fn entries_there(&self) -> Result<BTreeSet<String>, String> {
        if self.remote.sha(PRISTINE_TAR).is_none() {
            return Ok(BTreeSet::new());
        }
        self.ui
            .step(&format!("Get {}'s pristine-tar branch", self.remote.name()));
        self.fetch_theirs(PRISTINE_TAR, "refs/check/remote")?;
        Ok(git::top_level_names(self.path(), "refs/check/remote")
            .into_iter()
            .collect())
    }

    /// Get the upstream tag's files: the remote's or, as a missing tag
    /// is a finding of its own, this clone's.
    fn get_upstream(&mut self) -> Result<(), String> {
        if std::mem::replace(&mut self.has_upstream, true) {
            return Ok(());
        }
        let tag = format!("refs/tags/{}", self.remote.upstream_tag);
        self.ui
            .step("Get the upstream release the tarball is made from");
        if self.remote.sha(&tag).is_some() {
            self.fetch_theirs(&tag, &tag)?;
        } else if git::rev_parse(&self.repo, &tag).is_some() {
            let repo = self.repo.display().to_string();
            self.fetch(&repo, "--depth=1", &[&format!("+{tag}:{tag}")])?;
        } else {
            return Ok(());
        }
        // With component tarballs, gbp commits the main one against
        // upstream's tree without their directories, which no commit
        // has.
        if !self.remote.components.is_empty() {
            git::write_tree_without(self.path(), &tag, &self.remote.components)
                .ok_or("could not make the main tarball's tree")?;
        }
        Ok(())
    }

    /// Whether the tree the entry on `branch` was made from is here. An
    /// older entry can name one that only the history has.
    fn has_tree(&self, branch: &str, orig: &ao::Orig) -> bool {
        let id =
            git::show_file(self.path(), branch, &format!("{}.id", orig.name)).unwrap_or_default();
        git::rev_parse(self.path(), &format!("{}^{{tree}}", id.trim())).is_some()
    }

    /// Recreate `orig` from one side's entry for it.
    fn recreate(&mut self, from: Side, orig: &ao::Orig) -> Result<Attempt, String> {
        self.get_upstream()?;
        let (branch, whose) = match from {
            Side::Remote => ("refs/check/remote", self.remote.name()),
            Side::Here => ("refs/check/here", "this clone"),
        };
        if matches!(from, Side::Here) {
            self.fetch(
                &self.repo.display().to_string(),
                "--depth=1",
                &[&format!("+{PRISTINE_TAR}:{branch}")],
            )?;
        }
        if !self.has_tree(branch, orig) && !std::mem::replace(&mut self.has_all, true) {
            self.ui.step(&format!(
                "Get all of {}, for the files the tarball was made from",
                self.remote.name()
            ));
            status_line(
                self.ui,
                &format!("Getting all of {} ...", self.remote.name()),
            );
            self.fetch(
                &self.from,
                // What --unshallow means, without failing when it isn't.
                "--depth=2147483647",
                &["+refs/heads/*:refs/check/all/*", "+refs/tags/*:refs/tags/*"],
            )?;
        }
        let is_main = self.remote.package.component(orig).is_none();
        if !self.has_tree(branch, orig)
            && is_main
            && !self.remote.components.is_empty()
            && git::rev_parse(
                self.path(),
                &format!("refs/tags/{}", self.remote.upstream_tag),
            )
            .is_none()
        {
            eprintln!(
                "note: {} was not recreated to compare, which takes the upstream tag",
                orig.name
            );
            return Ok(Attempt::Untried);
        }

        self.ui
            .step(&format!("Recreate {} from {whose}'s entry", orig.name));
        status_line(self.ui, &format!("Recreating {} ...", orig.name));
        self.git(&["update-ref", PRISTINE_TAR, branch])?;
        // An upstream .gitattributes can leave files out of what git
        // exports or change them. gbp clone turns that off, so try it
        // that way first, and as plain git has it if that fails.
        let attributes = self.path().join(".git/info/attributes");
        std::fs::create_dir_all(self.path().join(".git/info"))
            .and_then(|()| std::fs::write(&attributes, DEFUSED))
            .map_err(|e| format!("could not set up a temporary repository: {e}"))?;
        let attempt = self.checkout(orig)?;
        if matches!(attempt, Attempt::Right) {
            return Ok(attempt);
        }
        std::fs::remove_file(&attributes).map_err(|e| e.to_string())?;
        Ok(match self.checkout(orig)? {
            Attempt::Right => Attempt::Right,
            _ => attempt,
        })
    }

    /// Run `pristine-tar` for `orig` and compare what it gives.
    fn checkout(&self, orig: &ao::Orig) -> Result<Attempt, String> {
        let run = |argv: &[String]| {
            run_harmless(self.ui, argv, self.path())
                .map_err(|e| format!("could not run {}: {e}", argv[0]))
        };
        let file = self.path().join(&orig.name).display().to_string();
        let (code, out) = run(&argv(&["pristine-tar", "checkout", &file]))?;
        if code != 0 {
            let why = out.lines().rfind(|line| !line.trim().is_empty());
            return Ok(Attempt::Wrong(printable(
                why.unwrap_or("pristine-tar failed"),
            )));
        }
        let (_, out) = run(&ao::sha256sum_argv(&file))?;
        Ok(match ao::parse_sha256sum(&out) {
            Some(hash) if hash == orig.sha256.to_lowercase() => Attempt::Right,
            Some(hash) => Attempt::Wrong(format!("it gives one with {hash}")),
            None => Attempt::Wrong("its checksum could not be read".to_string()),
        })
    }
}

/// Say what debaudit found for this version, as a second opinion: it
/// can be older than the last push, so a failure is a note.
fn debaudit(
    ui: &Ui,
    repo: &Path,
    package: &Package,
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    ui.step("Look up debaudit's results for this version");
    let mut failed = Vec::new();
    let mut error = None;
    for audit in AUDITS {
        let result = query(ui, &ao::curl_argv(&audit_url(audit, package)), repo)
            .and_then(|out| audit_result(&out, package));
        let result = match result {
            Ok(result) => result,
            Err(why) => {
                error = Some(why);
                break;
            }
        };
        match result {
            Some(result) if result.passed() => {
                eprintln!("note: debaudit {}", result.line(audit));
            }
            Some(result) => failed.push(result.line(audit)),
            None => eprintln!(
                "note: debaudit has no {audit} result for {} {}",
                package.source, package.version
            ),
        }
    }
    if !failed.is_empty() {
        findings.push(
            Finding::new(
                "debaudit-failed",
                Severity::Note,
                format!(
                    "debaudit could not reproduce {} {} from git. A result can be \
                     older than the last push.",
                    package.source, package.version
                ),
            )
            .with_items(failed),
        );
    }
    error.map_or(Ok(()), Err)
}

/// debaudit's results of one audit for a package's version. Its filters
/// also give names and versions that only contain these.
fn audit_url(audit: &str, package: &Package) -> String {
    let encode = |text: &str| -> String {
        text.bytes()
            .map(|b| match b {
                b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'.' | b'_' | b'~' => {
                    char::from(b).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    format!(
        "{DEBAUDIT}/api/v1/datatables/{audit}_results?draw=1&start=0&length=500\
         &source={}&version={}",
        encode(package.source),
        encode(package.version)
    )
}

/// The result for this package's version in debaudit's answer.
fn audit_result(json: &str, package: &Package) -> Result<Option<AuditResult>, String> {
    #[derive(serde::Deserialize)]
    struct Answer {
        data: Vec<AuditResult>,
    }
    let answer: Answer =
        serde_json::from_str(json).map_err(|e| format!("could not read debaudit's answer: {e}"))?;
    Ok(answer
        .data
        .into_iter()
        .find(|r| r.source == package.source && r.version == package.version))
}

/// What a command printed, or an error naming it when it failed.
pub(crate) fn query(ui: &Ui, argv: &[String], cwd: &Path) -> Result<String, String> {
    match query_harmless(ui, argv, cwd) {
        Ok((0, out, _)) => Ok(out),
        Ok((code, _, err)) => Err(format!(
            "{} failed (exit {code}): {}",
            printable(&argv.join(" ")),
            printable(err.trim())
        )),
        Err(e) => Err(format!("could not run {}: {e}", argv[0])),
    }
}

pub(crate) fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: Package = Package {
        source: "foofmt",
        version: "0.4.0-1",
        remote: "origin",
    };

    fn refs(names: &[&str]) -> BTreeMap<String, String> {
        names
            .iter()
            .map(|n| (n.to_string(), "1234".to_string()))
            .collect()
    }

    #[test]
    fn the_newest_version_in_unstable_is_compared() {
        let out = "foofmt | 0.3.2-1 | testing | source\n\
                   foofmt | 0.3.2-1 | unstable/contrib | source\n\
                   foofmt | 0.4.0-1 | unstable/contrib | source\n\
                   foofmt | 0.5.0-1 | experimental | source\n\
                   other | 9 | unstable | source\n";
        let found = in_unstable(out, "foofmt").unwrap().unwrap();
        assert_eq!(
            (found.version.as_str(), found.component.as_str()),
            ("0.4.0-1", "contrib")
        );
        assert_eq!(in_unstable(out, "none"), Ok(None));
        assert!(in_unstable("<html>\n", "foofmt").is_err());
    }

    #[test]
    fn refs_are_read_past_what_ssh_prints() {
        let found = remote_refs("Welcome!\nabc\tHEAD\ndef\trefs/tags/debian/1.0-1\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found["refs/tags/debian/1.0-1"], "def");
    }

    #[test]
    fn a_tag_that_is_only_here_comes_with_the_push() {
        let conf = gbpconf::parse("[DEFAULT]\nupstream-tag = %(version)s\n");
        let refs = refs(&["refs/tags/0.4.0"]);
        assert_eq!(upstream_tag_finding(&PACKAGE, &conf, &refs, |_| true), None);
        let found = [debian_tag_finding(&PACKAGE, &conf, &refs, |_| true).unwrap()];
        assert_eq!(found[0].check, "archive-debian-tag-missing");
        assert_eq!(
            found[0].command.as_deref(),
            Some("git push origin tag debian/0.4.0-1")
        );
        assert!(!found[0].message.contains("not here either"));
    }

    #[test]
    fn a_tag_that_is_nowhere_says_what_to_do() {
        let conf = gbpconf::parse("[DEFAULT]\npristine-tar = True\n");
        let found = [
            debian_tag_finding(&PACKAGE, &conf, &refs(&[]), |_| false).unwrap(),
            upstream_tag_finding(&PACKAGE, &conf, &refs(&[]), |_| false).unwrap(),
        ];
        for finding in &found {
            assert!(finding.message.contains("not here either"), "{finding:?}");
            assert_eq!(finding.command, None);
        }
    }

    #[test]
    fn a_ppa_branch_still_looks_for_the_debian_tag() {
        let conf = gbpconf::parse("[DEFAULT]\ndebian-tag = ubuntu/%(version)s\n");
        let found = debian_tag_finding(&PACKAGE, &conf, &refs(&[]), |_| false).unwrap();
        assert!(found.message.contains("no tag debian/0.4.0-1"), "{found:?}");
        let refs = refs(&["refs/tags/debian/0.4.0-1"]);
        assert_eq!(debian_tag_finding(&PACKAGE, &conf, &refs, |_| false), None);
        // Nothing says the packaging has upstream tags.
        assert_eq!(
            upstream_tag_finding(&PACKAGE, &conf, &refs, |_| false),
            None
        );
    }

    #[test]
    fn a_native_package_is_told_by_its_files() {
        let dsc = "Checksums-Sha256:\n ab 5 foo_1.0-1.tar.xz\n";
        assert!(is_native(dsc, "foo"));
        assert!(!is_native(
            "Checksums-Sha256:\n ab 5 foo_1.0-1.debian.tar.xz\n",
            "foo"
        ));
        assert!(!is_native("Files:\n ab 5 foo_1.0.orig.tar.xz\n", "foo"));
        assert!(!is_native("<html>", "foo"));
    }

    #[test]
    fn a_compression_other_than_the_archives_is_found() {
        let origs =
            ["foofmt_0.4.0.orig-x.tar.gz", "foofmt_0.4.0.orig.tar.xz"].map(|name| ao::Orig {
                name: name.to_string(),
                sha256: String::new(),
            });
        let finding = |value: &str| {
            let conf = gbpconf::parse(&format!("[DEFAULT]\n{value}\n"));
            compression_finding(&PACKAGE, &conf, &origs)
        };
        let found = finding("compression = gzip").unwrap();
        assert!(found.message.contains("is a .tar.xz"), "{}", found.message);
        assert!(finding("compression = xz").is_none());
        assert!(finding("compression = auto").is_none());
        assert!(finding("").is_none());
    }

    #[test]
    fn debaudits_filters_are_narrowed_to_this_version() {
        let package = Package {
            source: "g++",
            version: "1:2.0~a-1",
            ..PACKAGE
        };
        assert!(
            audit_url("git2dsc", &package).ends_with("&source=g%2B%2B&version=1%3A2.0~a-1"),
            "{}",
            audit_url("git2dsc", &package)
        );
        let row = |source: &str, version: &str, diagnostic: &str| {
            serde_json::json!({
                "source": source, "version": version, "dsc_sha256": "ab",
                "diagnostic": diagnostic, "ts": "2026-12-04T10:00:00.1", "release": "sid",
            })
        };
        let json = serde_json::json!({"data": [
            row("foofmt-x", "0.4.0-1", "900 - other"),
            row("foofmt", "0.4.0-1~bpo13+1", "900 - other"),
            row("foofmt", "0.4.0-1", "310 - no commit"),
        ]});
        let found = audit_result(&json.to_string(), &PACKAGE).unwrap().unwrap();
        assert!(!found.passed());
        assert_eq!(
            found.line("git2orig"),
            "git2orig: 310 - no commit, checked 2026-12-04, \
             https://debaudit.debian.net/git2orig/result/ab"
        );
        assert_eq!(audit_result("{\"data\": []}", &PACKAGE), Ok(None));
        assert!(audit_result("<html>", &PACKAGE).is_err());
    }
}
