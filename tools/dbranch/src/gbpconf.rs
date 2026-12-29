// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reader for git-buildpackage's config. dbranch uses it to learn which
//! branches are plumbing (`upstream-branch`, the pristine-tar branch),
//! how releases are tagged, and the user's notion of the Debian branch,
//! rather than hardcoding names.
//!
//! [`read`] answers as gbp does for the command dbranch stands in for:
//! every file gbp reads, with the command's own section over
//! `[DEFAULT]`. [`parse`] reads the `[DEFAULT]` of one file's text, for
//! code that edits `debian/gbp.conf`.
//!
//! Note: `debian-branch` in a repo's `debian/gbp.conf` is typically
//! *self-referential* (each release branch names itself), so it is
//! **not** a reliable merge source. The merge source is detected from
//! conventional names; see [`crate::plan::detect_debian_branch`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::git;

/// The gbp settings dbranch cares about. Fields are `None` when the
/// key is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GbpConfig {
    /// The compression of the orig tarballs gbp makes (`xz`, `gzip`, or
    /// `auto`).
    pub compression: Option<String>,
    pub debian_branch: Option<String>,
    /// The format naming the Debian release tags (`debian/%(version)s`).
    pub debian_tag: Option<String>,
    pub upstream_branch: Option<String>,
    /// The format naming upstream's release tags (`v%(version)s`).
    pub upstream_tag: Option<String>,
    pub pristine_tar: Option<bool>,
    /// Whether gbp signs the tags it makes (`sign-tags`).
    pub sign_tags: Option<bool>,
    /// The format naming the upstream git tag `gbp import-orig` links
    /// each import to (`upstream-vcs-tag`). Empty when set to nothing,
    /// which turns off a value from a file read earlier; see
    /// [`GbpConfig::upstream_vcs_tag_format`].
    pub upstream_vcs_tag: Option<String>,
}

impl GbpConfig {
    /// `debian-tag`, or gbp's default.
    pub fn debian_tag_format(&self) -> &str {
        self.debian_tag.as_deref().unwrap_or(DEFAULT_DEBIAN_TAG)
    }

    /// `upstream-tag`, or gbp's default.
    pub fn upstream_tag_format(&self) -> &str {
        self.upstream_tag.as_deref().unwrap_or(DEFAULT_UPSTREAM_TAG)
    }

    /// `upstream-vcs-tag`, unless unset or set to nothing, as gbp reads
    /// it.
    pub fn upstream_vcs_tag_format(&self) -> Option<&str> {
        self.upstream_vcs_tag.as_deref().filter(|f| !f.is_empty())
    }

    /// `upstream-branch`, or gbp's default.
    pub fn upstream_branch_name(&self) -> &str {
        self.upstream_branch
            .as_deref()
            .unwrap_or(DEFAULT_UPSTREAM_BRANCH)
    }
}

/// gbp's defaults for the keys above (`gbp/config.py`, 0.9.43).
pub const DEFAULT_DEBIAN_TAG: &str = "debian/%(version)s";
pub const DEFAULT_UPSTREAM_TAG: &str = "upstream/%(version)s";
pub const DEFAULT_UPSTREAM_BRANCH: &str = "upstream";

/// The config files gbp reads, in its order, later ones winning
/// (`GbpOptionParser.def_config_files`, 0.9.43), unless
/// `GBP_CONF_FILES` lists others.
const CONFIG_FILES: [&str; 5] = [
    "/etc/git-buildpackage/gbp.conf",
    "~/.gbp.conf",
    "%(top_dir)s/.gbp.conf",
    "%(top_dir)s/debian/gbp.conf",
    "%(git_dir)s/gbp.conf",
];

/// The settings `gbp <command>`, run in `repo`, would use.
pub fn read(repo: &Path, command: &str) -> GbpConfig {
    settings(&texts(repo, None, false), command)
}

/// [`read`], from the repository's own files only: for a setting that
/// says how this repository is laid out, which one in `~/.gbp.conf`,
/// meant for every package, does not. For the same reason it reads them
/// whatever `GBP_CONF_FILES` lists.
pub fn read_repo(repo: &Path, command: &str) -> GbpConfig {
    settings(&texts(repo, None, true), command)
}

/// [`read`], as if `branch` were checked out.
pub fn read_on(repo: &Path, branch: &str, command: &str) -> GbpConfig {
    settings(&texts(repo, Some(branch), false), command)
}

