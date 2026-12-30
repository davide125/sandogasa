// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch check --orig`: how the orig tarball differs from upstream's
//! git, at the tag of the same release.
//!
//! What a release tarball has and git doesn't, nobody reads: the xz
//! backdoor was started from a file that was only in the tarball. But
//! most such tarballs differ, by generated files, so this lists what
//! differs and gives no verdict. What a build can run is listed by name,
//! the rest by directory.
//!
//! Upstream's repository is read into a temporary one, and nothing in it
//! or in the tarball is run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sandogasa_archive::{Archive, Changes, Compare, Entry, Kind, Reader, compare};

use crate::archivecheck::{argv, query, remote_refs};
use crate::bts::printable;
use crate::check::{Finding, Severity, upstream_version};
use crate::gbpconf::{self, version_to_tag};
use crate::git;
use crate::lookup::status_line;
use crate::ui::Ui;

/// The tools the comparison runs, for [`sandogasa_cli::require_tools`].
pub const TOOLS: [(&str, &str, Option<&str>); 1] =
    [("bsdtar", "sudo apt install libarchive-tools", None)];

/// With more groups than this, files are grouped by top directory only.
const GROUPS_MAX: usize = 30;

/// Compare the orig tarball of `source` at `version`, next to the
/// repository, with upstream's tag, adding to `findings`. An error is a
/// comparison that could not be made.
pub fn run(
    ui: &Ui,
    repo: &Path,
    source: &str,
    version: &str,
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    // One in the native format can have a revision.
    let format = std::fs::read_to_string(repo.join("debian/source/format"));
    if !version.contains('-') || format.is_ok_and(|format| format.contains("(native)")) {
        eprintln!("note: {source} {version} is a native package, with no orig tarball to compare");
        return Ok(());
    }
    let upstream = upstream_version(version);
    let orig = crate::rebuild::orig_tarball(repo, source, upstream).ok_or_else(|| {
        format!(
            "no {source}_{upstream}.orig.tar.* next to the repository; origtargz \
             (devscripts) or gbp export-orig gets it"
        )
    })?;
    let from = Upstream::of(repo)?;

    ui.step("List the tags upstream has");
    status_line(
        ui,
        &format!("Comparing the orig tarball with {} ...", from.url),
    );
    let ls_remote = quiet_git(&["ls-remote", "--tags", "--", &from.name]);
    let refs = remote_refs(&query(ui, &ls_remote, repo)?);
    let conf = gbpconf::read_repo(repo, "import-orig");
    let formats: Vec<&str> = [&conf.upstream_vcs_tag, &conf.upstream_tag]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|format| !format.is_empty())
        .collect();
    let release = release_tag(&refs, source, upstream, &formats)
        .map_err(|why| format!("{}: {why}", from.url))?;

    let reader = Reader::default();
    let open = |path: &Path| {
        reader
            .open(path)
            .map_err(|e| printable(&format!("could not read {}: {e}", path.display())))
    };
    let ours = open(&orig)?;
    let top = top_dir(&ours, upstream)?;
    let dir = tempfile::tempdir().map_err(|e| format!("could not make a directory: {e}"))?;
    let (tar, submodules) = tag_tarball(ui, repo, &from.name, &release, &top, dir.path())?;
    ui.step("Compare the files in the two");
    let theirs = open(&tar)?;
    let changes = compare(&theirs, &ours, &Compare::default())
        .map_err(|e| printable(&format!("could not compare them: {e}")))?;
    let name = orig
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let at = printable(&format!(
        "upstream's tag {} ({})",
        release.tag,
        release.commit.get(..12).unwrap_or(&release.commit)
    ));
    if changes.is_same() {
        eprintln!("note: {name} has the same files as {at}");
        return Ok(());
    }
    let differences = Differences::new(&changes, &top, &submodules);
    let by_hand = by_hand(&from.url, &release.tag, &name, &top);
    findings.push(finding(&name, &at, &differences).with_command(printable(&by_hand)));
    Ok(())
}

