// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Rust wrapper for the [fedrq](https://github.com/gotmax23/fedrq) CLI tool
//! for querying Fedora and EPEL RPM repositories.

use std::fmt;
use std::path::PathBuf;
use std::process::Command;

/// Options for fedrq queries, built with [`Fedrq::for_branch`] or
/// [`Fedrq::default`] and the `with_` methods, so an option added later
/// is not a breaking change.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Fedrq {
    /// Branch/release to query (e.g. "rawhide", "f41", "epel9").
    pub branch: Option<String>,
    /// Repository class (e.g. "@base", "@testing"), which replaces the
    /// branch's own repositories (`-r`).
    pub repo: Option<String>,
    /// Repositories queried as well as the branch's (`-e`), such as a
    /// SIG's published repository, `@baseurl:<url>`.
    pub enabled: Vec<String>,
    /// The architecture whose packages are queried, instead of this
    /// machine's (`--forcearch`): a package built only for another
    /// architecture is not in this machine's repositories.
    pub forcearch: Option<String>,
    /// A script run with `sh` in place of `fedrq`, for tests.
    stand_in: Option<PathBuf>,
}

impl Fedrq {
    /// Queries of `branch` in its own repositories.
    pub fn for_branch(branch: impl Into<String>) -> Self {
        Self::default().with_branch(Some(branch.into()))
    }

    /// The same queries, of `branch` (fedrq's default when `None`).
    pub fn with_branch(mut self, branch: Option<String>) -> Self {
        self.branch = branch;
        self
    }

    /// The same queries, in the repository class `repo` instead of the
    /// branch's own repositories (`-r`), when given.
    pub fn with_repo(mut self, repo: Option<String>) -> Self {
        self.repo = repo;
        self
    }

    /// The same queries, also reading `repos` (`-e`), in addition to
    /// any already added.
    pub fn with_enabled(mut self, repos: Vec<String>) -> Self {
        self.enabled.extend(repos);
        self
    }

    /// The same queries, of the packages built for `arch` instead of
    /// this machine's (`--forcearch`), when given: `grub2-efi-x64` is
    /// built for x86_64 alone, so a query from aarch64 does not find it
    /// without.
    pub fn with_forcearch(mut self, arch: Option<String>) -> Self {
        self.forcearch = arch;
        self
    }

    /// The same queries, answered by running `sh <script>` with
    /// fedrq's arguments instead of `fedrq`, so a test can fake fedrq
    /// without touching `PATH`, which every test thread shares.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_stand_in(mut self, script: impl Into<PathBuf>) -> Self {
        self.stand_in = Some(script.into());
        self
    }
}

/// Errors from fedrq invocations.
#[derive(Debug)]
pub enum Error {
    /// Failed to spawn the fedrq process.
    Spawn(std::io::Error),
    /// fedrq exited with a non-zero status.
    Exit {
        status: std::process::ExitStatus,
        stderr: String,
    },
    /// fedrq's output was not the JSON it was asked for.
    Parse(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Spawn(e) => write!(f, "failed to run fedrq: {e}"),
            Error::Exit { status, stderr } => {
                write!(f, "fedrq exited with {status}")?;
                if !stderr.is_empty() {
                    write!(f, ": {stderr}")?;
                }
                Ok(())
            }
            Error::Parse(e) => write!(f, "unexpected fedrq output: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// One package from a `fedrq … -F json:…` query.
///
/// Fields beyond `name` and `repoid` are filled only when the query
/// asked the formatter for them; the serde defaults absorb the rest.
/// `source_name` is `None` for source packages themselves.
#[derive(Debug, Clone, serde::Deserialize)]
#[non_exhaustive]
pub struct PkgInfo {
    /// Binary (or source) package name.
    pub name: String,
    /// Runtime Requires, raw dependency strings.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Provides, raw capability strings.
    #[serde(default)]
    pub provides: Vec<String>,
    /// Source package name, for a binary package.
    #[serde(default)]
    pub source_name: Option<String>,
    /// Repository the package came from (e.g. `epel`,
    /// `centos-hyperscale`, `fedrq-centos-stream-baseos`).
    #[serde(default)]
    pub repoid: String,
    /// Version, when the query asked for it (see
    /// [`Fedrq::providers_vr_info`]); `None` otherwise.
    #[serde(default)]
    pub version: Option<String>,
    /// Release, when the query asked for it; `None` otherwise.
    #[serde(default)]
    pub release: Option<String>,
    /// The files the package ships, when the query asked for them (see
    /// [`Fedrq::file_providers_info`]); empty otherwise.
    #[serde(default)]
    pub files: Vec<String>,
}

/// A package that answers to a name, a Provide or a file path, as
/// [`Fedrq::providers`] lists them: enough to tell a source package
/// from a binary one, what a binary one was built from, and whose build
/// it is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Provider {
    /// The package's own name.
    pub name: String,
    /// Its architecture: `src` for a source package.
    pub arch: String,
    /// The source package a binary package was built from; `None` for a
    /// source package.
    pub source: Option<String>,
    /// Its release, dist tag included (`3.el10`, `1.hs.el10`).
    pub release: String,
    /// Its Vendor tag (`CentOS`, `Fedora Project`), when it has one.
    pub vendor: Option<String>,
}

impl Provider {
    /// A provider, field by field: for callers that fake a lookup.
    pub fn new(
        name: impl Into<String>,
        arch: impl Into<String>,
        source: Option<&str>,
        release: impl Into<String>,
        vendor: Option<&str>,
    ) -> Self {
        Self {
            name: name.into(),
            arch: arch.into(),
            source: source.map(str::to_string),
            release: release.into(),
            vendor: vendor.map(str::to_string),
        }
    }

    /// Whether it is a source package.
    pub fn is_source(&self) -> bool {
        self.arch == "src" || self.arch == "nosrc"
    }
}

/// Every path a file may be shipped under for a requirement on `path`:
/// the path itself, then where the merges put it. `/bin`, `/sbin`,
/// `/lib` and `/lib64` are symlinks into `/usr`, and since Fedora 42
/// `/usr/sbin` is a symlink to `/usr/bin`, so a requirement on
/// `/sbin/nologin` is met by a package shipping `/usr/bin/nologin`.
pub fn merged_paths(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    let under_usr = ["/bin/", "/sbin/", "/lib/", "/lib64/"]
        .iter()
        .find(|top| path.starts_with(**top))
        .map(|_| format!("/usr{path}"));
    if let Some(u) = &under_usr {
        out.push(u.clone());
    }
    let usr = under_usr.as_deref().unwrap_or(path);
    if let Some(rest) = usr.strip_prefix("/usr/sbin/") {
        out.push(format!("/usr/bin/{rest}"));
    }
    out
}

/// The capability name of a dependency string: `foo >= 1.2` → `foo`,
/// `crate(x/default) < 2~` → `crate(x/default)`.
pub fn dep_name(dep: &str) -> &str {
    dep.split_whitespace().next().unwrap_or(dep)
}

/// Trim the parentheses a boolean expression leaves on an operand
/// (`(foo` → `foo`), keeping those that belong to a capability name
/// (`crate(x/default)` is already balanced).
fn trim_parens(tok: &str) -> &str {
    let balance = |s: &str| s.matches('(').count() as isize - s.matches(')').count() as isize;
    let mut tok = tok;
    while balance(tok) > 0
        && let Some(rest) = tok.strip_prefix('(')
    {
        tok = rest;
    }
    while balance(tok) < 0
        && let Some(rest) = tok.strip_suffix(')')
    {
        tok = rest;
    }
    tok
}

/// Whether a token is an RPM version-comparison operator.
fn is_op(tok: &str) -> bool {
    matches!(tok, ">=" | "<=" | ">" | "<" | "=")
}

/// One term of a dependency: a capability, and the version constraint
/// written against it when there is one.
type DepTerm<'a> = (&'a str, Option<(&'a str, &'a str)>);

/// A dependency's terms — each a capability and the version
/// constraint on it — and whether meeting any one of them is enough.
///
/// A plain dependency is a single term. A boolean (rich) one is its
/// operands. `and`, `or`, `else` and `with` each introduce another
/// term, while the operand after `if`, `unless` or `without` states a
/// condition rather than something to install and is left out. `or`
/// and `else` offer alternatives, so any term will do; otherwise the
/// provider has to meet them all, which is what makes the version
/// range the Rust macros write — `(crate(foo) >= 1.0.0 with
/// crate(foo) < 2.0.0~)` — mean one package inside both bounds.
///
/// `with` in particular asks for a single package carrying both
/// operands, so treating its right-hand side as a condition would
/// drop the upper bound and let any newer version through.
fn dep_terms(dep: &str) -> (Vec<DepTerm<'_>>, bool) {
    let dep = dep.trim();
    let Some(inner) = dep.strip_prefix('(').and_then(|d| d.strip_suffix(')')) else {
        let mut parts = dep.split_whitespace();
        let name = parts.next().unwrap_or(dep);
        let constraint = match (parts.next(), parts.next()) {
            (Some(op), Some(ver)) if is_op(op) => Some((op, ver)),
            _ => None,
        };
        return (vec![(name, constraint)], false);
    };
    let mut terms: Vec<DepTerm<'_>> = Vec::new();
    let mut any = false;
    let mut skip_next = false;
    // The term an operator would constrain, unset once a keyword or a
    // skipped condition intervenes.
    let mut open: Option<usize> = None;
    let mut tokens = inner.split_whitespace();
    while let Some(tok) = tokens.next() {
        open = match tok {
            "or" | "else" => {
                any = true;
                skip_next = false;
                None
            }
            "and" | "with" => {
                skip_next = false;
                None
            }
            "if" | "unless" | "without" => {
                skip_next = true;
                None
            }
            _ if is_op(tok) => {
                if let (Some(i), Some(ver)) = (open, tokens.next()) {
                    terms[i].1 = Some((tok, ver));
                }
                open
            }
            _ if std::mem::take(&mut skip_next) => None,
            _ => {
                terms.push((trim_parens(tok), None));
                Some(terms.len() - 1)
            }
        };
    }
    (terms, any)
}

/// The capability a dependency is conditioned on, when meeting it is
/// the only thing that makes the dependency a requirement at all.
///
/// `(A if B)` requires A only where B is installed, so a target
/// without B has no requirement here. `(A if B else C)` always
/// requires one of the two and `(A unless B)` requires A precisely
/// where B is absent, so neither is conditional in that sense and both
/// return `None`.
pub fn dep_condition(dep: &str) -> Option<&str> {
    let dep = dep.trim();
    let inner = dep.strip_prefix('(').and_then(|d| d.strip_suffix(')'))?;
    let mut tokens = inner.split_whitespace().skip_while(|t| *t != "if");
    tokens.next()?;
    let condition = trim_parens(tokens.next()?);
    // An `else` gives the dependency something to require either way.
    (!tokens.any(|t| t == "else")).then_some(condition)
}

/// The capability names a dependency can be satisfied by: one for a
/// plain dependency, and for a boolean (rich) one every operand a
/// provider has to carry.
///
/// The Rust macros write every crate dependency as a version range,
/// `(crate(foo/default) >= 1.0.0 with crate(foo/default) < 2.0.0~)`,
/// so treating the whole expression as one name loses the provider
/// (the first token would be `(crate(foo/default)`, parenthesis and
/// all). A name repeated by both ends of a range is returned twice;
/// callers that care about the constraints want [`PkgInfo::satisfies`].
pub fn dep_names(dep: &str) -> Vec<&str> {
    dep_terms(dep).0.into_iter().map(|(name, _)| name).collect()
}

/// Split a Provides entry into its capability and version
/// (`crate(foo) = 1.2` → `("crate(foo)", Some("1.2"))`).
fn provide_parts(provide: &str) -> (&str, Option<&str>) {
    let mut parts = provide.split_whitespace();
    let name = parts.next().unwrap_or(provide);
    match (parts.next(), parts.next()) {
        (Some("="), Some(ver)) => (name, Some(ver)),
        _ => (name, None),
    }
}

impl PkgInfo {
    /// Whether one of this package's terms is met: a Provides (or
    /// the package's own name) carrying `name`, at a version the
    /// constraint accepts when both sides state one.
    fn term_met(&self, name: &str, constraint: Option<(&str, &str)>) -> bool {
        let accepts = |version: Option<&str>| match (constraint, version) {
            (Some((op, required)), Some(v)) => {
                sandogasa_rpmvercmp::constraint_satisfied(v, op, required)
            }
            // Nothing to compare: a bare capability, or a provider
            // that states no version.
            _ => true,
        };
        let mut stated = self
            .provides
            .iter()
            .map(|pr| provide_parts(pr))
            .filter(|(pname, _)| *pname == name)
            .peekable();
        if stated.peek().is_some() {
            // The package states this capability, so its own name adds
            // nothing: a version outside the constraint is a miss, not
            // a reason to fall back to an unversioned match.
            return stated.any(|(_, pver)| accepts(pver));
        }
        self.name == name && accepts(self.vr().as_deref())
    }