/// [`read_repo`], as if `branch` were checked out.
pub fn read_repo_on(repo: &Path, branch: &str, command: &str) -> GbpConfig {
    settings(&texts(repo, Some(branch), true), command)
}

/// The tag gbp names for `version` with tag format `format`, as gbp's
/// `DebianGitRepository.version_to_tag` does (0.9.43): `%(version)s`
/// with the version made a valid tag name the DEP-14 way (`~` as `_`,
/// `:` as `%`, a `.` before another `.`, the end or `lock` followed by
/// `#`), `%(hversion)s` the same with `.` as `-`, and
/// `%(version%A%B)s` with `A` replaced by `B` first (`\%` for a `%`).
///
/// Like gbp, a multi-character `B` keeps only its last character: gbp's
/// pattern repeats the group that captures it.
pub fn version_to_tag(format: &str, version: &str) -> String {
    let mut format = format.to_string();
    let mut version = version.to_string();
    if let Some((start, end, from, to)) = find_version_mangle(&format) {
        format.replace_range(start..end, "%(version)s");
        version = version.replace(from, &to);
    }
    let clean = sanitize_version(&version);
    format
        .replace("%(version)s", &clean)
        .replace("%(hversion)s", &clean.replace('.', "-"))
        .replace("%%", "%")
}

/// gbp's `version_mangle_re`, `%(version%M%R)s`: the byte range of the
/// first match, `M`, and the replacement (the last unit of `R`).
fn find_version_mangle(format: &str) -> Option<(usize, usize, char, String)> {
    const OPEN: &str = "%(version%";
    let mut from = 0;
    while let Some(off) = format[from..].find(OPEN) {
        let start = from + off;
        if let Some((end, m, r)) = parse_version_mangle(&format[start + OPEN.len()..]) {
            return Some((start, start + OPEN.len() + end, m, r));
        }
        from = start + 1;
    }
    None
}

/// The rest of a `%(version%` match: `M%R)s`, with `R` one or more of a
/// character other than `%` or an escaped `\%`.
fn parse_version_mangle(rest: &str) -> Option<(usize, char, String)> {
    let mut chars = rest.char_indices().peekable();
    let (_, m) = chars.next().filter(|(_, c)| *c != '%')?;
    chars.next().filter(|(_, c)| *c == '%')?;
    let mut last: Option<String> = None;
    loop {
        let (i, c) = chars.next()?;
        if c == ')' && last.is_some() && rest[i + 1..].starts_with('s') {
            return Some((i + 2, m, last?));
        }
        match c {
            '\\' if rest[i + 1..].starts_with('%') => {
                chars.next();
                last = Some("%".to_string());
            }
            '%' => return None,
            c => last = Some(c.to_string()),
        }
    }
}

/// gbp's `_sanitize_version`: a version made a valid git tag name.
fn sanitize_version(version: &str) -> String {
    let mut out = String::new();
    for (i, c) in version.char_indices() {
        out.push(c);
        let rest = &version[i + 1..];
        if c == '.' && (rest.is_empty() || rest.starts_with('.') || rest == "lock") {
            out.push('#');
        }
    }
    out.replace('~', "_").replace(':', "%")
}

/// The `[DEFAULT]` settings of one gbp config file's text, or those
/// before any section header.
pub fn parse(text: &str) -> GbpConfig {
    settings(&[text.to_string()], "")
}