/// Upstream's repository.
struct Upstream {
    /// What git is given: a remote's name, which keeps a token in its URL
    /// out of what is printed, or a URL.
    name: String,
    /// Its URL, to show, without a user or password.
    url: String,
}

impl Upstream {
    /// The remote `upstream`, or what `debian/upstream/metadata` names.
    fn of(repo: &Path) -> Result<Self, String> {
        const REMOTE: &str = "upstream";
        if git::remotes(repo).iter().any(|remote| remote == REMOTE) {
            let url = git::remote_url(repo, REMOTE).ok_or("the remote upstream has no URL")?;
            return Ok(Self {
                name: REMOTE.to_string(),
                url: printable(&without_user(&url)),
            });
        }
        let metadata = std::fs::read_to_string(repo.join("debian/upstream/metadata"));
        let url = repository(&metadata.unwrap_or_default()).ok_or(
            "cannot tell where upstream's git is: there is no remote named upstream, and \
             debian/upstream/metadata has no Repository field",
        )?;
        // The package may be someone else's: git can run a program for some
        // URLs, or read a path here, and a terminal obeys what it is shown.
        let fine = ["https://", "http://", "git://"]
            .iter()
            .any(|scheme| url.starts_with(scheme))
            && printable(&url) == url;
        if !fine {
            return Err(printable(&format!(
                "debian/upstream/metadata names {url} as upstream's repository, which is \
                 not a git URL to read over the network"
            )));
        }
        Ok(Self {
            url: without_user(&url),
            name: url,
        })
    }
}

/// `url` without the user and password in it.
fn without_user(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    format!("{scheme}://{host}{path}")
}

/// The `Repository` of a `debian/upstream/metadata`.
fn repository(metadata: &str) -> Option<String> {
    let value = metadata
        .lines()
        .find_map(|line| line.strip_prefix("Repository:"))?;
    let value = value.split(" #").next().unwrap_or(value).trim();
    let value = value.trim_matches(['"', '\'']);
    (!value.is_empty()).then(|| value.to_string())
}

/// A `git` command that fails where git would ask for a password, as
/// GitHub has it do for a repository that isn't there.
fn quiet_git(args: &[&str]) -> Vec<String> {
    let mut words = argv(&["env", "GIT_TERMINAL_PROMPT=0", "GIT_ASKPASS=true", "git"]);
    words.extend(argv(args));
    words
}

/// Upstream's tag for a release, and the commit it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Release {
    tag: String,
    commit: String,
}