    /// Whether this package satisfies `dep`: by exact Provides match,
    /// or by meeting the dependency's terms ([`dep_terms`]) — every
    /// one of them, or any single one when the dependency offers
    /// alternatives.
    ///
    /// The version constraint is checked here rather than left to
    /// fedrq. A package only appears in a `-P` answer if it satisfied
    /// the constraint, but a batched answer is the union over several
    /// dependencies, so a provider that came back for `>= 0.7.0` must
    /// not be attributed to a `< 0.7.0~` dependency asked in the same
    /// query.
    pub fn satisfies(&self, dep: &str) -> bool {
        if self.provides.iter().any(|pr| pr == dep) {
            return true;
        }
        let (terms, any) = dep_terms(dep);
        if any {
            terms.iter().any(|(name, c)| self.term_met(name, *c))
        } else {
            !terms.is_empty() && terms.iter().all(|(name, c)| self.term_met(name, *c))
        }
    }

    /// The version this package states for `capability`, which is the
    /// capability's own and not the package's: freetype-devel 2.13.2
    /// provides `pkgconfig(freetype2) = 26.1.20`, and a constraint
    /// written against the capability has to be measured against that.
    ///
    /// `None` when the package does not state the capability, or
    /// states it without a version.
    pub fn capability_version(&self, capability: &str) -> Option<&str> {
        self.provides.iter().find_map(|pr| {
            let (name, version) = provide_parts(pr);
            (name == capability).then_some(version).flatten()
        })
    }

    /// Build a package record from parts — for callers that
    /// reconstruct packages from stored data rather than a fedrq
    /// answer (the struct is `#[non_exhaustive]`, so a literal
    /// cannot be written outside this crate).
    pub fn new(
        name: impl Into<String>,
        requires: Vec<String>,
        provides: Vec<String>,
        source_name: Option<String>,
        repoid: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            requires,
            provides,
            source_name,
            repoid: repoid.into(),
            version: None,
            release: None,
            files: Vec::new(),
        }
    }

    /// `version-release`, when the record carries both.
    pub fn vr(&self) -> Option<String> {
        match (&self.version, &self.release) {
            (Some(v), Some(r)) if !v.is_empty() && !r.is_empty() => Some(format!("{v}-{r}")),
            _ => None,
        }
    }
}

/// The XDG cache base (`$XDG_CACHE_HOME`, default `~/.cache`), via
/// the `dirs` crate — which also implements the spec's rule that a
/// *relative* `$XDG_CACHE_HOME` is invalid and must be ignored.
fn cache_base() -> PathBuf {
    dirs::cache_dir()
        .expect("cannot determine the cache directory: set XDG_CACHE_HOME (absolute) or HOME")
}

/// Return the fedrq smartcache directory (`$XDG_CACHE_HOME/fedrq`).
/// The base-distro branch an EPEL branch layers over, which is also
/// the branch fedrq has to be asked about to see the whole picture:
/// an `epel*` branch carries EPEL's own content and nothing of the
/// distribution beneath it, so `fedrq pkgs -b epel10 -P go` finds
/// nothing while `golang` sits in c10s.
///
/// EPEL 9 is the odd one: c9s layers epel9 *and* epel9-next, so
/// AlmaLinux stands in for RHEL 9. A base branch maps to itself, so a
/// caller can pass either.
pub fn epel_base_branch(branch: &str) -> Option<&'static str> {
    if branch.starts_with("epel10") || branch == "c10s" {
        Some("c10s")
    } else if branch.starts_with("epel9") || branch == "c9s" || branch == "al9" {
        Some("al9")
    } else if branch.starts_with("epel8") || branch == "al8" {
        Some("al8")
    } else {
        None
    }
}

/// The EPEL branch whose updates-testing serves a base-distro target.
///
/// The CBS pattern names the base and layers EPEL over it — `-b c10s
/// -r @epel` — and fedrq has no testing class for that shape: c10s
/// knows nothing of `@epel-testing`. EPEL's own branch does, so the
/// mapping runs the other way from [`epel_base_branch`].
pub fn epel_branch_for_base(branch: &str) -> Option<&'static str> {
    match branch {
        "c10s" => Some("epel10"),
        "c9s" | "al9" => Some("epel9"),
        "al8" => Some("epel8"),
        _ => None,
    }
}

/// The `-b`/`-r` arguments that ask fedrq about everything visible on
/// `branch`.
///
/// An EPEL branch is asked as its base distro with EPEL layered over
/// it, which is additive: `-b c10s -r @epel` answers for `bash` as
/// well as for an EPEL package. Anything else is asked as itself.
pub fn branch_args(branch: &str) -> Vec<&str> {
    match epel_base_branch(branch) {
        Some(base) if branch.starts_with("epel") => vec!["-b", base, "-r", "@epel"],
        _ => vec!["-b", branch],
    }
}

pub fn cache_dir() -> PathBuf {
    cache_base().join("fedrq")
}

/// Return the libdnf5 metadata cache directory
/// (`$XDG_CACHE_HOME/libdnf5`). This is the system dnf/libdnf5 cache,
/// distinct from fedrq's smartcache: queries for the *host's own*
/// Fedora release reuse it, so it can serve stale metadata for the
/// native branch even after the smartcache is cleared.
pub fn libdnf5_cache_dir() -> PathBuf {
    cache_base().join("libdnf5")
}

/// Remove both the fedrq smartcache and the libdnf5 metadata cache so
/// the next query refetches fresh metadata for every branch (native or
/// not). Use after an action that changes repo contents server-side
/// (e.g. `koji regen-repo`): clearing only the smartcache leaves
/// libdnf5 serving the pre-regen metadata for the host's native branch.
pub fn clear_all_caches() -> std::io::Result<()> {
    clear_caches_in(&cache_dir(), &libdnf5_cache_dir())
}

/// Expire one repo's cached metadata — every entry named
/// `<repoid>-<hash>` or `<repoid>.solv` under any branch directory of
/// the smartcache (fedrq names those by release number, `45` for f45,
/// so they are not looked up by branch) and under the libdnf5 cache —
/// so the next query refetches just that repo. For repos that change
/// by the minute, like a staging COPR or a Koji side tag, where the
/// day-old cache of the branch itself is still fine.
pub fn expire_repo_cache(repoid_prefix: &str) -> std::io::Result<usize> {
    expire_repo_cache_in(&cache_dir(), &libdnf5_cache_dir(), repoid_prefix)
}

/// The start of the repoid fedrq gives a Koji tag's repo (`@koji:<tag>`):
/// the repo URL with `/` and `$` flattened,
/// `https:__kojipkgs.fedoraproject.org_repos_<tag>_latest__basearch`.
pub fn koji_repoid_prefix(tag: &str) -> String {
    format!("https:__kojipkgs.fedoraproject.org_repos_{tag}_")
}