/// The `key` of a config line (`key = value`), or `None` for blanks,
/// comments, and section headers.
fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with('#') || t.starts_with(';') {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

/// Return `text` with `key` set to `value`, preserving all other
/// lines, comments, and formatting. If the key is already present its
/// value is rewritten in place (keeping its indentation). Otherwise it
/// is inserted right after the `after` key's line when given and
/// present (so e.g. `debian-tag` sits under `debian-branch`), else
/// appended at the end. Used to set a new PPA branch's `debian-branch`
/// (point it at itself) and `debian-tag` (the `ubuntu/%(version)s`
/// tag format).
pub fn set_key(text: &str, key: &str, value: &str, after: Option<&str>) -> String {
    let exists = text.lines().any(|l| key_of(l) == Some(key));
    let mut out: Vec<String> = Vec::with_capacity(text.lines().count() + 1);
    let mut done = false;
    for raw in text.lines() {
        let this_key = key_of(raw);
        let indent = &raw[..raw.len() - raw.trim_start().len()];
        if exists {
            // Rewrite the existing line in place.
            if !done && this_key == Some(key) {
                out.push(format!("{indent}{key} = {value}"));
                done = true;
                continue;
            }
        }
        out.push(raw.to_string());
        // Insert a brand-new key right after its anchor line.
        if !exists && !done && after.is_some() && this_key == after {
            out.push(format!("{indent}{key} = {value}"));
            done = true;
        }
    }
    if !done {
        out.push(format!("{key} = {value}"));
    }
    let mut result = out.join("\n");
    if text.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Build a fresh `debian/gbp.conf` for a rebuild branch that has none.
///
/// A package whose maintainer isn't the person doing the rebuild often
/// has no `debian/gbp.conf` on its Debian branch (kept clean so it can be
/// contributed upstream). The rebuild branch still needs one so `gbp dch`
/// / `gbp tag` operate on *this* branch: `debian-branch` points at the
/// branch itself and `debian-tag` (when given) uses the branch's
/// namespace format (e.g. `ubuntu/%(version)s`) — a `debian/*` branch
/// (backports) omits it, since gbp's default `debian/%(version)s` is
/// already right. Kept minimal on purpose — plumbing branches
/// (`upstream-branch`, `pristine-tar`) are left to gbp's defaults /
/// `~/.gbp.conf` rather than guessed here.
pub fn new_config(debian_branch: &str, debian_tag: Option<&str>) -> String {
    match debian_tag {
        Some(tag) => {
            format!("[DEFAULT]\ndebian-branch = {debian_branch}\ndebian-tag = {tag}\n")
        }
        None => format!("[DEFAULT]\ndebian-branch = {debian_branch}\n"),
    }
}

/// A fresh gbp.conf for a repository packaged from upstream's git tags
/// (`dbranch clone`): the Debian branch, upstream's own mainline as
/// `upstream-branch`, the tag format naming upstream's releases, and
/// pristine-tar with `pristine-tar-commit` so `gbp export-orig`
/// records the tarball it generates from the tag.
///
/// `upstream_branch` is written whenever it is known, because gbp
/// defaults to a branch literally called `upstream` and this layout
/// has no reason to create one — upstream's history is the mainline
/// it was cloned from. Without the key, `gbp push` stops at
/// `revision 'refs/heads/upstream' not found`.
pub fn upstream_git_config(
    debian_branch: &str,
    tag_format: &str,
    upstream_branch: Option<&str>,
) -> String {
    let upstream = upstream_branch
        .map(|b| format!("upstream-branch = {b}\n"))
        .unwrap_or_default();
    format!(
        "[DEFAULT]\ndebian-branch = {debian_branch}\n{upstream}upstream-tag = {tag_format}\n\
         pristine-tar = True\npristine-tar-commit = True\n"
    )
}

/// The texts of the config files gbp reads in `repo`, in order; with
/// `on`, those the work tree tracks as `on` has them. `repo_only`
/// leaves out the files outside the repository, and `GBP_CONF_FILES`.
fn texts(repo: &Path, on: Option<&str>, repo_only: bool) -> Vec<String> {
    let listed = std::env::var("GBP_CONF_FILES").unwrap_or_default();
    if listed.is_empty() || repo_only {
        let ours = |name: &&str| !repo_only || name.starts_with("%(");
        return texts_of(CONFIG_FILES.into_iter().filter(ours), repo, on);
    }
    texts_of(listed.split(':'), repo, on)
}

/// [`texts`] for a given list of names, as gbp writes them.
fn texts_of<'a>(
    names: impl IntoIterator<Item = &'a str>,
    repo: &Path,
    on: Option<&str>,
) -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    names
        .into_iter()
        .filter_map(|name| {
            if let Some(rest) = name.strip_prefix("%(git_dir)s/") {
                return std::fs::read_to_string(git::git_dir(repo)?.join(rest)).ok();
            }
            let in_tree = name.strip_prefix("%(top_dir)s/").or_else(|| {
                // As gbp opens it: relative to where it runs.
                (!name.starts_with(['/', '~'])).then_some(name)
            });
            match in_tree {
                Some(rest) => tree_file(repo, on, rest),
                None => {
                    let path = match name.strip_prefix("~/") {
                        Some(rest) => Path::new(&home).join(rest),
                        None => PathBuf::from(name),
                    };
                    std::fs::read_to_string(path).ok()
                }
            }
        })
        .collect()
}