/// The tag in `refs` for the release `version` of `source`: the one the
/// configured `formats` name, or else the one that reads as this version.
/// When several do, on different commits, one with the prefix of a format
/// goes first, then one that names the package or nothing else.
///
/// A tag of the packaging doesn't count, such as `upstream/1.0`, which
/// gbp makes when it imports the tarball: a repository can have upstream's
/// tags and those.
fn release_tag(
    refs: &BTreeMap<String, String>,
    source: &str,
    version: &str,
    formats: &[&str],
) -> Result<Release, String> {
    let release = |tag: &str| {
        // The server may be anyone's, and a terminal obeys what it is shown.
        let ours = ["debian/", "upstream/"]
            .iter()
            .any(|dir| tag.starts_with(dir));
        if ours || printable(tag) != tag {
            return None;
        }
        let name = format!("refs/tags/{tag}");
        let commit = refs
            .get(&format!("{name}^{{}}"))
            .or_else(|| refs.get(&name))?;
        Some(Release {
            tag: tag.to_string(),
            commit: commit.clone(),
        })
    };
    let named = formats
        .iter()
        .flat_map(|format| [version, unpacked_version(version)].map(|v| version_to_tag(format, v)));
    if let Some(found) = named.into_iter().find_map(|tag| release(&tag)) {
        return Ok(found);
    }
    let configured: Vec<&str> = formats
        .iter()
        .filter_map(|format| format.split_once("%("))
        .map(|(prefix, _)| prefix)
        .collect();
    let wanted = plain_version(unpacked_version(version));
    let reading_as = |plain: &dyn Fn(&str) -> String| -> Vec<(u8, Release)> {
        refs.keys()
            .filter_map(|name| name.strip_prefix("refs/tags/"))
            .filter(|tag| !tag.ends_with("^{}"))
            .filter_map(|tag| {
                let (prefix, fits) = version_prefix(tag, source, &wanted, plain)?;
                let rank = match (configured.contains(&prefix), fits) {
                    (true, _) => 0,
                    (false, true) => 1,
                    (false, false) => 2,
                };
                Some((rank, release(tag)?))
            })
            .collect()
    };
    let mut found = reading_as(&plain_version);
    if found.is_empty() {
        // `7.1.2-3`, packaged as 7.1.2.3.
        found = reading_as(&|tag| plain_version(tag).replace('-', "."));
    }
    found.sort_by_key(|(rank, _)| *rank);
    let Some((best, first)) = found.first().cloned() else {
        return Err(format!("it has no tag for {version}"));
    };
    let rivals: Vec<String> = found
        .iter()
        .filter(|(rank, release)| *rank == best && release.commit != first.commit)
        .map(|(_, release)| release.tag.clone())
        .collect();
    if rivals.is_empty() {
        return Ok(first);
    }
    Err(printable(&format!(
        "more than one tag reads as {version}: {} and {}; set upstream-vcs-tag in \
         debian/gbp.conf to upstream's format",
        first.tag,
        rivals.join(", ")
    )))
}

/// What comes before the version `wanted` in a `tag` that ends in it, as
/// `plain` spells it, and whether that is nothing, `v` or the package's
/// name.
fn version_prefix<'a>(
    tag: &'a str,
    source: &str,
    wanted: &str,
    plain: &dyn Fn(&str) -> String,
) -> Option<(&'a str, bool)> {
    before_version(tag, wanted, plain).find_map(|before| {
        let prefix = before.to_ascii_lowercase();
        let name = prefix.trim_end_matches(['-', '_', '/', '.']);
        // `foo-v1.0`
        let name = ["-v", "_v", "/v"]
            .iter()
            .find_map(|v| name.strip_suffix(v))
            .unwrap_or(name);
        let fits = matches!(name, "" | "v") || name == source.to_ascii_lowercase();
        // `1.0-rc` isn't a prefix.
        (fits || !name.contains(|c: char| c.is_ascii_digit())).then_some((before, fits))
    })
}

/// What can come before the version `wanted` in a `name` that ends in it.
fn before_version<'a>(
    name: &'a str,
    wanted: &str,
    plain: &dyn Fn(&str) -> String,
) -> impl Iterator<Item = &'a str> {
    let bytes = name.as_bytes();
    (0..name.len())
        .filter(|&at| bytes[at].is_ascii_digit())
        .filter(|&at| at == 0 || !(bytes[at - 1].is_ascii_digit() || bytes[at - 1] == b'.'))
        .filter(move |&at| plain(&name[at..]) == wanted)
        .map(|at| &name[..at])
}

/// An upstream version without the mark of a repack, the versions of
/// bundled components (`1.2+~cs3.4`), what it was before a `+really`, or
/// the `0~` before a date.
fn unpacked_version(version: &str) -> &str {
    let version = version.split_once("+really").map_or(version, |(_, v)| v);
    let end = ["dfsg", "ds", "repack"]
        .iter()
        .flat_map(|mark| ['+', '~', '.', '-'].map(|sep| format!("{sep}{mark}")))
        .chain(["+~".to_string()])
        .filter_map(|mark| version.find(&mark))
        .min();
    let version = end.map_or(version, |end| &version[..end]);
    version
        .strip_prefix("0~")
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(version)
}

