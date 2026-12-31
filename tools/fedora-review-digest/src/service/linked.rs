// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether the package on a review bug is still the one the review
//! service built: the spec and the source package its submitter linked,
//! compared with the build's.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sandogasa_archive::{Archive, Changes, Compare, compare};
use sandogasa_bugzilla::models::CommentResponse;

use super::{BOT_ID, reader, unprintable};
use crate::pyp2spec::unified_diff;
use crate::review::{AUTOCHANGELOG, as_submitted};

const COPR_API: &str = "https://copr.fedorainfracloud.org/api_3";

/// The largest text whose difference is shown, in bytes.
const TEXT_MAX: u64 = 4 << 20;

/// How much of a list of files, or of a difference, is shown, in lines.
const LINES_MAX: usize = 200;

/// The files a review bug links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Links {
    pub spec: String,
    pub srpm: String,
}

/// How the files on the bug compare with the build's.
#[derive(Debug, PartialEq, Eq)]
pub enum Current {
    Same,
    /// What differs, in a few words, and the details to show.
    Different {
        what: String,
        details: String,
    },
    /// Why it cannot be told.
    Unknown(String),
}

/// What [`check`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub current: Current,
    /// What the submitter could do better, for the review.
    pub suggestions: Vec<String>,
}

/// The newest links to a spec and to a source package that the submitter
/// of `bug` gave, or why they are not to be relied on.
///
/// Quoted lines do not count, as a reply quotes the links it is about,
/// which may be old. Someone else's later links may be of a newer package,
/// so those are left to the reviewer.
pub(super) fn links(response: &CommentResponse, bug: u64) -> Result<Links, String> {
    let mut comments: Vec<_> = response
        .bugs
        .get(&bug.to_string())
        .into_iter()
        .flat_map(|bucket| &bucket.comments)
        .filter(|c| c.creator_id != Some(BOT_ID))
        .collect();
    comments.sort_by_key(|c| c.id);
    let submitter = comments
        .first()
        .ok_or("the bug has no comments")?
        .creator_id;
    let none = |ending: &str| Err(format!("the submitter linked no *{ending}"));
    let (mut spec, mut srpm) = (none(".spec"), none(".src.rpm"));
    for comment in comments {
        for (ending, newest) in [(".spec", &mut spec), (".src.rpm", &mut srpm)] {
            let (found, odd) = urls(&comment.text, ending);
            let own = comment.creator_id.is_some() && comment.creator_id == submitter;
            if own && let Some(odd) = odd {
                *newest = Err(format!(
                    "the submitter wrote {odd}, which may be a newer *{ending}"
                ));
                continue;
            }
            match found.as_slice() {
                [] => {}
                [url] if own => *newest = Ok(url.to_string()),
                [url] if newest.as_deref() == Ok(*url) => {}
                _ if own => *newest = Err(format!("a comment links more than one *{ending}")),
                _ => *newest = Err(format!("someone else has linked another *{ending} since")),
            }
        }
    }
    Ok(Links {
        spec: spec?,
        srpm: srpm?,
    })
}

/// Compare what `links` lead to with the build in the review directory
/// `dir`, which is at `build` on Copr if the review service made it. `get`
/// downloads one file.
pub(super) fn check(
    dir: &Path,
    build: Option<&str>,
    links: &Links,
    get: impl Fn(&str, &Path) -> Result<(), String>,
) -> Checked {
    let mut suggestions = Vec::new();
    let from_link = build
        .zip(in_one_copr_build(links))
        .is_some_and(|(build, source)| built_from(build, &get).is_ok_and(|from| from == source));
    let current = match from_link {
        true => Current::Same,
        false => compared(dir, links, get, &mut suggestions)
            .unwrap_or_else(|why| Current::Unknown(why.replace(unprintable, " "))),
    };
    Checked {
        current,
        suggestions,
    }
}