/// The text of `path` in the work tree or, with `on`, as checking that
/// branch out would leave it: the branch's, or the work tree's when it
/// is there untracked.
fn tree_file(repo: &Path, on: Option<&str>, path: &str) -> Option<String> {
    if let Some(branch) = on {
        let committed = git::show_file(repo, branch, path);
        if committed.is_some() || git::show_file(repo, "HEAD", path).is_some() {
            return committed;
        }
    }
    std::fs::read_to_string(repo.join(path)).ok()
}

/// The settings `command` gets from config file texts, in the order gbp
/// reads them. The files are merged section by section, so a command's
/// section in any file wins over `[DEFAULT]` in all of them. gbp also
/// still takes the sections' older names, `[gbp-<command>]` and
/// `[git-<command>]`, each read with `[DEFAULT]` under it, before
/// `[<command>]`.
fn settings(texts: &[String], command: &str) -> GbpConfig {
    let mut sections = Sections::new();
    for text in texts {
        read_sections(text, &mut sections);
    }
    let default = sections.remove("DEFAULT").unwrap_or_default();
    let mut values = default.clone();
    for prefix in ["gbp", "git"] {
        if let Some(old) = sections.remove(&format!("{prefix}-{command}")) {
            values.extend(default.clone());
            values.extend(old);
        }
    }
    values.extend(sections.remove(command).unwrap_or_default());
    let truthy = |key: &str| values.get(key).map(|v| is_truthy(v));
    let value = |key: &str| values.get(key).cloned();
    GbpConfig {
        compression: value("compression"),
        debian_branch: value("debian-branch"),
        debian_tag: value("debian-tag"),
        upstream_branch: value("upstream-branch"),
        upstream_tag: value("upstream-tag"),
        pristine_tar: truthy("pristine-tar"),
        sign_tags: truthy("sign-tags"),
        upstream_vcs_tag: value("upstream-vcs-tag"),
    }
}

/// Config sections by name, each with its keys (in lower case) and
/// values.
type Sections = BTreeMap<String, BTreeMap<String, String>>;

/// Add a config file's text to `sections`, the way Python's
/// ConfigParser reads it: `key = value` or `key: value`, whole-line `#`
/// and `;` comments, and lines indented deeper than their key
/// continuing its value. Keys before any section, which gbp refuses,
/// go to `[DEFAULT]`.
fn read_sections(text: &str, sections: &mut Sections) {
    let mut section = "DEFAULT".to_string();
    // The last key read, and how far it was indented.
    let mut last: Option<(String, usize)> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        let keys = sections.entry(section.clone()).or_default();
        if let Some((key, depth)) = &last
            && indent > *depth
        {
            if let Some(value) = keys.get_mut(key) {
                value.push('\n');
                value.push_str(line);
            }
            continue;
        }
        // Up to the last `]`: what follows it, such as a comment, is
        // ignored.
        if let Some((name, _)) = line.strip_prefix('[').and_then(|s| s.rsplit_once(']')) {
            section = name.to_string();
            last = None;
            continue;
        }
        if let Some((key, value)) = line.split_once(['=', ':']) {
            let key = key.trim().to_lowercase();
            keys.insert(key.clone(), value.trim().to_string());
            last = Some((key, indent));
        }
    }
}