/// A version spelled one way, for tags (`1_0`, `1.0-rc.1`) and Debian
/// versions (`1.0~rc1`) to be the same. Between digits, what separates
/// them stays, so that `1.2+3` is not `1.23`, nor `1.0-1` `1.0.1`; only a
/// version without a `.` has another in its place.
fn plain_version(version: &str) -> String {
    let dotted = version.contains('.');
    let chars: Vec<char> = version.to_ascii_lowercase().chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let mut plain = String::new();
    for (at, c) in chars.iter().enumerate() {
        match c {
            '.' | '-' | '_' | '~' | '+' => {
                if at > 0 && digit(at - 1) && digit(at + 1) {
                    plain.push(match c {
                        '-' | '_' if !dotted => '.',
                        '_' => '-',
                        c => *c,
                    });
                }
            }
            c => plain.push(*c),
        }
    }
    plain
}

/// `git archive` of upstream's `tag`, in `dir`, as a forge makes it but
/// with its files in `top`, and the paths where it has a submodule, which
/// such an archive leaves empty.
fn tag_tarball(
    ui: &Ui,
    repo: &Path,
    from: &str,
    release: &Release,
    top: &Path,
    dir: &Path,
) -> Result<(PathBuf, BTreeSet<PathBuf>), String> {
    let bare = dir.join("git");
    let git_dir = format!("--git-dir={}", bare.display());
    let full = format!("refs/tags/{}", release.tag);
    ui.step("Fetch the tag into a temporary repository");
    let mut init = argv(&["git", "init", "-q", "--bare"]);
    // git doesn't fetch from one kind of hash to the other.
    if release.commit.len() == 64 {
        init.push("--object-format=sha256".into());
    }
    init.push(bare.display().to_string());
    query(ui, &init, repo)?;
    // Such as git-lfs, which would download files.
    let attributes = bare.join("info/attributes");
    std::fs::create_dir_all(bare.join("info"))
        .and_then(|()| std::fs::write(&attributes, "* -filter\n"))
        .map_err(|e| format!("could not write {}: {e}", attributes.display()))?;
    // The package's own configuration, for the remote's name, and for
    // settings such as a proxy or an SSH command.
    let config = git::rev_parse(repo, "--git-common-dir")
        .map(|dir| repo.join(dir).join("config"))
        .and_then(|config| std::path::absolute(config).ok())
        .ok_or("could not find the repository's git configuration")?;
    let include = format!("include.path={}", config.display());
    let refspec = format!("+{full}:{full}");
    let fetch = |depth: &[&str]| {
        let mut words = vec![git_dir.as_str(), "-c", &include, "fetch", "-q", "--no-tags"];
        words.extend(["--no-filter", "--refmap="]);
        words.extend(depth);
        words.extend(["--", from, &refspec]);
        query(ui, &quiet_git(&words), repo)
    };
    // A server of plain files has no shallow fetch.
    fetch(&["--depth=1"]).or_else(|_| fetch(&[]))?;
    // Or `$Format:%d$` in a file (`export-subst`) would say `grafted`.
    match std::fs::remove_file(bare.join("shallow")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("could not change the temporary repository: {e}"));
        }
        _ => {}
    }
    let tree = query(
        ui,
        &argv(&["git", &git_dir, "ls-tree", "-r", "-z", &full]),
        repo,
    )?;
    let tar = dir.join("upstream.tar");
    let output = format!("--output={}", tar.display());
    let mut archive = argv(&["git", &git_dir, "archive", "--format=tar", &output]);
    if !top.as_os_str().is_empty() {
        archive.push(format!("--prefix={}/", top.display()));
    }
    archive.push(full);
    ui.step("Make an archive of the tag");
    query(ui, &archive, repo)?;
    Ok((tar, submodules(&tree)))
}

/// The submodules in the output of `git ls-tree -r -z`.
fn submodules(tree: &str) -> BTreeSet<PathBuf> {
    tree.split('\0')
        .filter(|line| line.starts_with("160000 "))
        .filter_map(|line| line.split_once('\t'))
        .map(|(_, path)| PathBuf::from(path))
        .collect()
}