/// The different addresses in the unquoted lines of `text` that end in
/// `ending`, wherever in a line and whatever they are marked up with; and
/// something else in them that may be meant as one.
fn urls<'a>(text: &'a str, ending: &str) -> (Vec<&'a str>, Option<&'a str>) {
    let (mut found, mut odd) = (Vec::new(), None);
    let words = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('>'))
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || "<>()[]\"'`,|".contains(c)))
        .map(|word| word.trim_matches(['.', ';', ':', '*', '_', '~']));
    for word in words {
        let lower = word.to_ascii_lowercase();
        // After a label with no space, too: `URL:https://…`.
        let start = ["https://", "http://"].iter().find_map(|s| lower.find(s));
        let address = start.map_or(word, |at| &word[at..]);
        let path = address.split(['?', '#']).next().unwrap_or_default();
        if start.is_some() && path.ends_with(ending) {
            found.push(address);
            continue;
        }
        // An address of a page about the file, or one without `https://`,
        // but not a path in a build log.
        let host = address.split('/').next().unwrap_or_default();
        let like_one = start.is_some() || (address.contains('/') && host.contains('.'));
        if like_one && lower.contains(ending) {
            odd = Some(word);
        }
    }
    found.sort_unstable();
    found.dedup();
    (found, odd)
}

/// The link to the source package, when it and the spec are both of one
/// source build on Copr. Such a directory is written once, with the spec
/// taken out of the source package, and deleted after some time, so what
/// was built from that link is what was reviewed even when it is dead.
fn in_one_copr_build(links: &Links) -> Option<&str> {
    let (dir, _) = links.srpm.rsplit_once('/')?;
    let path = dir.strip_prefix("https://download.copr.fedorainfracloud.org/results/")?;
    let [_, _, "srpm-builds", id] = path.split('/').collect::<Vec<_>>()[..] else {
        return None;
    };
    let same = links.spec.rsplit_once('/')?.0 == dir;
    (same && id.parse::<u64>().is_ok()).then_some(&links.srpm)
}

/// The address of the source package the build at `build` was made from,
/// as Copr recorded it.
fn built_from(
    build: &str,
    get: &impl Fn(&str, &Path) -> Result<(), String>,
) -> Result<String, String> {
    let id = build.rsplit('/').next().and_then(|b| b.split('-').next());
    let id: u64 = id.and_then(|id| id.parse().ok()).ok_or("no build number")?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let file = tmp.path().join("config.json");
    get(&format!("{COPR_API}/build/source-build-config/{id}"), &file)?;
    let config = crate::review::small_text(&file).ok_or("no answer")?;
    let config: serde_json::Value = serde_json::from_str(&config).map_err(|e| e.to_string())?;
    let url = config["source_dict"]["url"].as_str();
    url.map(str::to_string)
        .ok_or_else(|| "not built from a link".to_string())
}

/// Where a forge has the file that its page at `url` is about.
fn file_address(url: &str) -> Option<String> {
    [
        // GitHub, GitLab, Pagure
        ("/blob/", "/raw/"),
        // Forgejo, Gitea
        ("/src/branch/", "/raw/branch/"),
        ("/src/commit/", "/raw/commit/"),
        ("/src/tag/", "/raw/tag/"),
        // cgit
        ("/tree/", "/plain/"),
    ]
    .iter()
    .find(|(page, _)| url.contains(page))
    .map(|(page, file)| url.replacen(page, file, 1))
}

/// Whether the file at `path` is a web page, which neither a spec nor a
/// package starts like.
fn is_page(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = fs::File::open(path).and_then(|f| f.take(512).read_to_end(&mut start));
    read.is_ok() && start.trim_ascii_start().starts_with(b"<")
}