/// gbp's booleans, `True` and `1` in any case, with an optional ` #`
/// comment after, and ConfigParser's `yes` and `on`, which gbp refuses.
fn is_truthy(val: &str) -> bool {
    let val = val.split_once(" #").map_or(val, |(v, _)| v).trim();
    matches!(
        val.to_ascii_lowercase().as_str(),
        "1" | "yes" | "true" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings `command` gets from files' texts, in gbp's order.
    fn merged(texts: &[&str], command: &str) -> GbpConfig {
        let texts: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
        settings(&texts, command)
    }

    /// The `upstream-tag` of [`merged`].
    fn upstream_tag(texts: &[&str], command: &str) -> Option<String> {
        merged(texts, command).upstream_tag
    }

    #[test]
    fn upstream_vcs_tag_is_read_from_import_origs_section_over_default() {
        // distribution-gpg-keys' debian/gbp.conf (2026-12-23).
        let text = "[DEFAULT]\nsign-tags = True\npristine-tar = True\n\
                    debian-branch = debian/latest\nupstream-branch = upstream\n\n\
                    [import-orig]\nupstream-vcs-tag = distribution-gpg-keys-%(version)s-1\n\n\
                    [dch]\ngit-log = --first-parent\n";
        let cfg = merged(&[text], "import-orig");
        assert_eq!(
            cfg.upstream_vcs_tag_format(),
            Some("distribution-gpg-keys-%(version)s-1")
        );
        assert_eq!(cfg.debian_branch.as_deref(), Some("debian/latest"));
        assert_eq!(cfg.sign_tags, Some(true));
        assert_eq!(merged(&[text], "tag").upstream_vcs_tag, None);
        // Set to nothing in [import-orig]: off, even over another file.
        let home = "[DEFAULT]\nupstream-vcs-tag = v%(version)s\n";
        let off = "[import-orig]\nupstream-vcs-tag =\n";
        assert_eq!(
            merged(&[home, off], "import-orig").upstream_vcs_tag_format(),
            None
        );
        assert_eq!(
            merged(&[home], "import-orig").upstream_vcs_tag_format(),
            Some("v%(version)s")
        );
    }

    #[test]
    fn files_and_sections_merge_as_gbp_merges_them() {
        // What gbp 0.9.43's GbpOptionParserDebian answers for each.
        let (a, b) = (Some("a".to_string()), Some("b".to_string()));
        // A later file wins.
        let default_a = "[DEFAULT]\nupstream-tag = a\n";
        let default_b = "[DEFAULT]\nupstream-tag = b\n";
        assert_eq!(upstream_tag(&[default_a, default_b], "tag"), b);
        // The command's section wins over a later file's [DEFAULT], and
        // means nothing to another command.
        let tag_a = "[tag]\nupstream-tag = a\n";
        assert_eq!(upstream_tag(&[tag_a, default_b], "tag"), a);
        assert_eq!(upstream_tag(&[tag_a, default_b], "push"), b);
        assert_eq!(upstream_tag(&[tag_a], "push"), None);
        // The older names: [git-…] over [gbp-…], and the current name
        // over both, wherever they are.
        let old = "[git-tag]\nupstream-tag = b\n[gbp-tag]\nupstream-tag = x\n";
        assert_eq!(upstream_tag(&[old], "tag"), b);
        assert_eq!(upstream_tag(&[tag_a, old], "tag"), a);
        // [git-…] is read with [DEFAULT] under it, over [gbp-…].
        let reset = "[gbp-tag]\nupstream-tag = x\n[git-tag]\nsign-tags = True\n";
        assert_eq!(upstream_tag(&[default_a, reset], "tag"), a);
        assert_eq!(upstream_tag(&[reset], "tag"), Some("x".to_string()));
    }

    #[test]
    fn a_file_is_read_as_configparser_reads_it() {
        let read = |text: &str| upstream_tag(&[text], "tag").unwrap_or_default();
        assert_eq!(read("[DEFAULT]\nupstream-tag: c\n"), "c");
        assert_eq!(read("[DEFAULT]\nUpstream-Tag=c\n"), "c");
        assert_eq!(read("[default]\nupstream-tag=c\n"), "");
        // Kept as they are: quotes and what looks like a comment.
        assert_eq!(read("[DEFAULT]\nupstream-tag = 'q'\n"), "'q'");
        assert_eq!(read("[DEFAULT]\nupstream-tag=c # x\n"), "c # x");
        // A header may have a comment after it.
        let commented = "[DEFAULT]\nupstream-tag=a\n[tag] # x\nupstream-tag=c\n";
        assert_eq!(read(commented), "c");
        assert_eq!(upstream_tag(&[commented], "push"), Some("a".to_string()));
        // A deeper line continues the value, whatever it looks like.
        assert_eq!(read("[DEFAULT]\nupstream-tag=c\n  d\n"), "c\nd");
        let list = "[DEFAULT]\nupstream-tag = c\nfilter = [\n  'a',\n  upstream-tag = x\n  ]\n";
        assert_eq!(read(list), "c");
        // The key indented itself, and no value continuing a section.
        assert_eq!(
            read("[DEFAULT]\n  upstream-tag = c\n  debian-tag = d\n"),
            "c"
        );
        assert!(is_truthy("True # sign them"));
        assert!(!is_truthy("False"));
    }

    #[test]
    fn every_file_in_the_repository_is_read_in_gbps_order() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(p)
                .status();
            assert!(ok.unwrap().success());
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@x"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::create_dir_all(p.join("debian")).unwrap();
        let tag = |cfg: GbpConfig| cfg.upstream_tag.unwrap_or_default();
        for (file, value) in [
            (".gbp.conf", "top"),
            ("debian/gbp.conf", "debian"),
            (".git/gbp.conf", "git"),
        ] {
            std::fs::write(p.join(file), format!("[DEFAULT]\nupstream-tag = {value}\n")).unwrap();
            assert_eq!(tag(read(p, "tag")), value);
            assert_eq!(tag(read_repo(p, "tag")), value);
        }
        // Files listed otherwise, as in GBP_CONF_FILES: relative to the
        // repository, or in full.
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), "[DEFAULT]\nupstream-tag = out\n").unwrap();
        let of = |names: &[&str]| {
            let texts = texts_of(names.iter().copied(), p, None);
            tag(settings(&texts, "tag"))
        };
        let full = outside.path().to_str().unwrap();
        assert_eq!(of(&["debian/gbp.conf", full]), "out");
        assert_eq!(of(&[full, "debian/gbp.conf"]), "debian");
        assert_eq!(of(&["missing"]), "");
        std::fs::remove_file(p.join(".git/gbp.conf")).unwrap();
        // Another branch's debian/gbp.conf, not the one checked out; the
        // untracked .gbp.conf stays whichever branch is.
        git(&["add", "debian"]);
        git(&["commit", "-qm", "main"]);
        git(&["switch", "-q", "-c", "other"]);
        std::fs::write(p.join("debian/gbp.conf"), "[tag]\nupstream-tag = other\n").unwrap();
        git(&["commit", "-qam", "other"]);
        git(&["switch", "-q", "-c", "none"]);
        git(&["rm", "-q", "debian/gbp.conf"]);
        git(&["commit", "-qm", "none"]);
        git(&["switch", "-q", "main"]);
        assert_eq!(tag(read_on(p, "other", "tag")), "other");
        assert_eq!(tag(read_on(p, "other", "push")), "top");
        assert_eq!(tag(read_on(p, "none", "tag")), "top");
        assert_eq!(tag(read(p, "tag")), "debian");
    }

    /// [`read`] against the installed gbp's own answers. After a gbp
    /// release that touches `gbp/config.py`, run
    /// `cargo test -p dbranch --lib gbp_config_agrees -- --ignored`.
    #[test]
    #[ignore = "needs git-buildpackage"]
    fn gbp_config_agrees() {
        // Four at a time: gbp takes a while to start.
        std::thread::scope(|s| {
            for part in 0..4 {
                s.spawn(move || compare_with_gbp(part));
            }
        });
    }

    /// Every fourth of [`gbp_config_agrees`]'s cases, from `part`.
    fn compare_with_gbp(part: usize) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let run = |argv: &[&str]| {
            let out = std::process::Command::new(argv[0])
                .args(&argv[1..])
                .current_dir(p)
                .output()
                .unwrap();
            assert!(out.status.success(), "{argv:?}: {out:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            text.strip_suffix('\n').unwrap_or(&text).to_string()
        };
        run(&["git", "init", "-q"]);
        std::fs::create_dir_all(p.join("debian")).unwrap();
        let files = [".gbp.conf", "debian/gbp.conf", ".git/gbp.conf"];
        let texts = [
            "",
            "[DEFAULT]\nupstream-tag = a/%(version)s\nupstream-branch: main\n",
            "[tag] # x\nupstream-tag = b/%(version)s\n[push]\nUpstream-Tag = p/%(version)s\n",
            "[git-tag]\nupstream-branch = old\n[gbp-tag]\nupstream-tag = older\n",
            "[DEFAULT]\n# x\nfilter = [\n  'a',\n  ]\nupstream-tag = 'q' # c\n\
             [default]\nupstream-branch = no\n[push]\nupstream-branch =\n",
        ];
        for i in (part..texts.len().pow(3)).step_by(4) {
            let picked = [i % 5, i / 5 % 5, i / 25];
            // Each pair of files, and each one alone.
            if picked.iter().all(|n| *n != 0) {
                continue;
            }
            for (file, n) in files.iter().zip(picked) {
                std::fs::write(p.join(file), texts[n]).unwrap();
            }
            for command in ["tag", "push"] {
                let cfg = read(p, command);
                for (key, ours) in [
                    ("upstream-tag", cfg.upstream_tag_format()),
                    ("upstream-branch", cfg.upstream_branch_name()),
                ] {
                    let gbps = run(&["gbp", "config", &format!("{command}.{key}")]);
                    assert_eq!(ours, gbps, "{command}.{key} with texts {picked:?}");
                }
            }
        }
    }

    #[test]
    fn version_to_tag_matches_gbps_doctests() {
        // gbp/deb/git.py and gbp/pkg/pkgpolicy.py, 0.9.43.
        assert_eq!(
            version_to_tag("debian/%(version)s", "0:0~0"),
            "debian/0%0_0"
        );
        assert_eq!(
            version_to_tag("libfoo-%(hversion)s", "1.8.1"),
            "libfoo-1-8-1"
        );
        assert_eq!(version_to_tag("v%(version%.%_)s", "1.2.3"), "v1_2_3");
        assert_eq!(version_to_tag(r"%(version%-%\%)s", "0-1.2.3"), "0%1.2.3");
        assert_eq!(sanitize_version("0.0.0"), "0.0.0");
        assert_eq!(sanitize_version("0.0~0"), "0.0_0");
        assert_eq!(sanitize_version("0:0.0"), "0%0.0");
        assert_eq!(sanitize_version("0%0~0"), "0%0_0");
        assert_eq!(sanitize_version("0....0"), "0.#.#.#.0");
        assert_eq!(sanitize_version("0.lock"), "0.#lock");
    }

    #[test]
    fn version_to_tag_handles_the_formats_in_use() {
        assert_eq!(
            version_to_tag("debian/%(version)s", "1.25-1.1"),
            "debian/1.25-1.1"
        );
        assert_eq!(version_to_tag("%(version)s", "0.4.0"), "0.4.0");
        assert_eq!(version_to_tag("v%(version)s", "1.0~rc1"), "v1.0_rc1");
        assert_eq!(
            version_to_tag("ubuntu/%(version)s", "1.0-1~ppa1"),
            "ubuntu/1.0-1_ppa1"
        );
        assert_eq!(version_to_tag("100%% %(version)s", "1"), "100% 1");
        // Only the last character of a longer replacement, as in gbp.
        assert_eq!(version_to_tag("v%(version%.%xy)s", "1.2"), "v1y2");
        // Not a mangle: left for the plain substitution.
        assert_eq!(version_to_tag("%(version%.%)s", "1.2"), "%(version%.%)s");
    }

    #[test]
    fn the_tag_and_branch_keys_fall_back_to_gbps_defaults() {
        let cfg = GbpConfig::default();
        assert_eq!(cfg.debian_tag_format(), "debian/%(version)s");
        assert_eq!(cfg.upstream_tag_format(), "upstream/%(version)s");
        assert_eq!(cfg.upstream_branch_name(), "upstream");
        let cfg =
            parse("[DEFAULT]\ndebian-tag = ubuntu/%(version)s\nupstream-tag = v%(version)s\n");
        assert_eq!(cfg.debian_tag_format(), "ubuntu/%(version)s");
        assert_eq!(cfg.upstream_tag_format(), "v%(version)s");
    }

    #[test]
    fn parse_reads_default_section_keys() {
        // The shape of a real ~/.gbp.conf.
        let cfg = parse(
            "\
[DEFAULT]
# debian-branch = main
debian-branch = debian/unstable
upstream-branch = upstream/latest
pristine-tar = True
[buildpackage]
[import-orig]
",
        );
        assert_eq!(cfg.debian_branch.as_deref(), Some("debian/unstable"));
        assert_eq!(cfg.upstream_branch.as_deref(), Some("upstream/latest"));
        assert_eq!(cfg.pristine_tar, Some(true));
    }

    #[test]
    fn parse_handles_a_repo_gbp_conf() {
        // damo's per-branch debian/gbp.conf (debian-branch is the
        // branch itself — not a usable merge source).
        let cfg = parse(
            "\
pristine-tar = True
debian-branch = noble
upstream-branch = upstream
",
        );
        assert_eq!(cfg.debian_branch.as_deref(), Some("noble"));
        assert_eq!(cfg.upstream_branch.as_deref(), Some("upstream"));
        assert_eq!(cfg.pristine_tar, Some(true));
    }

    #[test]
    fn parse_ignores_non_default_sections() {
        let cfg = parse("[buildpackage]\nupstream-branch = wrong\n");
        assert_eq!(cfg.upstream_branch, None);
    }

    #[test]
    fn set_key_rewrites_in_place() {
        let text = "[DEFAULT]\npristine-tar = True\ndebian-branch = debian/unstable\nupstream-branch = upstream\n";
        let out = set_key(text, "debian-branch", "ubuntu/questing", None);
        assert_eq!(
            out,
            "[DEFAULT]\npristine-tar = True\ndebian-branch = ubuntu/questing\nupstream-branch = upstream\n"
        );
        // Idempotent.
        assert_eq!(set_key(&out, "debian-branch", "ubuntu/questing", None), out);
        // Comments are not mistaken for the key.
        assert_eq!(
            parse(&out).debian_branch.as_deref(),
            Some("ubuntu/questing")
        );
    }

    #[test]
    fn set_key_inserts_after_anchor() {
        // debian-tag lands right under debian-branch, not at the end.
        let text = "[DEFAULT]\npristine-tar = True\ndebian-branch = ubuntu/questing\nupstream-branch = upstream\n";
        let out = set_key(
            text,
            "debian-tag",
            "ubuntu/%(version)s",
            Some("debian-branch"),
        );
        assert_eq!(
            out,
            "[DEFAULT]\npristine-tar = True\ndebian-branch = ubuntu/questing\ndebian-tag = ubuntu/%(version)s\nupstream-branch = upstream\n"
        );
        // Idempotent (already present → rewritten in place, not added).
        assert_eq!(
            set_key(
                &out,
                "debian-tag",
                "ubuntu/%(version)s",
                Some("debian-branch")
            ),
            out
        );
    }

    #[test]
    fn new_config_is_minimal_and_parses_back() {
        let text = new_config("ubuntu/resolute", Some("ubuntu/%(version)s"));
        assert_eq!(
            text,
            "[DEFAULT]\ndebian-branch = ubuntu/resolute\ndebian-tag = ubuntu/%(version)s\n"
        );
        let cfg = parse(&text);
        assert_eq!(cfg.debian_branch.as_deref(), Some("ubuntu/resolute"));
        // Plumbing keys are intentionally left to gbp's defaults.
        assert_eq!(cfg.upstream_branch, None);
        assert_eq!(cfg.pristine_tar, None);
    }

    #[test]
    fn upstream_git_config_names_upstreams_mainline() {
        // gbp's default upstream-branch is a branch called `upstream`,
        // which this layout never creates; without the key `gbp push`
        // dies on refs/heads/upstream.
        let text = upstream_git_config("debian/latest", "%(version)s", Some("main"));
        let cfg = parse(&text);
        assert_eq!(cfg.upstream_branch.as_deref(), Some("main"));
        assert_eq!(cfg.debian_branch.as_deref(), Some("debian/latest"));
        assert_eq!(cfg.upstream_tag.as_deref(), Some("%(version)s"));

        // master is as common as main, so the name is read, not assumed.
        let text = upstream_git_config("debian/latest", "v%(version)s", Some("master"));
        assert_eq!(parse(&text).upstream_branch.as_deref(), Some("master"));
    }

    #[test]
    fn upstream_git_config_omits_an_unknown_mainline() {
        // A remote with no recorded HEAD: say nothing rather than guess,
        // so gbp's own default stands and the gap is visible.
        let text = upstream_git_config("debian/latest", "%(version)s", None);
        assert!(!text.contains("upstream-branch"));
        assert_eq!(parse(&text).upstream_branch, None);
    }

    #[test]
    fn new_config_without_tag_sets_branch_only() {
        // A backports branch keeps gbp's default debian/%(version)s tag.
        let text = new_config("debian/trixie-backports", None);
        assert_eq!(text, "[DEFAULT]\ndebian-branch = debian/trixie-backports\n");
        assert!(!text.contains("debian-tag"));
    }

    #[test]
    fn set_key_appends_when_anchor_absent() {
        // No anchor present → fall back to appending at the end.
        let out = set_key(
            "pristine-tar = True\n",
            "debian-tag",
            "ubuntu/%(version)s",
            Some("debian-branch"),
        );
        assert_eq!(
            out,
            "pristine-tar = True\ndebian-tag = ubuntu/%(version)s\n"
        );
    }
}