/// Remove `dir`'s entries whose file name starts with `prefix`;
/// a missing `dir` is nothing to do.
fn remove_prefixed(dir: &std::path::Path, prefix: &str) -> std::io::Result<usize> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(0);
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(prefix) {
            let path = entry.path();
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_if_present(dir: &std::path::Path) -> std::io::Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// [`clear_all_caches`], given the two cache directories.
fn clear_caches_in(cache: &std::path::Path, libdnf5: &std::path::Path) -> std::io::Result<()> {
    remove_if_present(cache)?;
    remove_if_present(libdnf5)
}

/// [`expire_repo_cache`], given the two cache directories.
fn expire_repo_cache_in(
    cache: &std::path::Path,
    libdnf5: &std::path::Path,
    repoid_prefix: &str,
) -> std::io::Result<usize> {
    let mut removed = remove_prefixed(libdnf5, repoid_prefix)?;
    if let Ok(branches) = std::fs::read_dir(cache) {
        for entry in branches {
            let path = entry?.path();
            if path.is_dir() {
                removed += remove_prefixed(&path, repoid_prefix)?;
            }
        }
    }
    Ok(removed)
}

impl Fedrq {
    /// `fedrq`, or the test's stand-in for it.
    fn command(&self) -> Command {
        match &self.stand_in {
            Some(script) => {
                let mut cmd = Command::new("sh");
                cmd.arg(script);
                cmd
            }
            None => Command::new("fedrq"),
        }
    }

    /// The branch and the repositories, which every subcommand takes.
    fn apply_repos(&self, cmd: &mut Command) {
        if let Some(branch) = &self.branch {
            cmd.args(["-b", branch]);
        }
        if let Some(repo) = &self.repo {
            cmd.args(["-r", repo]);
        }
        for repo in &self.enabled {
            cmd.args(["-e", repo]);
        }
    }

    /// What a query takes: the repositories, and the architecture
    /// whose packages it asks about.
    fn apply_opts(&self, cmd: &mut Command) {
        self.apply_repos(cmd);
        if let Some(arch) = &self.forcearch {
            cmd.args(["--forcearch", arch]);
        }
    }

    fn run_raw(cmd: &mut Command) -> Result<String, Error> {
        let output = cmd.output().map_err(Error::Spawn)?;

        if !output.status.success() {
            return Err(Error::Exit {
                status: output.status,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }

        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn run(cmd: &mut Command) -> Result<Vec<String>, Error> {
        let stdout = Self::run_raw(cmd)?;
        let lines: Vec<String> = stdout
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        Ok(lines)
    }

    /// The repos this branch/repo combination enables (`fedrq
    /// repolist`), one id per line — and, before any query, the cheap
    /// way to learn that fedrq refuses the combination at all: a
    /// release with no such group, an unknown branch. Every query
    /// helper reports such a failure too, but callers that fold an
    /// error into "no packages" would read it as an empty repo.
    ///
    /// The list is the same for every architecture, and `fedrq
    /// repolist` takes no `--forcearch`, so [`Fedrq::forcearch`] is
    /// not passed.
    pub fn repolist(&self) -> Result<Vec<String>, Error> {
        let mut cmd = self.command();
        cmd.arg("repolist");
        self.apply_repos(&mut cmd);
        Self::run(&mut cmd)
    }

    /// Run `fedrq <args>... [opts] -- <operands>...` and return the
    /// trimmed, non-empty output lines. All queries funnel through
    /// here so the branch/repo options and the `--` separator (which
    /// keeps an operand starting with `-` from being read as a flag)
    /// are applied uniformly.
    /// The command a query would run, built but not spawned.
    ///
    /// Split out so a test can read back what fedrq is being asked
    /// without a stub binary on `PATH` or an environment variable —
    /// both of which are global, and Rust's test threads run in
    /// parallel. `Command::get_args` is the whole mechanism.
    fn query_command<S: AsRef<std::ffi::OsStr>>(&self, args: &[&str], operands: &[S]) -> Command {
        let mut cmd = self.command();
        cmd.args(args);
        self.apply_opts(&mut cmd);
        cmd.arg("--");
        cmd.args(operands);
        cmd
    }

    fn query<S: AsRef<std::ffi::OsStr>>(
        &self,
        args: &[&str],
        operands: &[S],
    ) -> Result<Vec<String>, Error> {
        Self::run(&mut self.query_command(args, operands))
    }

    /// Run `fedrq <args>… [opts] -- <operands>…` with a `json:`
    /// formatter and parse the array it prints.
    fn query_json<S: AsRef<std::ffi::OsStr>>(
        &self,
        args: &[&str],
        operands: &[S],
    ) -> Result<Vec<PkgInfo>, Error> {
        let raw = Self::run_raw(&mut self.json_command(args, operands))?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse(e.to_string()))
    }

    /// The command [`Self::query_json`] runs.
    fn json_command<S: AsRef<std::ffi::OsStr>>(&self, args: &[&str], operands: &[S]) -> Command {
        let mut cmd = self.command();
        cmd.args(args);
        self.apply_opts(&mut cmd);
        cmd.arg("--");
        cmd.args(operands);
        cmd
    }

    /// Run `fedrq subpkgs -S -F <formatter> <srpm>` and return one entry per line.
    fn subpkgs_query(&self, formatter: &str, srpm: &str) -> Result<Vec<String>, Error> {
        self.query(&["subpkgs", "-S", "-F", formatter], &[srpm])
    }

    /// Return the Provides of all subpackages of a source package.
    pub fn subpkgs_provides(&self, srpm: &str) -> Result<Vec<String>, Error> {
        self.subpkgs_query("provides", srpm)
    }

    /// Return the Requires of all subpackages of a source package.
    pub fn subpkgs_requires(&self, srpm: &str) -> Result<Vec<String>, Error> {
        self.subpkgs_query("requires", srpm)
    }

    /// Return the names of all subpackages of a source package.
    pub fn subpkgs_names(&self, srpm: &str) -> Result<Vec<String>, Error> {
        self.subpkgs_query("name", srpm)
    }

    /// Return `(name, version, release)` for every subpackage of a
    /// source package.
    ///
    /// Lets callers verify whether a given repo actually contains
    /// the expected V-R of an update (the bare `subpkgs_names`
    /// query can't distinguish old vs. new content).
    pub fn subpkgs_nvrs(&self, srpm: &str) -> Result<Vec<(String, String, String)>, Error> {
        Ok(parse_3col(
            self.subpkgs_query("line:name,version,release", srpm)?,
        ))
    }

    /// Return source package names that require any of the given packages.
    ///
    /// Returns an empty list if `packages` is empty (the package may not
    /// exist on this branch).
    pub fn whatrequires(&self, packages: &[String]) -> Result<Vec<String>, Error> {
        if packages.is_empty() {
            return Ok(vec![]);
        }
        self.query(&["whatrequires", "-F", "source"], packages)
    }

    /// Like [`Self::whatrequires`] but returning `(binary, source)`
    /// pairs — so a feature subpackage (`foo+bar`) is visible as such
    /// (its name carries the `+`) while still resolving to its true
    /// source, which is not derivable from the binary name by string
    /// surgery (`python3-dulwich+merge`'s source is `python-dulwich`).
    pub fn whatrequires_binaries(
        &self,
        packages: &[String],
    ) -> Result<Vec<(String, String)>, Error> {
        if packages.is_empty() {
            return Ok(vec![]);
        }
        let rows = self.query(&["whatrequires", "-F", "line:name,source"], packages)?;
        Ok(binary_source_pairs(rows))
    }

    /// Like [`Self::whatrequires_binaries`], but binary packages only
    /// (`whatrequires -S`): source packages, which require what they
    /// BuildRequire, are left out. Answers "which built packages
    /// depend on this one", e.g. which `-devel` packages pull in a
    /// library's headers.
    pub fn whatrequires_notsrc(&self, packages: &[String]) -> Result<Vec<(String, String)>, Error> {
        if packages.is_empty() {
            return Ok(vec![]);
        }
        let rows = Self::run(&mut self.whatrequires_notsrc_command(packages))?;
        Ok(binary_source_pairs(rows))
    }

    /// Like [`Self::whatrequires_notsrc`], with each binary package's
    /// runtime Requires, so a caller can tell which of `packages` (or
    /// capabilities) each one requires: one fedrq invocation for all.
    pub fn whatrequires_notsrc_info(&self, packages: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if packages.is_empty() {
            return Ok(vec![]);
        }
        let raw = Self::run_raw(&mut self.whatrequires_notsrc_info_command(packages))?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse(e.to_string()))
    }

    /// The command [`Self::whatrequires_notsrc_info`] runs, separate so
    /// a test can assert what it asks for.
    fn whatrequires_notsrc_info_command(&self, packages: &[String]) -> Command {
        self.json_command(
            &[
                "whatrequires",
                "-S",
                "-F",
                "json:name,requires,source_name,repoid",
            ],
            packages,
        )
    }

    /// The command [`Self::whatrequires_notsrc`] runs, separate so a
    /// test can assert that it leaves source packages out.
    fn whatrequires_notsrc_command(&self, packages: &[String]) -> Command {
        self.query_command(&["whatrequires", "-S", "-F", "line:name,source"], packages)
    }

    /// Return the source packages whose BuildRequires name any of the
    /// given capabilities (`whatrequires -A src -F name`).
    ///
    /// The build-side counterpart of [`Self::whatrequires`], which only
    /// sees binary packages and so misses a package that builds against
    /// a library without linking it at runtime. A source package's name
    /// is its own `name` field; `-F source` would print the source RPM
    /// of a source RPM, which is not what a caller wants.
    pub fn whatrequires_src(&self, capabilities: &[String]) -> Result<Vec<String>, Error> {
        if capabilities.is_empty() {
            return Ok(vec![]);
        }
        Self::run(&mut self.whatrequires_src_command(capabilities))
    }

    /// The command [`Self::whatrequires_src`] runs, separate so a test
    /// can assert that it asks about source packages only.
    fn whatrequires_src_command(&self, capabilities: &[String]) -> Command {
        self.query_command(&["whatrequires", "-A", "src", "-F", "name"], capabilities)
    }

    /// Return the Requires of a *source* package — its BuildRequires —
    /// via `fedrq pkgs --src -F requires`. Complements
    /// [`Self::subpkgs_requires`] (the binary subpackages' install-time
    /// Requires): an update can break a reverse dependency's next
    /// rebuild without breaking its installed binaries.
    pub fn src_requires(&self, srpm: &str) -> Result<Vec<String>, Error> {
        self.src_buildrequires(srpm)
    }

    /// Resolve a dependency name to the source package(s) that provide it.
    ///
    /// Uses `fedrq pkgs -P -S -F source_name <dep>` to find which source
    /// RPM provides a given capability (package name, virtual Provide, or
    /// file path).
    pub fn resolve_to_source(&self, dep: &str) -> Result<Vec<String>, Error> {
        self.query(&["pkgs", "-P", "-S", "-F", "source_name"], &[dep])
    }

    /// Resolve a dependency to the source package(s) providing it, with
    /// the provider's version-release.
    ///
    /// Like [`resolve_to_source`](Self::resolve_to_source) but formatted
    /// as `line:source,version,release`, so callers can see *which*
    /// version a repo offers for a capability — e.g. to distinguish "the
    /// base distro has this package, just too old" from "absent
    /// entirely". Pass the bare capability (no version constraint) to
    /// see every offered version.
    pub fn resolve_source_vr(&self, dep: &str) -> Result<Vec<(String, String)>, Error> {
        Ok(parse_source_vr_lines(self.query(
            &["pkgs", "-P", "-S", "-F", "line:source,version,release"],
            &[dep],
        )?))
    }

    /// Return the Provides of a binary package (by name).
    ///
    /// `--notsrc` for the same reason as [`Self::pkg_requires`]: the
    /// query matches by name, and a source package usually shares a
    /// binary's name. Letting its provides in would widen the set of
    /// capabilities an update looks able to satisfy, which hides a
    /// real breakage rather than inventing a false one.
    pub fn pkg_provides(&self, name: &str) -> Result<Vec<String>, Error> {
        Self::run(&mut self.pkg_provides_command(name))
    }

    /// The command [`Self::pkg_provides`] runs. Separate for the same
    /// reason as [`Self::pkg_requires_command`].
    fn pkg_provides_command(&self, name: &str) -> Command {
        self.query_command(&["pkgs", "--notsrc", "-F", "provides"], &[name])
    }

    /// Map binary package names to their source and version-release in
    /// a single query (`-F line:source,version,release`).
    ///
    /// Returns `(source_name, "version-release")` for each of `names`
    /// found. Querying `version` and `release` as separate fields keeps
    /// the release (which `nev` drops) and sidesteps `nevr`'s habit of
    /// omitting the `0:` epoch — so a stale repo differing only by
    /// release (e.g. `0.15.0-1` vs `0.15.0-3`) is still caught. Grouping
    /// by the returned source lets a caller check a whole build's
    /// binaries without guessing names from the source.
    pub fn pkgs_source_vr(&self, names: &[&str]) -> Result<Vec<(String, String)>, Error> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        Ok(parse_source_vr_lines(self.query(
            &["pkgs", "-F", "line:source,version,release"],
            names,
        )?))
    }

    /// Return the Requires of a binary package by name.
    ///
    /// `--notsrc` because the query matches by name, and a source
    /// package usually shares its name with one of its binaries. In a
    /// repository that indexes source RPMs — `@testing` and COPR do,
    /// koji side tags do not — the answer would otherwise be the
    /// union of the binary's Requires and the source's BuildRequires,
    /// and nothing downstream could tell them apart. `libheif` came
    /// back needing `gcc-c++` and `pkgconfig(sdl2)`, which read as an
    /// update nobody could install.
    pub fn pkg_requires(&self, name: &str) -> Result<Vec<String>, Error> {
        Self::run(&mut self.pkg_requires_command(name))
    }

    /// The command [`Self::pkg_requires`] runs. Separate so a test
    /// can assert the `--notsrc` that keeps a source package's
    /// BuildRequires out of a binary's answer.
    fn pkg_requires_command(&self, name: &str) -> Command {
        self.query_command(&["pkgs", "--notsrc", "-F", "requires"], &[name])
    }

    /// Return the Provides of packages that provide a given capability.
    ///
    /// Uses `-P` to search by Provides rather than package name.
    pub fn provides_of_provider(&self, capability: &str) -> Result<Vec<String>, Error> {
        self.query(&["pkgs", "-P", "-F", "provides"], &[capability])
    }

    /// Batched: the binary subpackages of the given source packages,
    /// each with its Provides and source attribution — one fedrq
    /// invocation for the whole batch. [`Self::subpkgs_info`] carries
    /// Requires instead.
    pub fn subpkgs_provides_info(&self, srpms: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if srpms.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &[
                "subpkgs",
                "-S",
                "-F",
                "json:name,provides,source_name,repoid",
            ],
            srpms,
        )
    }

    /// Batched: the binary subpackages of the given source packages,
    /// each with its runtime Requires, source attribution and
    /// providing repo — one fedrq invocation for the whole batch.
    pub fn subpkgs_info(&self, srpms: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if srpms.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &[
                "subpkgs",
                "-S",
                "-F",
                "json:name,requires,source_name,repoid",
            ],
            srpms,
        )
    }

    /// Every binary package in the selected repositories, with its
    /// Requires, Provides, source, version and release — meant for a
    /// small repository such as a local `@baseurl:file://` one, where
    /// listing everything is one cheap query.
    pub fn binaries_info(&self) -> Result<Vec<PkgInfo>, Error> {
        let raw = Self::run_raw(&mut self.binaries_info_command())?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse(e.to_string()))
    }

    fn binaries_info_command(&self) -> Command {
        self.json_command(
            &[
                "pkgs",
                "-S",
                "-F",
                "json:name,requires,provides,source_name,repoid,version,release",
            ],
            &["*"],
        )
    }

    /// Batched: the given *source* packages with their Requires —
    /// which for a source package are its BuildRequires — one fedrq
    /// invocation for the whole batch. Needs source repos in the
    /// selected repo class.
    pub fn srcs_info(&self, srpms: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if srpms.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &[
                "pkgs",
                "--src",
                "-F",
                "json:name,requires,source_name,repoid",
            ],
            srpms,
        )
    }

    /// Batched: the packages providing the given capabilities — the
    /// candidates dnf would actually pick — with their own Requires
    /// (so a closure walk gets the next wave's inputs from the same
    /// invocation), their Provides (so the caller can attribute which
    /// capability each provider matched), source and repo.
    pub fn providers_info(&self, deps: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if deps.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &[
                "pkgs",
                "-P",
                "-S",
                "-F",
                "json:name,requires,provides,source_name,repoid",
            ],
            deps,
        )
    }

    /// Batched: the packages providing the given capabilities, with
    /// their version and release — for callers that must compare what
    /// a repo offers against a constraint (the base-distro guard) and
    /// so cannot use the version-less [`Self::providers_info`].
    pub fn providers_vr_info(&self, deps: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if deps.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &[
                "pkgs",
                "-P",
                "-S",
                "-F",
                "json:name,provides,source_name,repoid,version,release",
            ],
            deps,
        )
    }

    /// Batched: the named binary packages with their Requires — one
    /// fedrq invocation for the whole batch, what [`Self::pkg_requires`]
    /// asks one name at a time. `--notsrc` for the same reason.
    pub fn pkgs_requires_info(&self, names: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        let raw = Self::run_raw(&mut self.pkgs_requires_info_command(names))?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse(e.to_string()))
    }

    fn pkgs_requires_info_command(&self, names: &[String]) -> Command {
        self.json_command(&["pkgs", "--notsrc", "-F", "json:name,requires"], names)
    }

    /// Batched: the named binary packages with their Provides, what
    /// [`Self::pkg_provides`] asks one name at a time.
    pub fn pkgs_provides_info(&self, names: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        let raw = Self::run_raw(&mut self.pkgs_provides_info_command(names))?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse(e.to_string()))
    }

    fn pkgs_provides_info_command(&self, names: &[String]) -> Command {
        self.json_command(&["pkgs", "--notsrc", "-F", "json:name,provides"], names)
    }

    /// Batched: the binary packages providing the given file paths,
    /// with the files they ship and the paths they declare, so a caller
    /// can tell which path each provider matched. A path is met either
    /// way: `postfix` declares `/usr/sbin/sendmail` but ships
    /// `/usr/bin/sendmail`, and a path through a merged directory
    /// (`/sbin/nologin`) is shipped under its real one
    /// (`/usr/bin/nologin`): see [`merged_paths`].
    pub fn file_providers_info(&self, paths: &[String]) -> Result<Vec<PkgInfo>, Error> {
        if paths.is_empty() {
            return Ok(vec![]);
        }
        self.query_json(
            &["pkgs", "-P", "-S", "-F", "json:name,files,provides"],
            paths,
        )
    }

    /// Check whether a source package exists.
    ///
    /// Equivalent to `fedrq pkgs --src <name>`.
    pub fn src_exists(&self, srpm: &str) -> Result<bool, Error> {
        let result = self.query(&["pkgs", "--src"], &[srpm])?;
        Ok(result.iter().any(|s| !s.is_empty() && s != "(none)"))
    }

    /// The packages that answer to any of `what`: a source package of
    /// that name, and each binary package that is named so, provides it
    /// or ships it as a file, with the source it was built from.
    ///
    /// One query, `fedrq pkgs -P -F line:name,arch,source_name,release,vendor`,
    /// says both whether a name is a source package here and what
    /// builds it when it is not: `zlib` is a source package in c9s, and
    /// in c10s a Provide of `zlib-ng-compat`, built from `zlib-ng`.
    /// Rows come once per architecture a repository carries.
    pub fn providers<S: AsRef<std::ffi::OsStr>>(&self, what: &[S]) -> Result<Vec<Provider>, Error> {
        if what.is_empty() {
            return Ok(vec![]);
        }
        self.query(
            &[
                "pkgs",
                "-P",
                "-F",
                "line:name,arch,source_name,release,vendor",
            ],
            what,
        )
        .map(parse_provider_lines)
    }

    /// Return the BuildRequires of a source package.
    pub fn src_buildrequires(&self, srpm: &str) -> Result<Vec<String>, Error> {
        self.query(&["pkgs", "--src", "-F", "requires"], &[srpm])
    }

    /// Every source package the branch's repositories carry, sorted
    /// and deduplicated.
    ///
    /// `fedrq pkgs -F source -- '*'`: the binaries are enumerated and
    /// mapped to the source that built them, which is what makes this
    /// work against a repository that publishes no source tree of its
    /// own — RPM Fusion's EL repositories, for one.
    ///
    /// This is the one query that *means* to sweep a whole repository,
    /// so unlike [`Self::src_nvrs`] it takes no operands to guard.
    pub fn all_sources(&self) -> Result<Vec<String>, Error> {
        let mut out = self.query(&["pkgs", "-F", "source"], &["*"])?;
        out.retain(|s| !s.trim().is_empty() && s != "(none)");
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Return the NVRs of the given source packages on this
    /// branch, in a single fedrq call.
    ///
    /// Uses fedrq's `line:name,version,release` formatter so
    /// we can pair each output row back to its input name —
    /// fedrq sorts output alphabetically and dedupes rows
    /// across repositories, so relying on input order isn't
    /// safe. The NVRs are reconstructed as
    /// `name-version-release` (no epoch), the same form that
    /// `koji list-tagged` emits.
    ///
    /// Packages not present on the branch are omitted from the
    /// result. Returns an empty vector if `packages` is empty
    /// so callers don't accidentally invoke `fedrq pkgs` with
    /// no args (which would query the entire repo).
    pub fn src_nvrs(&self, packages: &[String]) -> Result<Vec<String>, Error> {
        if packages.is_empty() {
            return Ok(vec![]);
        }
        let raw = self.query(
            &["pkgs", "--src", "-F", "line:name,version,release"],
            packages,
        )?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (name, version, release) in parse_3col(raw) {
            let nvr = format!("{name}-{version}-{release}");
            if seen.insert(nvr.clone()) {
                out.push(nvr);
            }
        }
        Ok(out)
    }
}