/// The directory an orig tarball has upstream's files in: the one with all
/// its files, or the one named for the release (`foo-1.0/`, with a
/// `package.xml` beside it). Empty when there is none.
fn top_dir(orig: &Archive, version: &str) -> Result<PathBuf, String> {
    let files = || {
        (orig.entries().iter())
            .chain(orig.left_out())
            .filter(|entry| entry.kind != Kind::Dir)
    };
    let dirs: BTreeSet<&Path> = files()
        .filter_map(|entry| {
            let mut parts = entry.path.components();
            let first = parts.next()?;
            parts.next().map(|_| Path::new(first.as_os_str()))
        })
        .collect();
    let has_all = |dir: &&&Path| files().all(|entry| entry.path.starts_with(dir));
    let wanted = plain_version(unpacked_version(version));
    let named = |dir: &&&Path| {
        before_version(&dir.to_string_lossy(), &wanted, &plain_version)
            .any(|name| name.is_empty() || name.ends_with(['-', '_']))
    };
    let top = (dirs.iter().find(has_all))
        .or_else(|| dirs.iter().find(named))
        .map(|dir| dir.to_path_buf())
        .unwrap_or_default();
    // It becomes part of a command that is shown.
    let shown = top.display().to_string();
    match top.to_str().is_some_and(|name| printable(name) == name) {
        true => Ok(top),
        false => Err(printable(&format!(
            "the orig tarball has its files in a directory with an unprintable name: {shown}"
        ))),
    }
}

/// What differs, in lines to show.
#[derive(Debug, Default, PartialEq, Eq)]
struct Differences {
    changed: usize,
    added: usize,
    removed: usize,
    items: Vec<String>,
}

impl Differences {
    /// `top` is the directory upstream's files are in, on both sides.
    fn new(changes: &Changes, top: &Path, submodules: &BTreeSet<PathBuf>) -> Self {
        let without = |entry: &Entry| {
            let path = entry.path.strip_prefix(top);
            path.unwrap_or(&entry.path).to_path_buf()
        };
        let mut items: Vec<String> = changes
            .changed
            .iter()
            .map(|change| {
                format!(
                    "differs: {} ({}, {} in git)",
                    without(&change.new).display(),
                    described(&change.new),
                    described(&change.old)
                )
            })
            .collect();

        let mut in_submodule: BTreeMap<&PathBuf, usize> = BTreeMap::new();
        let mut others = Vec::new();
        let (added, beside): (Vec<&Entry>, Vec<&Entry>) =
            (changes.added.iter()).partition(|entry| entry.path.starts_with(top));
        let added: Vec<PathBuf> = added.into_iter().map(without).collect();
        let (beside_run, beside): (Vec<PathBuf>, Vec<PathBuf>) = beside
            .into_iter()
            .map(without)
            .partition(|path| runs_in_a_build(path));
        for path in &added {
            if let Some(module) = submodules.iter().find(|module| path.starts_with(module)) {
                *in_submodule.entry(module).or_default() += 1;
            } else if runs_in_a_build(path) {
                items.push(format!("only in the tarball: {}", path.display()));
            } else {
                others.push(path.clone());
            }
        }
        let beside_top = format!("only in the tarball, beside {}/", top.display());
        items.extend(
            (beside_run.iter().map(|path| path.display().to_string()))
                .chain(groups(&beside))
                .map(|what| format!("{beside_top}: {what}")),
        );
        items.extend(in_submodule.iter().map(|(module, files)| {
            format!(
                "only in the tarball: {}/ ({}, a submodule in git, not compared)",
                module.display(),
                count(*files, "file")
            )
        }));
        let grouped = |paths: &[PathBuf], what: &str| {
            groups(paths)
                .into_iter()
                .map(|group| format!("{what}: {group}"))
                .collect::<Vec<_>>()
        };
        items.extend(grouped(&others, "only in the tarball"));
        let removed: Vec<PathBuf> = changes.removed.iter().map(without).collect();
        items.extend(grouped(&removed, "only in git"));
        Self {
            changed: changes.changed.len(),
            added: changes.added.len(),
            removed: removed.len(),
            items: items.iter().map(|item| printable(item)).collect(),
        }
    }
}