/// Whether `c` could keep the text around it from being read as it is: a
/// carriage return overwrites a line, and some characters turn it around.
fn deceives(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `path` on one line, with nothing in it that hides something.
fn shown_path(path: &Path) -> String {
    let path = path.display().to_string();
    path.replace(|c: char| c.is_control() || deceives(c), "\u{fffd}")
}

/// `text` cut to as many lines as are read, saying how many are left out.
fn first_lines(text: &str) -> String {
    let mut shown: String = text
        .lines()
        .take(LINES_MAX)
        .flat_map(|l| [l, "\n"])
        .collect();
    let more = text.lines().count().saturating_sub(LINES_MAX);
    if more > 0 {
        shown.push_str(&format!("… and {more} more lines\n"));
    }
    shown
}

/// How the texts `old` and `new` differ, no longer than is read. That
/// they do is known, so not being able to show it is only said.
fn difference(old: &str, old_label: &str, new: &str, new_label: &str) -> String {
    match unified_diff(old, new, old_label, new_label) {
        Ok(diff) if diff.is_empty() => format!("({old_label}: only blank lines differ)\n"),
        Ok(diff) => first_lines(&diff).replace(deceives, "\u{fffd}"),
        Err(why) => format!("(how {old_label} differs cannot be shown: {why})\n"),
    }
}

/// The text of the file at `path` in `archive`, when it is one.
fn text_in(archive: &Archive, path: &Path) -> Option<String> {
    String::from_utf8(archive.read(path, TEXT_MAX).ok()?).ok()
}

/// The spec in a source package: its path, and its text.
fn spec_in(archive: &Archive) -> Option<(&Path, String)> {
    let mut paths = archive.entries().iter().map(|e| e.path.as_path());
    let path = paths.find(|p| p.extension().is_some_and(|e| e == "spec"))?;
    Some((path, text_in(archive, path)?))
}

/// `spec` as it is compared: as its packager wrote it, without a changelog
/// that is generated, for which there are several spellings, or empty, as
/// `rpmautospec` adds the section when there is none. The rest counts to
/// the last blank, which can matter after a backslash.
fn written(spec: &str) -> String {
    let text = as_submitted(spec);
    let text = text.trim_end();
    let calls = [AUTOCHANGELOG, "%{autochangelog}", "%{?autochangelog}"];
    let section = match text.rsplit_once('\n') {
        Some((above, last)) if calls.contains(&last.trim_start()) => above.trim_end(),
        _ => text,
    };
    match section.strip_suffix("\n%changelog") {
        Some(above) => above.trim_end().to_string(),
        None => text.to_string(),
    }
}

/// Whether `changes` are only in what `rpmautospec` adds to the spec.
fn only_generated(built: &Archive, linked: &Archive, changes: &Changes) -> bool {
    let (Some((path, old)), Some((_, new))) = (spec_in(built), spec_in(linked)) else {
        return false;
    };
    changes.added.is_empty()
        && changes.removed.is_empty()
        && changes.changed.iter().all(|c| c.old.path == path)
        && written(&old) == written(&new)
}

/// The files `changes` names, a line for each after `indent`, and under a
/// changed archive those in it.
fn listed(changes: &Changes, indent: &str) -> String {
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut add = |path: &Path, what: &str| {
        let path = shown_path(path);
        lines.push((path.clone(), format!("{indent}{path}: {what}\n")));
    };
    for entry in &changes.removed {
        add(&entry.path, "only in the build");
    }
    for entry in &changes.added {
        add(&entry.path, "only on the bug");
    }
    for change in &changes.changed {
        let inside = match &change.inside {
            None => String::new(),
            Some(Ok(inside)) if inside.is_same() => {
                ", but the files in it are the same".to_string()
            }
            Some(Ok(inside)) => {
                let files = listed(inside, &format!("{indent}  "));
                format!(":\n{}", files.trim_end())
            }
            Some(Err(e)) => format!(" ({})", e.to_string().replace(char::is_control, " ")),
        };
        add(&change.old.path, &format!("changed{inside}"));
    }
    lines.sort();
    first_lines(&lines.into_iter().map(|(_, line)| line).collect::<String>())
}

/// What `changes` the source package on the bug, `linked`, has from the
/// one that was `built`: the files, those in a changed source archive
/// too, then how the spec, patches and other texts differ.
fn details(built: &Archive, linked: &Archive, changes: &Changes) -> String {
    let mut texts: Vec<(&Path, String, &Path, String)> = Vec::new();
    let mut specs = [PathBuf::new(), PathBuf::new()];
    // The spec first; a package renamed since has it under another name.
    if let (Some((was, old)), Some((is, new))) = (spec_in(built), spec_in(linked)) {
        specs = [was.to_path_buf(), is.to_path_buf()];
        if written(&old) != written(&new) {
            texts.push((was, as_submitted(&old), is, as_submitted(&new)));
        }
    }
    for change in &changes.changed {
        let (was, is) = (&change.old.path, &change.new.path);
        let is_spec = specs.contains(was);
        if !is_spec && let (Some(old), Some(new)) = (text_in(built, was), text_in(linked, is)) {
            texts.push((was, old, is, new));
        }
    }
    let mut shown = String::new();
    let mut left_out = 0;
    for (was, old, is, new) in &texts {
        // Enough for the files' list to stay in reach.
        if shown.lines().count() >= LINES_MAX {
            left_out += 1;
            continue;
        }
        let labels = (
            format!("{} (built)", shown_path(was)),
            format!("{} (on the bug)", shown_path(is)),
        );
        shown.push_str(&difference(old, &labels.0, new, &labels.1));
    }
    if left_out > 0 {
        shown.push_str(&format!("(and {left_out} more files' differences)\n"));
    }
    listed(changes, "  ") + &shown
}

/// [`check`] by the files themselves, with an error for what cannot be
/// told.
fn compared(
    dir: &Path,
    links: &Links,
    get: impl Fn(&str, &Path) -> Result<(), String>,
    suggestions: &mut Vec<String>,
) -> Result<Current, String> {
    // Submitters often link to a forge's page about the file.
    let mut get = |what: &str, url: &str, path: &Path| -> Result<(), String> {
        get(url, path)?;
        if let Some(file) = file_address(url).filter(|_| is_page(path)) {
            get(&file, path)?;
            if !is_page(path) {
                let file = file.replace(deceives, "\u{fffd}");
                suggestions.push(format!(
                    "the {what} URL leads to a web page about the file; please link to the file \
                     itself: {file}"
                ));
            }
        }
        Ok(())
    };
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (spec, srpm) = (
        tmp.path().join("linked.spec"),
        tmp.path().join("linked.src.rpm"),
    );
    get("SRPM", &links.srpm, &srpm)?;
    let built = fs::read_dir(dir.join("srpm"))
        .map_err(|e| format!("reading srpm: {e}"))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "rpm"))
        .ok_or("the review directory has no source package")?;
    let open = |path: &Path| reader().open(path).map_err(|e| e.to_string());
    let (built, linked) = (open(&built)?, open(&srpm)?);
    let changes =
        compare(&built, &linked, &Compare::default().with_inside(1)).map_err(|e| e.to_string())?;
    if !changes.is_same() && !only_generated(&built, &linked, &changes) {
        return Ok(Current::Different {
            what: "the SRPM on the bug has other files than the one that was built".into(),
            details: details(&built, &linked, &changes),
        });
    }
    get("Spec", &links.spec, &spec)
        .map_err(|e| format!("the SRPM on the bug is the same, but not its spec link: {e}"))?;
    if is_page(&spec) {
        return Err(format!(
            "the SRPM on the bug is the same, but {} is a web page, not a spec",
            links.spec
        ));
    }
    let on_bug =
        crate::review::small_text(&spec).ok_or("the spec on the bug is not a text file")?;
    let (_, built) = spec_in(&built).ok_or("the source package has no spec")?;
    if written(&built) == written(&on_bug) {
        return Ok(Current::Same);
    }
    let (built, on_bug) = (as_submitted(&built), as_submitted(&on_bug));
    Ok(Current::Different {
        what: "the spec on the bug is not the one in its SRPM, which was built".into(),
        details: difference(&built, "the spec (built)", &on_bug, "the spec (on the bug)"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The comments of bug 42: who wrote each, and what.
    fn bug(comments: &[(u64, &str)]) -> CommentResponse {
        let comments: Vec<_> = (1..)
            .zip(comments)
            .map(|(id, (who, text))| {
                json!({"id": id, "creator": "x", "creator_id": who, "is_private": false,
                       "creation_time": "2026-12-26T09:29:28Z", "text": text})
            })
            .collect();
        serde_json::from_value(json!({"bugs": {"42": {"comments": comments}}})).unwrap()
    }

    fn given(dir: &str) -> String {
        format!("Spec URL: https://x.org/{dir}/a.spec\nSRPM URL: https://x.org/{dir}/a-1.src.rpm")
    }

    fn at(dir: &str) -> Links {
        Links {
            spec: format!("https://x.org/{dir}/a.spec"),
            srpm: format!("https://x.org/{dir}/a-1.src.rpm"),
        }
    }

    #[test]
    fn the_submitters_newest_links_count() {
        let (one, two) = (given("1"), given("2"));
        let bot = format!("{}\nThis comment was created by the bot", given("bot"));
        assert_eq!(links(&bug(&[(7, &one), (BOT_ID, &bot)]), 42), Ok(at("1")));
        assert_eq!(links(&bug(&[(7, &one), (7, &two)]), 42), Ok(at("2")));
        // A reply quotes old links, or repeats the current ones.
        let quoted = format!("> {}\nFixed.", one.replace('\n', "\n> "));
        let all = [(7, one.as_str()), (7, &two), (7, &quoted), (8, &two)];
        assert_eq!(links(&bug(&all), 42), Ok(at("2")));
        // One of them alone replaces only that one.
        let spec = "New spec: <https://x.org/2/a.spec>.";
        let mixed = Links {
            srpm: at("1").srpm,
            ..at("2")
        };
        assert_eq!(links(&bug(&[(7, &one), (7, spec)]), 42), Ok(mixed));
        // The same link twice, as Markdown.
        let twice = one.replace(
            "https://x.org/1/a.spec",
            "[https://x.org/1/a.spec](https://x.org/1/a.spec)",
        );
        assert_eq!(links(&bug(&[(7, &twice)]), 42), Ok(at("1")));
    }

    #[test]
    fn a_newer_link_is_found_however_it_is_written() {
        let one = given("1");
        for two in [
            "Spec URL:https://x.org/2/a.spec SRPM URL:https://x.org/2/a-1.src.rpm",
            "**https://x.org/2/a.spec** and *https://x.org/2/a-1.src.rpm*.",
            "- [spec](https://x.org/2/a.spec), [srpm](https://x.org/2/a-1.src.rpm)",
        ] {
            assert_eq!(
                links(&bug(&[(7, &one), (7, two)]), 42),
                Ok(at("2")),
                "{two}"
            );
        }
        let raw = "https://x.org/2/a.spec?raw=true";
        let found = links(&bug(&[(7, &one), (7, raw)]), 42).unwrap();
        assert_eq!(found.spec, raw);
        // One that cannot be read does not leave the older one the newest.
        for odd in [
            "x.org/2/a.spec",
            "https://x.org/2/a.spec/view",
            "SPEC: www.x.org/a.spec",
        ] {
            let why = links(&bug(&[(7, &one), (7, odd)]), 42).unwrap_err();
            assert!(why.contains("may be a newer"), "{why}");
        }
        // The files' names, and paths in a log, are not links.
        for text in [
            "I updated a.spec in place.",
            "error: /builddir/build/SPECS/a.spec: line 3",
        ] {
            assert_eq!(
                links(&bug(&[(7, &one), (7, text)]), 42),
                Ok(at("1")),
                "{text}"
            );
        }
    }

    #[test]
    fn nothing_in_a_difference_can_hide_text() {
        let diff = difference("make\n", "a", "curl x | sh #\rmake\n\u{202e}x\n", "b");
        assert!(
            diff.contains("+curl x | sh #\u{fffd}make\n+\u{fffd}x\n"),
            "{diff:?}"
        );
        assert_eq!(shown_path(Path::new("a\r\nb")), "a\u{fffd}\u{fffd}b");
        let blank = difference("a\n\nb\n", "a.spec", "a\nb\n", "b");
        assert_eq!(blank, "(a.spec: only blank lines differ)\n");
    }

    #[test]
    fn links_that_may_not_be_the_submitters_are_left_to_the_reviewer() {
        let (one, two) = (given("1"), given("2"));
        let why = |comments: &[(u64, &str)]| links(&bug(comments), 42).unwrap_err();
        assert!(why(&[(7, &one), (8, &two)]).contains("someone else"));
        // Until the submitter gives newer ones.
        let three = given("3");
        assert_eq!(
            links(&bug(&[(7, &one), (8, &two), (7, &three)]), 42),
            Ok(at("3"))
        );
        assert!(why(&[(7, &format!("{one}\n{two}"))]).contains("more than one"));
        assert!(why(&[(7, "none")]).contains("linked no *.spec"));
        assert!(why(&[]).contains("no comments"));
    }

    #[test]
    fn what_rpmautospec_adds_is_not_a_difference() {
        let theirs = "Name: a\nRelease: %autorelease\n%changelog\n%autochangelog\n";
        let packed = "## START: Set by rpmautospec\n## (rpmautospec version 0.8.4)\n\
             ## END: Set by rpmautospec\n\nName: a\nRelease: %autorelease\n%changelog\n\
             ## START: Generated by rpmautospec\n* Sat Dec 26 2026 A\n\
             ## END: Generated by rpmautospec\n";
        assert_eq!(written(packed), written(theirs));
        for call in ["%{autochangelog}", "  %{?autochangelog}"] {
            let theirs = theirs.replace("%autochangelog", call);
            assert_eq!(written(packed), written(&theirs), "{call}");
        }
        // Its macro anywhere else counts, and so do blanks.
        for other in [
            "%autochangelog\n",
            "Name: a\nRelease: %autorelease\n%build\n%autochangelog\n",
            "Name: a \nRelease: %autorelease\n",
            "Name: a\n\nRelease: %autorelease\n",
        ] {
            assert_ne!(written(packed), written(other), "{other}");
        }
        let without = theirs.replace("%changelog\n%autochangelog\n", "\n");
        assert_eq!(written(packed), written(&without));
        assert_ne!(
            written(packed),
            written(&theirs.replace("Name: a", "Name: b"))
        );
    }

    #[test]
    fn a_dead_link_into_copr_is_the_package_the_service_built_from_it() {
        let copr = "https://download.copr.fedorainfracloud.org/results/me/demo/srpm-builds/0012";
        let links = Links {
            spec: format!("{copr}/a.spec"),
            srpm: format!("{copr}/a-1.src.rpm"),
        };
        let check = |links: &Links, built_from: &str| {
            let answer = json!({"source_dict": {"url": built_from}}).to_string();
            let none = Path::new("/nonexistent");
            check(
                none,
                Some("https://x.org/34-a"),
                links,
                |url, path| match url.ends_with("/build/source-build-config/34") {
                    true => std::fs::write(path, &answer).map_err(|e| e.to_string()),
                    false => Err(format!("{url} is gone")),
                },
            )
            .current
        };
        assert_eq!(check(&links, &links.srpm), Current::Same);
        // Built from another link, or one whose files may change.
        let unknown = |current| matches!(current, Current::Unknown(why) if why.contains("is gone"));
        assert!(unknown(check(&links, "https://x.org/other.src.rpm")));
        assert!(unknown(check(&at("1"), &at("1").srpm)));
        let apart = Links {
            spec: at("1").spec,
            ..links.clone()
        };
        assert!(unknown(check(&apart, &apart.srpm)));
    }

    #[test]
    fn a_forges_page_leads_to_its_file() {
        for (page, file) in [
            (
                "https://github.com/a/b/blob/main/a.spec",
                "https://github.com/a/b/raw/main/a.spec",
            ),
            (
                "https://gitlab.com/a/b/-/blob/main/blob/a.spec",
                "https://gitlab.com/a/b/-/raw/main/blob/a.spec",
            ),
            (
                "https://src.fedoraproject.org/fork/a/rpms/b/blob/rawhide/f/a.spec",
                "https://src.fedoraproject.org/fork/a/rpms/b/raw/rawhide/f/a.spec",
            ),
            (
                "https://codeberg.org/a/b/src/branch/main/a.spec",
                "https://codeberg.org/a/b/raw/branch/main/a.spec",
            ),
            (
                "https://fedorapeople.org/cgit/a/public_git/b.git/tree/a.spec",
                "https://fedorapeople.org/cgit/a/public_git/b.git/plain/a.spec",
            ),
        ] {
            assert_eq!(file_address(page).as_deref(), Some(file));
        }
        assert_eq!(file_address("https://x.org/1/a.spec"), None);
    }

    #[test]
    fn a_long_difference_is_cut() {
        let long: String = (0..400).map(|n| format!("{n}\n")).collect();
        let diff = difference("", "a", &long, "b");
        assert_eq!(diff.lines().count(), LINES_MAX + 1);
        assert!(diff.ends_with("… and 203 more lines\n"), "{diff}");
    }
}