/// Parse fedrq's three-column `line:` output (columns separated by
/// ` : `) into trimmed triples, dropping malformed lines and rows
/// whose first column is empty or `(none)`.
fn parse_3col(raw: Vec<String>) -> Vec<(String, String, String)> {
    raw.iter()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split(" : ").collect();
            let [a, b, c] = parts[..] else { return None };
            let (a, b, c) = (a.trim(), b.trim(), c.trim());
            if a.is_empty() || a == "(none)" {
                return None;
            }
            Some((a.to_string(), b.to_string(), c.to_string()))
        })
        .collect()
}

/// Parse `line:source,version,release` output into
/// `(source, "version-release")` pairs, dropping `(none)` and malformed
/// lines. Shared by [`Fedrq::pkgs_source_vr`] and
/// [`Fedrq::resolve_source_vr`].
/// `name : source` rows, as `-F line:name,source` prints them, as
/// pairs; a row without the separator (`(none)`) is dropped.
fn binary_source_pairs(rows: Vec<String>) -> Vec<(String, String)> {
    rows.into_iter()
        .filter_map(|row| {
            let (name, source) = row.split_once(" : ")?;
            Some((name.trim().to_string(), source.trim().to_string()))
        })
        .collect()
}

fn parse_source_vr_lines(raw: Vec<String>) -> Vec<(String, String)> {
    parse_3col(raw)
        .into_iter()
        .filter(|(_, version, release)| !version.is_empty() && !release.is_empty())
        .map(|(source, version, release)| (source, format!("{version}-{release}")))
        .collect()
}