/// A file in a few words: its size, or where a link points.
fn described(entry: &Entry) -> String {
    match (&entry.kind, &entry.link) {
        (_, Some(link)) => format!("a link to {}", link.display()),
        (Kind::File, _) => count(entry.size as usize, "byte"),
        _ => "no regular file".to_string(),
    }
}

/// Whether a build would run or compile the file, or make such a file from
/// it, going by its name.
fn runs_in_a_build(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    // What `configure` makes the file from.
    let mut name = name.as_str();
    while let Some(made) = name.strip_suffix(".in") {
        name = made;
    }
    let by_extension = Path::new(name)
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|ext| {
            [
                "ac", "am", "asm", "awk", "bash", "bat", "bzl", "c", "cc", "cjs", "cmake", "cpp",
                "cs", "cxx", "f90", "go", "gradle", "gyp", "h", "hh", "hpp", "hs", "java", "js",
                "kt", "l", "ll", "lua", "m4", "mjs", "mk", "ml", "php", "pl", "pm", "py", "pyx",
                "rb", "rs", "s", "scm", "sh", "swift", "tcl", "ts", "vala", "y", "yy", "zig",
            ]
            .contains(&ext.as_str())
        });
    by_extension
        || name.starts_with("makefile")
        || [
            "ar-lib",
            "autogen",
            "bootstrap",
            "build",
            "build.xml",
            "cargo.toml",
            "cmakelists.txt",
            "compile",
            "config.guess",
            "config.rpath",
            "config.status",
            "config.sub",
            "configure",
            "depcomp",
            "gemfile",
            "gnumakefile",
            "install-sh",
            "jamfile",
            "jamroot",
            "libtool",
            "meson.build",
            "meson_options.txt",
            "missing",
            "mkinstalldirs",
            "package.json",
            "pom.xml",
            "py-compile",
            "pyproject.toml",
            "rakefile",
            "sconscript",
            "sconstruct",
            "setup.cfg",
            "test-driver",
            "waf",
            "wscript",
            "ylwrap",
        ]
        .contains(&name)
}

/// `paths` in groups of one directory and extension (`po/*.gmo (26
/// files)`), or by top directory if that makes too many; a file alone in
/// its group is named.
fn groups(paths: &[PathBuf]) -> Vec<String> {
    let by = |key: &dyn Fn(&Path) -> String| {
        let mut groups: BTreeMap<String, Vec<&PathBuf>> = BTreeMap::new();
        for path in paths {
            groups.entry(key(path)).or_default().push(path);
        }
        groups
    };
    let mut groups = by(&|path| {
        let file = match path.extension() {
            Some(ext) => format!("*.{}", ext.to_string_lossy()),
            None => "* without an extension".to_string(),
        };
        let dir = path.parent().unwrap_or(Path::new(""));
        dir.join(file).display().to_string()
    });
    if groups.len() > GROUPS_MAX {
        groups = by(&|path| {
            let mut parts = path.components();
            let first = parts.next().map(|part| part.as_os_str().to_string_lossy());
            match (first, parts.next()) {
                (Some(dir), Some(_)) => format!("{dir}/"),
                _ => "the top directory".to_string(),
            }
        });
    }
    groups
        .into_iter()
        .map(|(group, paths)| match paths[..] {
            [path] => path.display().to_string(),
            _ => format!("{group} ({})", count(paths.len(), "file")),
        })
        .collect()
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What to say of the `differences` between the tarball `name` and
/// upstream's tag, `at`.
fn finding(name: &str, at: &str, differences: &Differences) -> Finding {
    let Differences {
        changed,
        added,
        removed,
        items,
    } = differences;
    let parts: Vec<String> = [
        (*changed > 0).then(|| match changed {
            1 => "1 file differs".to_string(),
            n => format!("{n} files differ"),
        }),
        (*added > 0).then(|| format!("{} only in the tarball", are(*added))),
        (*removed > 0).then(|| format!("{} only in git", are(*removed))),
    ]
    .into_iter()
    .flatten()
    .collect();
    Finding::new(
        "orig-differs-from-git",
        Severity::Note,
        format!(
            "{name} does not have the same files as {at}: {}. Many release tarballs \
             add generated files and leave others out, so this is no sign of anything \
             by itself; look at what differs, and at what a build runs",
            parts.join(", ")
        ),
    )
    .with_items(items.clone())
}

fn are(n: usize) -> String {
    match n {
        1 => "1 is".to_string(),
        n => format!("{n} are"),
    }
}

/// The comparison with everyday tools, from the repository.
fn by_hand(url: &str, tag: &str, orig: &str, top: &Path) -> String {
    let quote = sandogasa_cli::explain::shell_quote;
    format!(
        "git clone -q --depth 1 -b {} {} ../compare-git && mkdir ../compare-orig && \
         tar -xf {} -C ../compare-orig && diff -rq ../compare-git {}",
        quote(tag),
        quote(url),
        quote(&format!("../{orig}")),
        quote(&Path::new("../compare-orig").join(top).display().to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(names: &[(&str, &str)]) -> BTreeMap<String, String> {
        names
            .iter()
            .map(|(tag, commit)| (format!("refs/tags/{tag}"), commit.to_string()))
            .collect()
    }

    fn found(names: &[(&str, &str)], version: &str) -> Result<String, String> {
        release_tag(&tags(names), "foofmt", version, &[]).map(|release| release.tag)
    }

    #[test]
    fn a_release_is_found_however_its_tag_spells_it() {
        for (tag, version) in [
            ("1.0", "1.0"),
            ("v1.0", "1.0+dfsg"),
            ("v1.0", "1.0+ds1"),
            ("foofmt-1.0", "1.0"),
            ("foofmt-v1.0", "1.0"),
            ("release/1.0", "1.0"),
            ("v1_0_2", "1.0.2"),
            ("R_1_0", "1.0"),
            ("v1.0-rc.1", "1.0~rc1"),
            ("1.0rc1", "1.0~rc1"),
            ("20261204", "0~20261204"),
            ("v1.0", "1.0+~cs4.5.6"),
            ("v1.0", "2.0+really1.0"),
            ("v1.0+3", "1.0+3"),
            ("v1.0-3", "1.0.3"),
            ("v1.0-rc1.1", "1.0~rc1.1"),
        ] {
            let names = [("v0.9", "a"), (tag, "b"), ("v1.0.1", "c")];
            assert_eq!(found(&names, version).as_deref(), Ok(tag), "{version}");
        }
        // Not this release: another one, a pre-release, a snapshot.
        for (tag, version) in [
            ("v11.0", "1.0"),
            ("v2.1.0", "1.0"),
            ("v1.0-rc1", "1"),
            ("v1.0-rc1", "1.0"),
            ("v1.0", "1.0+git20261204"),
            ("foo2-1.0", "1.0"),
            ("v1.23", "1.2+3"),
            ("v1.23", "1.2~3"),
            ("v1.0-rc11", "1.0~rc1.1"),
            // gbp's own, and one that would drive a terminal.
            ("upstream/1.0", "1.0"),
            ("debian/1.0", "1.0"),
            ("\u{1b}[Jv1.0", "1.0"),
        ] {
            assert!(found(&[(tag, "b")], version).is_err(), "{tag} {version}");
        }
    }

    #[test]
    fn one_of_several_tags_is_taken_only_when_it_is_clear_which() {
        // The same commit under two names, and the package's own tag.
        assert!(found(&[("v1.0", "a"), ("1.0", "a")], "1.0").is_ok());
        let names = [("bar-1.0", "a"), ("foofmt-1.0", "b"), ("quux-1.0", "c")];
        assert_eq!(found(&names, "1.0").as_deref(), Ok("foofmt-1.0"));
        let names = [("v1.0-1", "a"), ("v1.0.1", "b")];
        assert_eq!(found(&names, "1.0.1").as_deref(), Ok("v1.0.1"));
        let import = tags(&[("upstream/1.0", "a"), ("v1.0", "b")]);
        let release = release_tag(&import, "foofmt", "1.0", &["upstream/%(version)s"]);
        assert_eq!(release.unwrap().tag, "v1.0");
        let err = found(&[("bar-1.0", "a"), ("quux-1.0", "c")], "1.0").unwrap_err();
        assert!(err.contains("bar-1.0 and quux-1.0; set upstream-vcs-tag"));
        // What the configuration names goes first, as advised, for a repack
        // and a pre-release too, and an annotated tag is taken for its
        // commit.
        let mut refs = tags(&[("bar-1.0", "a"), ("quux-1.0", "tag")]);
        refs.insert("refs/tags/quux-1.0^{}".into(), "commit".into());
        let formats = ["", "quux-%(version)s"];
        let release = release_tag(&refs, "foofmt", "1.0+dfsg", &formats).unwrap();
        assert_eq!(release.tag, "quux-1.0");
        assert_eq!(release.commit, "commit");
        let refs = tags(&[("bar-1.0-rc1", "a"), ("quux-1.0-rc1", "b")]);
        let release = release_tag(&refs, "foofmt", "1.0~rc1", &formats).unwrap();
        assert_eq!(release.tag, "quux-1.0-rc1");
    }

    #[test]
    fn the_repository_is_read_from_the_metadata() {
        for (metadata, url) in [
            (
                "Repository: https://x.example/a.git\n",
                Some("https://x.example/a.git"),
            ),
            (
                "Name: a\nRepository: \"https://x.example/a\" # git\n",
                Some("https://x.example/a"),
            ),
            ("Repository-Browse: https://x.example/a\n", None),
            ("Repository:\n", None),
        ] {
            assert_eq!(repository(metadata).as_deref(), url, "{metadata}");
        }
    }

    #[test]
    fn a_url_is_shown_without_its_password() {
        for (url, shown) in [
            ("https://u:p@x.example/a@b", "https://x.example/a@b"),
            ("https://token@x.example", "https://x.example"),
            ("git@x.example:a.git", "git@x.example:a.git"),
        ] {
            assert_eq!(without_user(url), shown);
        }
    }

    #[test]
    fn many_groups_become_one_per_top_directory() {
        let files = |n: usize| -> Vec<PathBuf> {
            (0..n)
                .flat_map(|i| [format!("doc/{i}/a.1"), format!("doc/{i}/b.1")])
                .chain(["NEWS".to_string(), "po/x.pot".to_string()])
                .map(PathBuf::from)
                .collect()
        };
        assert_eq!(
            groups(&files(2)),
            [
                "NEWS",
                "doc/0/*.1 (2 files)",
                "doc/1/*.1 (2 files)",
                "po/x.pot"
            ]
        );
        assert_eq!(groups(&files(40)), ["doc/ (80 files)", "po/x.pot", "NEWS"]);
    }

    #[test]
    fn what_a_build_runs_is_told_by_name() {
        for path in [
            "GNUmakefile",
            "a.sh.in",
            "wscript",
            "src/a.c",
            "configure",
            "m4/a.m4",
            "po/Makefile.in.in",
            "src/Makefile.in",
            "build-aux/config.sub",
        ] {
            assert!(runs_in_a_build(Path::new(path)), "{path}");
        }
        for path in ["NEWS", "po/lv.gmo", "configure.txt", "man/a.1"] {
            assert!(!runs_in_a_build(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn submodules_are_read_from_the_tree() {
        let tree = "100644 blob aa\tREADME\x00160000 commit bb\tvendor/a b\0";
        assert_eq!(
            submodules(tree),
            BTreeSet::from([PathBuf::from("vendor/a b")])
        );
    }
}