/// `name : arch : source_name : release : vendor` rows, as
/// [`Fedrq::providers`] asks for them, deduplicated in the order
/// printed. A column fedrq has nothing for reads `(none)`: a source
/// package's source, a package with no Vendor. A row short of a column
/// is dropped.
fn parse_provider_lines(raw: Vec<String>) -> Vec<Provider> {
    let stated = |column: &str| {
        let column = column.trim();
        (!column.is_empty() && column != "(none)").then(|| column.to_string())
    };
    let mut out: Vec<Provider> = Vec::new();
    for line in &raw {
        let parts: Vec<&str> = line.splitn(5, " : ").collect();
        let [name, arch, source, release, vendor] = parts[..] else {
            continue;
        };
        let (Some(name), Some(arch)) = (stated(name), stated(arch)) else {
            continue;
        };
        let provider = Provider {
            name,
            arch,
            source: stated(source),
            release: release.trim().to_string(),
            vendor: stated(vendor),
        };
        if !out.contains(&provider) {
            out.push(provider);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// The argv a command would run, as plain strings.
    fn argv(cmd: &std::process::Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_name_query_asks_only_about_binary_packages() {
        // These match by name, and a source package usually shares a
        // name with one of its binaries. Against a repository that
        // indexes source RPMs the answer would otherwise merge the
        // binary's Requires with the source's BuildRequires, which
        // read as an update nobody could install.
        let f = Fedrq::default()
            .with_branch(Some("al10.2".to_string()))
            .with_repo(Some("@epel".to_string()));
        let batch = ["libheif".to_string()];
        for args in [
            argv(&f.pkg_requires_command("libheif")),
            argv(&f.pkg_provides_command("libheif")),
            argv(&f.pkgs_requires_info_command(&batch)),
            argv(&f.pkgs_provides_info_command(&batch)),
        ] {
            assert!(args.contains(&"--notsrc".to_string()), "{args:?}");
            // And the operand still arrives after the separator, so a
            // package named like a flag cannot be read as one.
            let sep = args.iter().position(|a| a == "--").expect("separator");
            assert_eq!(args[sep + 1], "libheif", "{args:?}");
        }
    }

    use super::*;

    #[test]
    fn a_path_is_also_read_where_the_merges_put_it() {
        assert_eq!(merged_paths("/bin/sh"), ["/bin/sh", "/usr/bin/sh"]);
        assert_eq!(
            merged_paths("/sbin/nologin"),
            ["/sbin/nologin", "/usr/sbin/nologin", "/usr/bin/nologin"]
        );
        assert_eq!(
            merged_paths("/usr/sbin/sendmail"),
            ["/usr/sbin/sendmail", "/usr/bin/sendmail"]
        );
        assert_eq!(
            merged_paths("/lib64/libc.so.6"),
            ["/lib64/libc.so.6", "/usr/lib64/libc.so.6"]
        );
        assert_eq!(merged_paths("/etc/passwd"), ["/etc/passwd"]);
        assert_eq!(merged_paths("/library/x"), ["/library/x"]);
    }

    #[test]
    fn a_package_s_files_are_read_only_when_asked_for() {
        let p: Vec<PkgInfo> =
            serde_json::from_str(r#"[{"name": "bash", "files": ["/usr/bin/sh"]}, {"name": "x"}]"#)
                .unwrap();
        assert_eq!(p[0].files, ["/usr/bin/sh"]);
        assert!(p[1].files.is_empty());
    }

    #[test]
    fn an_epel_branch_is_queried_as_its_base_with_epel_over_it() {
        // Issue #32: `-b epel10` sees EPEL's own content and nothing
        // of the distribution beneath it, so `golang` and
        // `plexus-utils` look unpackaged.
        assert_eq!(branch_args("epel10"), ["-b", "c10s", "-r", "@epel"]);
        assert_eq!(branch_args("epel10.3"), ["-b", "c10s", "-r", "@epel"]);
        assert_eq!(branch_args("epel9"), ["-b", "al9", "-r", "@epel"]);
        assert_eq!(branch_args("epel8"), ["-b", "al8", "-r", "@epel"]);
        // Everything else is asked as itself, the base branches
        // included: `-b c10s` already sees c10s.
        assert_eq!(branch_args("rawhide"), ["-b", "rawhide"]);
        assert_eq!(branch_args("f45"), ["-b", "f45"]);
        assert_eq!(branch_args("c10s"), ["-b", "c10s"]);
    }

    #[test]
    fn the_epel_mappings_are_inverses_where_both_know_a_branch() {
        for (epel, base) in [("epel10", "c10s"), ("epel9", "al9"), ("epel8", "al8")] {
            assert_eq!(epel_base_branch(epel), Some(base));
            assert_eq!(epel_branch_for_base(base), Some(epel));
        }
        // c9s layers epel9 and epel9-next, so AlmaLinux stands in for
        // RHEL 9 and the pair is not symmetric there.
        assert_eq!(epel_base_branch("c9s"), Some("al9"));
        assert_eq!(epel_branch_for_base("c9s"), Some("epel9"));
        assert_eq!(epel_base_branch("f45"), None);
        assert_eq!(epel_branch_for_base("rawhide"), None);
    }

    #[test]
    fn pkginfo_carries_version_release_only_when_asked() {
        let with: PkgInfo = serde_json::from_str(
            r#"{"name":"libfoo","provides":["libfoo.so.1()(64bit)"],"source_name":"foo",
                "repoid":"c10s","version":"1.2","release":"3.el10"}"#,
        )
        .unwrap();
        assert_eq!(with.vr().as_deref(), Some("1.2-3.el10"));
        assert!(with.satisfies("libfoo.so.1()(64bit)"));
        let without: PkgInfo =
            serde_json::from_str(r#"{"name":"libfoo","repoid":"rawhide"}"#).unwrap();
        assert_eq!(without.vr(), None);
        assert_eq!(PkgInfo::new("x", vec![], vec![], None, "r").vr(), None);
    }

    #[test]
    fn pkg_info_parses_a_full_record() {
        let raw = r#"[{"name":"htop","requires":["libc.so.6()(64bit)"],
            "provides":["htop = 3.3.0-1.el9"],
            "source_name":"htop","repoid":"epel"}]"#;
        let pkgs: Vec<PkgInfo> = serde_json::from_str(raw).unwrap();
        assert_eq!(pkgs[0].name, "htop");
        assert_eq!(pkgs[0].requires, ["libc.so.6()(64bit)"]);
        assert_eq!(pkgs[0].source_name.as_deref(), Some("htop"));
        assert_eq!(pkgs[0].repoid, "epel");
    }

    #[test]
    fn pkg_info_defaults_absorb_unrequested_attrs() {
        // A query that asked only for name,repoid — the other
        // fields must default rather than fail the parse.
        let raw = r#"[{"name":"htop","repoid":"epel"}]"#;
        let pkgs: Vec<PkgInfo> = serde_json::from_str(raw).unwrap();
        assert!(pkgs[0].requires.is_empty());
        assert!(pkgs[0].provides.is_empty());
        assert!(pkgs[0].source_name.is_none());
    }

    #[test]
    fn empty_inputs_skip_the_spawn() {
        let f = Fedrq::default();
        assert!(f.subpkgs_info(&[]).unwrap().is_empty());
        assert!(f.subpkgs_provides_info(&[]).unwrap().is_empty());
        assert!(f.providers_info(&[]).unwrap().is_empty());
    }

    #[test]
    fn build_command_defaults() {
        let fq = Fedrq::default();
        // Verify the struct starts with no options set.
        assert!(fq.branch.is_none());
        assert!(fq.repo.is_none());
        assert!(fq.enabled.is_empty());
        assert!(fq.forcearch.is_none());
        // The builders set what they name, and repositories add up.
        let fq = Fedrq::for_branch("c10s")
            .with_repo(Some("@epel".to_string()))
            .with_enabled(vec!["a".to_string()])
            .with_enabled(vec!["b".to_string()])
            .with_forcearch(Some("testarch".to_string()));
        assert_eq!(fq.branch.as_deref(), Some("c10s"));
        assert_eq!(fq.repo.as_deref(), Some("@epel"));
        assert_eq!(fq.enabled, ["a", "b"]);
        assert_eq!(fq.forcearch.as_deref(), Some("testarch"));
        assert_eq!(Fedrq::default().with_branch(None).branch, None);
    }

    #[test]
    fn providers_asks_one_query_for_sources_binaries_and_their_vendor() {
        // A row comes once for each architecture a repository carries.
        let (dir, f) = answering(
            "zlib-ng : src : (none) : 3.el10 : CentOS\n\
             zlib-ng-compat : x86_64 : zlib-ng : 3.el10 : CentOS\n\
             zlib-ng-compat : x86_64 : zlib-ng : 3.el10 : CentOS\n",
            0,
        );
        assert_eq!(
            f.providers(&["zlib-ng", "/usr/lib64/libz.so.1"]).unwrap(),
            [
                Provider::new("zlib-ng", "src", None, "3.el10", Some("CentOS")),
                Provider::new(
                    "zlib-ng-compat",
                    "x86_64",
                    Some("zlib-ng"),
                    "3.el10",
                    Some("CentOS")
                ),
            ]
        );
        assert_eq!(
            asked(&dir),
            "pkgs -P -F line:name,arch,source_name,release,vendor -b rawhide \
             -- zlib-ng /usr/lib64/libz.so.1"
        );

        // A release fedrq does not know is an error, not an empty answer.
        let (_dir, f) = answering("", 1);
        let err = f.providers(&["zlib"]).unwrap_err();
        assert!(matches!(err, Error::Exit { .. }), "{err:?}");

        // Nothing to ask about is not a query for everything: fedrq is
        // not run at all.
        let (dir, f) = answering("everything\n", 0);
        assert!(f.providers::<&str>(&[]).unwrap().is_empty());
        assert!(!dir.path().join("args").exists());
    }

    #[test]
    fn parse_provider_lines_tells_sources_binaries_and_vendors() {
        // As c10s and EPEL 10 answered on 2026-12-03.
        let raw = [
            "bash : src : (none) : 7.el10 : Koji",
            "bash : x86_64 : bash : 7.el10 : Koji",
            "bash : x86_64 : bash : 7.el10 : Koji",
            "zlib-ng-compat-devel : x86_64 : zlib-ng : 3.el10 : CentOS",
            "htop : x86_64 : htop : 5.el10_0 : Fedora Project",
            "odd : noarch : odd : 1.el10 : (none)",
            "strange : noarch : strange : 1.el10 : Vendor : with a colon",
            "(none) : x86_64 : x : 1 : y",
            "garbage line",
            "",
        ]
        .map(str::to_string)
        .to_vec();
        let got = parse_provider_lines(raw);
        assert_eq!(
            got,
            [
                Provider::new("bash", "src", None, "7.el10", Some("Koji")),
                Provider::new("bash", "x86_64", Some("bash"), "7.el10", Some("Koji")),
                Provider::new(
                    "zlib-ng-compat-devel",
                    "x86_64",
                    Some("zlib-ng"),
                    "3.el10",
                    Some("CentOS")
                ),
                Provider::new(
                    "htop",
                    "x86_64",
                    Some("htop"),
                    "5.el10_0",
                    Some("Fedora Project")
                ),
                Provider::new("odd", "noarch", Some("odd"), "1.el10", None),
                Provider::new(
                    "strange",
                    "noarch",
                    Some("strange"),
                    "1.el10",
                    Some("Vendor : with a colon")
                ),
            ]
        );
        assert!(got[0].is_source());
        assert!(!got[1].is_source());
    }

    #[test]
    fn parse_source_vr_lines_extracts_pairs() {
        let raw = vec![
            "python-setuptools : 69.0.3 : 9.el10".to_string(),
            "(none) : 1 : 1".to_string(),
            "garbage line".to_string(),
            "rust-foo : 1.2.3 : 1.fc45".to_string(),
        ];
        assert_eq!(
            parse_source_vr_lines(raw),
            vec![
                ("python-setuptools".to_string(), "69.0.3-9.el10".to_string()),
                ("rust-foo".to_string(), "1.2.3-1.fc45".to_string()),
            ]
        );
    }

    #[test]
    fn koji_repoid_prefix_covers_the_binary_and_source_repos() {
        let prefix = koji_repoid_prefix("f46-build-side-150291");
        assert!(
            "https:__kojipkgs.fedoraproject.org_repos_f46-build-side-150291_latest__basearch"
                .starts_with(&prefix)
        );
        assert!(
            !"https:__kojipkgs.fedoraproject.org_repos_f46-build-side-1502910_latest__basearch"
                .starts_with(&prefix)
        );
    }

    #[test]
    fn remove_prefixed_takes_only_the_named_repo() {
        let dir = std::env::temp_dir().join(format!("sandogasa-fedrq-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("copr:x:group_rust:proj-abc")).unwrap();
        std::fs::write(dir.join("copr:x:group_rust:proj.solv"), b"").unwrap();
        std::fs::create_dir_all(dir.join("rawhide-def")).unwrap();
        std::fs::write(dir.join("rawhide.solv"), b"").unwrap();
        assert_eq!(remove_prefixed(&dir, "copr:x:group_rust:proj").unwrap(), 2);
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.len(), 2);
        assert!(left.iter().all(|n| n.starts_with("rawhide")));
        assert_eq!(remove_prefixed(&dir.join("absent"), "x").unwrap(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cache_dirs_are_siblings_under_one_base() {
        // The fedrq smartcache and the libdnf5 cache live side by side
        // under the same XDG cache base (so `--refresh` clears both).
        let fedrq = cache_dir();
        let libdnf5 = libdnf5_cache_dir();
        assert_eq!(fedrq.file_name().unwrap(), "fedrq");
        assert_eq!(libdnf5.file_name().unwrap(), "libdnf5");
        assert_eq!(fedrq.parent(), libdnf5.parent());
    }

    #[test]
    fn display_spawn_error() {
        let err = Error::Spawn(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "not found",
        ));
        let msg = err.to_string();
        assert!(msg.contains("failed to run fedrq"));
        assert!(msg.contains("not found"));
    }

    #[test]
    fn display_exit_error_with_stderr() {
        let status = Command::new("false").status().expect("can run false");
        let err = Error::Exit {
            status,
            stderr: "package not found".to_string(),
        };
        let msg = err.to_string();
        assert!(msg.contains("fedrq exited with"));
        assert!(msg.contains("package not found"));
    }

    #[test]
    fn display_exit_error_empty_stderr() {
        let status = Command::new("false").status().expect("can run false");
        let err = Error::Exit {
            status,
            stderr: String::new(),
        };
        let msg = err.to_string();
        assert!(msg.contains("fedrq exited with"));
        assert!(!msg.contains("package not found"));
    }

    #[test]
    fn cache_dir_ends_with_fedrq() {
        let dir = super::cache_dir();
        assert!(
            dir.ends_with("fedrq"),
            "cache_dir should end with 'fedrq', got: {dir:?}"
        );
    }

    #[test]
    fn whatrequires_src_asks_about_source_packages_by_name() {
        let f = Fedrq::for_branch("rawhide".to_string());
        let args = argv(&f.whatrequires_src_command(&["pkgconfig(libical)".to_string()]));
        let sep = args.iter().position(|a| a == "--").expect("separator");
        let before = &args[..sep];
        assert!(before.windows(2).any(|w| w == ["-A", "src"]), "{args:?}");
        assert!(before.windows(2).any(|w| w == ["-F", "name"]), "{args:?}");
        assert_eq!(args[sep + 1], "pkgconfig(libical)", "{args:?}");
        assert!(f.whatrequires_src(&[]).unwrap().is_empty());
    }

    #[test]
    fn binaries_info_lists_every_binary_of_a_local_repo() {
        let f = Fedrq::default().with_repo(Some("@baseurl:file:///srv/results".to_string()));
        let args = argv(&f.binaries_info_command());
        let sep = args.iter().position(|a| a == "--").expect("separator");
        assert_eq!(&args[..2], ["pkgs", "-S"], "{args:?}");
        assert!(
            args[..sep]
                .windows(2)
                .any(|w| w == ["-r", "@baseurl:file:///srv/results"]),
            "{args:?}"
        );
        assert!(
            args[..sep].iter().any(|a| a.contains("version,release")),
            "{args:?}"
        );
        assert_eq!(args[sep + 1..], ["*"], "{args:?}");
    }

    #[test]
    fn whatrequires_notsrc_asks_about_binary_packages_only() {
        let f = Fedrq::for_branch("rawhide".to_string());
        let args = argv(&f.whatrequires_notsrc_command(&["libical-devel".to_string()]));
        let sep = args.iter().position(|a| a == "--").expect("separator");
        let before = &args[..sep];
        assert!(before.iter().any(|a| a == "-S"), "{args:?}");
        assert!(
            before.windows(2).any(|w| w == ["-F", "line:name,source"]),
            "{args:?}"
        );
        assert_eq!(args[sep + 1], "libical-devel", "{args:?}");
        assert!(f.whatrequires_notsrc(&[]).unwrap().is_empty());
    }

    #[test]
    fn another_architecture_is_asked_for_with_forcearch() {
        // An architecture no host has, so the test reads the same on
        // every one.
        let f = Fedrq::for_branch("c10s").with_forcearch(Some("testarch".to_string()));
        let args = argv(&f.whatrequires_notsrc_command(&["foo".to_string()]));
        let sep = args.iter().position(|a| a == "--").expect("separator");
        assert!(
            args[..sep]
                .windows(2)
                .any(|w| w == ["--forcearch", "testarch"]),
            "{args:?}"
        );
        // Unset, the query is of this machine's architecture.
        let args =
            argv(&Fedrq::for_branch("c10s").whatrequires_notsrc_command(&["foo".to_string()]));
        assert!(!args.iter().any(|a| a == "--forcearch"), "{args:?}");
    }

    #[test]
    fn enabled_repositories_are_read_besides_the_branch_repositories() {
        let f = Fedrq::for_branch("c10s".to_string()).with_enabled(vec![
            "@epel".to_string(),
            "@baseurl:https://mirror.example/hyperscale/$basearch/packages-main/".to_string(),
        ]);
        let args = argv(&f.whatrequires_notsrc_command(&["foo".to_string()]));
        let sep = args.iter().position(|a| a == "--").expect("separator");
        let before = &args[..sep];
        assert!(before.windows(2).any(|w| w == ["-b", "c10s"]), "{args:?}");
        assert!(before.windows(2).any(|w| w == ["-e", "@epel"]), "{args:?}");
        assert!(
            before.windows(2).any(|w| w
                == [
                    "-e",
                    "@baseurl:https://mirror.example/hyperscale/$basearch/packages-main/"
                ]),
            "{args:?}"
        );
        assert!(!before.iter().any(|a| a == "-r"), "{args:?}");
    }

    #[test]
    fn whatrequires_notsrc_info_asks_for_each_binarys_requires_and_source() {
        let f = Fedrq::for_branch("c10s".to_string());
        let args = argv(&f.whatrequires_notsrc_info_command(&["libfoo.so.1()(64bit)".to_string()]));
        let sep = args.iter().position(|a| a == "--").expect("separator");
        let before = &args[..sep];
        assert!(before.iter().any(|a| a == "-S"), "{args:?}");
        assert!(
            before
                .windows(2)
                .any(|w| w == ["-F", "json:name,requires,source_name,repoid"]),
            "{args:?}"
        );
        assert_eq!(args[sep + 1], "libfoo.so.1()(64bit)", "{args:?}");
        assert!(f.whatrequires_notsrc_info(&[]).unwrap().is_empty());
        // What it parses: a binary with its source, and one without.
        let parsed: Vec<PkgInfo> = serde_json::from_str(
            r#"[{"name": "bar-libs", "source_name": "bar", "requires": ["libfoo.so.1()(64bit)"],
                 "repoid": "baseos"},
                {"name": "odd", "source_name": null, "requires": [], "repoid": "x"}]"#,
        )
        .unwrap();
        assert_eq!(parsed[0].source_name.as_deref(), Some("bar"));
        assert_eq!(parsed[0].requires, ["libfoo.so.1()(64bit)"]);
        assert_eq!(parsed[1].source_name, None);
    }

    #[test]
    fn binary_source_rows_are_split_and_malformed_ones_dropped() {
        let rows = vec![
            "evolution-data-server-devel : evolution-data-server".to_string(),
            "(none)".to_string(),
        ];
        assert_eq!(
            binary_source_pairs(rows),
            vec![(
                "evolution-data-server-devel".to_string(),
                "evolution-data-server".to_string()
            )]
        );
    }

    #[test]
    fn whatrequires_empty_packages_returns_empty() {
        let fq = Fedrq::default();
        let result = fq.whatrequires(&[]).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn src_nvrs_empty_packages_returns_empty() {
        let fq = Fedrq::default();
        let result = fq.src_nvrs(&[]).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn dep_names_reads_a_boolean_dependency_by_its_operands() {
        // What the Rust macros write for every crate dependency.
        assert_eq!(
            dep_names("(crate(cairo-rs/png) >= 0.22.0 with crate(cairo-rs/png) < 0.23.0~)"),
            ["crate(cairo-rs/png)", "crate(cairo-rs/png)"]
        );
        assert_eq!(dep_names("foo >= 1.2"), ["foo"]);
        assert_eq!(dep_names("(a or b)"), ["a", "b"]);
        assert_eq!(dep_names("((a or b) and c)"), ["a", "b", "c"]);
        // A condition is not something to install.
        assert_eq!(dep_names("(a if b)"), ["a"]);
        assert_eq!(dep_names("(a if b else c)"), ["a", "c"]);
        assert_eq!(dep_names("(a unless b)"), ["a"]);
        assert_eq!(dep_names("(a without b)"), ["a"]);
        // `with` is a conjunction, not a condition: both ends of a
        // range have to be kept.
        assert_eq!(dep_names("(a with b)"), ["a", "b"]);
    }

    #[test]
    fn a_provider_satisfies_the_boolean_dependency_that_asked_for_it() {
        // Regression: the dependency's first token is
        // "(crate(cairo-rs/png)", parenthesis and all, so matching on
        // it alone dropped the provider and the package silently left
        // the closure (issue #15).
        let dep = "(crate(cairo-rs/png) >= 0.22.0 with crate(cairo-rs/png) < 0.23.0~)";
        let pkg = PkgInfo::new(
            "rust-cairo-rs+png-devel",
            vec![],
            vec!["crate(cairo-rs/png) = 0.22.9".to_string()],
            Some("rust-cairo-rs".to_string()),
            "rawhide",
        );
        assert!(pkg.satisfies(dep));
        assert!(!pkg.satisfies("(crate(drm/default) >= 0.14.0 with crate(drm/default) < 0.15.0~)"));
    }

    #[test]
    fn a_provider_outside_the_range_does_not_satisfy_it() {
        // Regression (issue #16): both ranges are asked in one batched
        // query, the answer is their union, and matching by capability
        // name alone handed the 0.7 provider to the 0.6 dependency.
        let range = |lo: &str, hi: &str| {
            format!("(crate(tokio-util) >= {lo} with crate(tokio-util) < {hi}~)")
        };
        let provider = |version: &str| {
            PkgInfo::new(
                "rust-tokio-util-devel",
                vec![],
                vec![format!("crate(tokio-util) = {version}")],
                Some("rust-tokio-util".to_string()),
                "rawhide",
            )
        };
        assert!(!provider("0.7.19").satisfies(&range("0.6.0", "0.7.0")));
        assert!(provider("0.7.19").satisfies(&range("0.7.0", "0.8.0")));
        assert!(provider("0.6.10").satisfies(&range("0.6.0", "0.7.0")));
        // The tilde sorts below the release it precedes.
        assert!(!provider("0.7.0").satisfies(&range("0.6.0", "0.7.0")));
    }

    #[test]
    fn a_plain_versioned_dependency_is_checked_too() {
        let pkg = PkgInfo::new(
            "python3-setuptools",
            vec![],
            vec!["python3-setuptools = 69.0.3".to_string()],
            Some("python-setuptools".to_string()),
            "c10s",
        );
        assert!(!pkg.satisfies("python3-setuptools >= 77"));
        assert!(pkg.satisfies("python3-setuptools >= 69"));
        assert!(pkg.satisfies("python3-setuptools"));
        // A provider that states no version cannot be judged, so it
        // still counts.
        let bare = PkgInfo::new(
            "python3-setuptools",
            vec![],
            vec!["python3-setuptools".to_string()],
            None,
            "c10s",
        );
        assert!(bare.satisfies("python3-setuptools >= 77"));
    }

    #[test]
    fn dep_condition_reads_only_a_plain_if() {
        // openssl's own subpackages carry this one; a target without
        // openssl3-libs is asked for nothing.
        assert_eq!(
            dep_condition("(openssl3-libs if openssl3-libs)"),
            Some("openssl3-libs")
        );
        assert_eq!(
            dep_condition("(protobuf-compiler = 33.5-8.fc46 if protobuf-compiler)"),
            Some("protobuf-compiler")
        );
        // Either way something is required.
        assert_eq!(dep_condition("(a if b else c)"), None);
        // `unless` requires a precisely where b is absent.
        assert_eq!(dep_condition("(a unless b)"), None);
        assert_eq!(dep_condition("foo >= 1"), None);
        assert_eq!(dep_condition("(a and b)"), None);
    }

    #[test]
    fn a_capability_states_its_own_version() {
        // Reported against ebranch as issue #28: freetype numbers its
        // pkgconfig capability on the library interface.
        let pkg = PkgInfo::new(
            "freetype-devel",
            vec![],
            vec![
                "freetype-devel = 2.13.2-8.el10".to_string(),
                "pkgconfig(freetype2) = 26.1.20".to_string(),
                "pkgconfig(freetype2)(aarch-64)".to_string(),
            ],
            Some("freetype".to_string()),
            "c10s",
        );
        assert_eq!(
            pkg.capability_version("pkgconfig(freetype2)"),
            Some("26.1.20")
        );
        assert_eq!(
            pkg.capability_version("freetype-devel"),
            Some("2.13.2-8.el10")
        );
        // Stated without a version, and not stated at all.
        assert_eq!(
            pkg.capability_version("pkgconfig(freetype2)(aarch-64)"),
            None
        );
        assert_eq!(pkg.capability_version("pkgconfig(cairo)"), None);
    }

    /// A fedrq stand-in that records its arguments, prints `out` and
    /// exits with `code`, and a rawhide `Fedrq` that runs it. The
    /// directory holds the script, so it lives as long as the test.
    fn answering(out: &str, code: i32) -> (tempfile::TempDir, Fedrq) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("out"), out).unwrap();
        let script = dir.path().join("fedrq.sh");
        std::fs::write(
            &script,
            format!(
                "printf '%s\\n' \"$@\" > '{d}/args'\n\
                 cat '{d}/out'\n\
                 echo 'no such branch' >&2\n\
                 exit {code}\n",
                d = dir.path().display()
            ),
        )
        .unwrap();
        let f = Fedrq::for_branch("rawhide").with_stand_in(script);
        (dir, f)
    }

    /// The arguments the stand-in was last run with, space-separated.
    fn asked(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("args"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `fedrq repolist` refuses `--forcearch`, which every query takes.
    #[test]
    fn another_architecture_is_asked_of_a_query_and_not_of_repolist() {
        let (dir, f) = answering("a\n", 0);
        let f = f.with_forcearch(Some("testarch".to_string()));
        assert_eq!(f.repolist().unwrap(), ["a"]);
        assert_eq!(asked(&dir), "repolist -b rawhide");
        f.subpkgs_provides("x").unwrap();
        assert_eq!(
            asked(&dir),
            "subpkgs -S -F provides -b rawhide --forcearch testarch -- x"
        );
    }

    #[test]
    fn line_queries_keep_the_nonblank_lines_fedrq_prints() {
        let (dir, f) = answering(" a \n\nb\n", 0);
        let x = ["x".to_string()];
        let check = |got: Result<Vec<String>, Error>, args: &str| {
            assert_eq!(got.unwrap(), ["a", "b"], "{args}");
            assert_eq!(asked(&dir), args);
        };
        check(f.repolist(), "repolist -b rawhide");
        check(
            f.subpkgs_provides("x"),
            "subpkgs -S -F provides -b rawhide -- x",
        );
        check(
            f.subpkgs_requires("x"),
            "subpkgs -S -F requires -b rawhide -- x",
        );
        check(f.subpkgs_names("x"), "subpkgs -S -F name -b rawhide -- x");
        check(f.whatrequires(&x), "whatrequires -F source -b rawhide -- x");
        check(
            f.whatrequires_src(&x),
            "whatrequires -A src -F name -b rawhide -- x",
        );
        check(
            f.src_requires("x"),
            "pkgs --src -F requires -b rawhide -- x",
        );
        check(
            f.resolve_to_source("x"),
            "pkgs -P -S -F source_name -b rawhide -- x",
        );
        check(
            f.pkg_provides("x"),
            "pkgs --notsrc -F provides -b rawhide -- x",
        );
        check(
            f.pkg_requires("x"),
            "pkgs --notsrc -F requires -b rawhide -- x",
        );
        check(
            f.provides_of_provider("x"),
            "pkgs -P -F provides -b rawhide -- x",
        );
    }

    #[test]
    fn column_queries_pair_up_their_rows() {
        let x = ["x".to_string()];
        let (_dir, f) = answering("foo : 1.0 : 2.fc45\n(none) :  : \nbad row\n", 0);
        assert_eq!(
            f.subpkgs_nvrs("x").unwrap(),
            [("foo".into(), "1.0".into(), "2.fc45".into())]
        );
        let vr = [("foo".to_string(), "1.0-2.fc45".to_string())];
        assert_eq!(f.resolve_source_vr("x").unwrap(), vr);
        assert_eq!(f.pkgs_source_vr(&["x"]).unwrap(), vr);

        // The same package from two repositories is one NVR.
        let (dir, f) = answering("foo : 1 : 2\nfoo : 1 : 2\nbar : 3 : 4\n", 0);
        assert_eq!(f.src_nvrs(&x).unwrap(), ["foo-1-2", "bar-3-4"]);
        assert_eq!(
            asked(&dir),
            "pkgs --src -F line:name,version,release -b rawhide -- x"
        );

        let (dir, f) = answering("python3-a+b : python-a\n(none)\n", 0);
        let pairs = [("python3-a+b".to_string(), "python-a".to_string())];
        assert_eq!(f.whatrequires_binaries(&x).unwrap(), pairs);
        assert_eq!(
            asked(&dir),
            "whatrequires -F line:name,source -b rawhide -- x"
        );
        assert_eq!(f.whatrequires_notsrc(&x).unwrap(), pairs);
        assert_eq!(
            asked(&dir),
            "whatrequires -S -F line:name,source -b rawhide -- x"
        );
    }

    #[test]
    fn json_queries_read_the_array_fedrq_prints() {
        let x = ["x".to_string()];
        let (dir, f) = answering(r#"[{"name": "foo", "repoid": "fedora"}]"#, 0);
        let check = |got: Result<Vec<PkgInfo>, Error>, formatter: &str, operand: &str| {
            let names: Vec<String> = got.unwrap().into_iter().map(|p| p.name).collect();
            assert_eq!(names, ["foo"], "{formatter}");
            assert_eq!(asked(&dir), format!("{formatter} -b rawhide -- {operand}"));
        };
        let fields = "name,provides,source_name,repoid";
        check(
            f.subpkgs_provides_info(&x),
            &format!("subpkgs -S -F json:{fields}"),
            "x",
        );
        let fields = "name,requires,source_name,repoid";
        check(
            f.subpkgs_info(&x),
            &format!("subpkgs -S -F json:{fields}"),
            "x",
        );
        check(
            f.srcs_info(&x),
            &format!("pkgs --src -F json:{fields}"),
            "x",
        );
        check(
            f.whatrequires_notsrc_info(&x),
            &format!("whatrequires -S -F json:{fields}"),
            "x",
        );
        check(
            f.providers_info(&x),
            "pkgs -P -S -F json:name,requires,provides,source_name,repoid",
            "x",
        );
        check(
            f.providers_vr_info(&x),
            "pkgs -P -S -F json:name,provides,source_name,repoid,version,release",
            "x",
        );
        check(
            f.pkgs_requires_info(&x),
            "pkgs --notsrc -F json:name,requires",
            "x",
        );
        check(
            f.pkgs_provides_info(&x),
            "pkgs --notsrc -F json:name,provides",
            "x",
        );
        check(
            f.file_providers_info(&x),
            "pkgs -P -S -F json:name,files,provides",
            "x",
        );
        check(
            f.binaries_info(),
            "pkgs -S -F json:name,requires,provides,source_name,repoid,version,release",
            "*",
        );
    }

    #[test]
    fn an_empty_batch_runs_nothing() {
        // Without operands fedrq would sweep the whole repository.
        let (dir, f) = answering("unexpected\n", 1);
        let none: [String; 0] = [];
        assert!(f.whatrequires(&none).unwrap().is_empty());
        assert!(f.whatrequires_binaries(&none).unwrap().is_empty());
        assert!(f.whatrequires_notsrc(&none).unwrap().is_empty());
        assert!(f.whatrequires_notsrc_info(&none).unwrap().is_empty());
        assert!(f.whatrequires_src(&none).unwrap().is_empty());
        assert!(f.pkgs_source_vr(&[]).unwrap().is_empty());
        assert!(f.subpkgs_provides_info(&none).unwrap().is_empty());
        assert!(f.subpkgs_info(&none).unwrap().is_empty());
        assert!(f.srcs_info(&none).unwrap().is_empty());
        assert!(f.providers_info(&none).unwrap().is_empty());
        assert!(f.providers_vr_info(&none).unwrap().is_empty());
        assert!(f.pkgs_requires_info(&none).unwrap().is_empty());
        assert!(f.pkgs_provides_info(&none).unwrap().is_empty());
        assert!(f.file_providers_info(&none).unwrap().is_empty());
        assert!(f.src_nvrs(&none).unwrap().is_empty());
        assert!(!dir.path().join("args").exists());
    }

    #[test]
    fn source_checks_leave_out_none() {
        let (_dir, f) = answering("(none)\n", 0);
        assert!(!f.src_exists("x").unwrap());
        assert!(f.all_sources().unwrap().is_empty());
        let (dir, f) = answering("b\n(none)\na\nb\n", 0);
        assert!(f.src_exists("x").unwrap());
        assert_eq!(asked(&dir), "pkgs --src -b rawhide -- x");
        assert_eq!(f.all_sources().unwrap(), ["a", "b"]);
        assert_eq!(asked(&dir), "pkgs -F source -b rawhide -- *");
    }

    #[test]
    fn a_failed_run_reports_fedrqs_status_and_stderr() {
        let (_dir, f) = answering("", 3);
        let err = f.repolist().unwrap_err();
        assert!(matches!(err, Error::Exit { .. }), "{err:?}");
        let msg = err.to_string();
        assert!(msg.contains('3'), "{msg}");
        assert!(msg.ends_with(": no such branch"), "{msg}");
        assert!(f.subpkgs_info(&["x".to_string()]).is_err());
    }

    #[test]
    fn output_that_is_not_the_json_asked_for_is_an_error() {
        let (_dir, f) = answering("not json\n", 0);
        let x = ["x".to_string()];
        for err in [
            f.subpkgs_info(&x).unwrap_err(),
            f.binaries_info().unwrap_err(),
            f.pkgs_requires_info(&x).unwrap_err(),
            f.pkgs_provides_info(&x).unwrap_err(),
            f.whatrequires_notsrc_info(&x).unwrap_err(),
        ] {
            assert!(matches!(err, Error::Parse(_)), "{err:?}");
            assert!(err.to_string().starts_with("unexpected fedrq output: "));
        }
    }

    #[test]
    fn cache_clearing_removes_both_caches_and_expiry_only_one_repo() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, libdnf5) = (dir.path().join("fedrq"), dir.path().join("libdnf5"));
        std::fs::create_dir_all(cache.join("45/copr:x-abc")).unwrap();
        std::fs::create_dir_all(cache.join("45/fedora-def")).unwrap();
        std::fs::write(cache.join("stray-file"), b"").unwrap();
        std::fs::create_dir_all(&libdnf5).unwrap();
        std::fs::write(libdnf5.join("copr:x.solv"), b"").unwrap();
        assert_eq!(expire_repo_cache_in(&cache, &libdnf5, "copr:x").unwrap(), 2);
        assert!(cache.join("45/fedora-def").exists());
        assert!(!cache.join("45/copr:x-abc").exists());

        clear_caches_in(&cache, &libdnf5).unwrap();
        assert!(!cache.exists() && !libdnf5.exists());
        // Already gone is nothing to do, and nothing to expire.
        clear_caches_in(&cache, &libdnf5).unwrap();
        assert_eq!(expire_repo_cache_in(&cache, &libdnf5, "copr:x").unwrap(), 0);
    }

    #[test]
    fn a_dependency_is_named_by_its_first_word() {
        assert_eq!(dep_name("foo >= 1.0"), "foo");
        assert_eq!(dep_name("libfoo.so.1()(64bit)"), "libfoo.so.1()(64bit)");
        assert_eq!(dep_name(""), "");
    }

    #[test]
    fn either_alternative_of_an_or_satisfies_it() {
        let pkg = PkgInfo::new("b", vec![], vec!["b = 2".to_string()], None, "fedora");
        assert!(pkg.satisfies("(a or b >= 1)"));
        assert!(!pkg.satisfies("(a or b >= 3)"));
        // An operator with no name before it constrains nothing.
        assert!(!pkg.satisfies("(>= 2)"));
    }
}
