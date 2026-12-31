// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Fedora review service's build of a package under review: found
//! from its comment on the bug, and downloaded from Copr into a review
//! directory like the one `fedora-review` makes, to be read, and
//! digested, like a local review.
//!
//! What it downloads comes from whoever asked for the review, so
//! archives are unpacked with `sandogasa_archive`, and nothing in them is
//! run.

pub mod linked;
pub mod record;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sandogasa_archive::{Error as ArchiveError, Reader};
use sandogasa_bugzilla::models::CommentResponse;

use crate::review::{
    Generator, Review, as_submitted, crate_id, detect_generator, manifest_license,
    packaged_cargo_toml, small_text,
};
use crate::secrets::BUGZILLA_URL;
use linked::{Checked, Links};
use record::Record;

const ROOT: &str = "https://download.copr.fedorainfracloud.org/results/@fedora-review/";

/// The review service's Bugzilla account. An anonymous reader gets an
/// account's name without its domain, so `fedora-review-bot` at any other
/// domain reads the same; the number is the service's alone.
const BOT_ID: u64 = 486826;

/// The largest build log read, unpacked, in bytes.
const LOG_MAX: u64 = 64 << 20;

/// The most binary packages downloaded: a bug's build has a few.
const PACKAGES_MAX: usize = 200;

/// Where in a review directory the upstream sources are unpacked.
pub const SOURCES: &str = "upstream-unpacked";

/// A build the review service reported on a bug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// Its directory on Copr, which no other build has.
    pub url: String,
    pub package: String,
    /// When the service reported it.
    pub reported: String,
}

/// What the comments on a review bug tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The build the service's newest comment reports; `None` when that
    /// build failed, as an older one is then of other files.
    pub build: Option<Build>,
    /// The package under review, or why it cannot be told.
    pub links: Result<Links, String>,
}

/// Read the comments on `bug`.
pub fn find(bug: u64) -> Result<Found, String> {
    let comments = comments(bug)?;
    let build = latest(&comments, bug)?.map(|(base, package, reported)| Build {
        url: base.to_string(),
        package: package.to_string(),
        reported,
    });
    Ok(Found {
        build,
        links: linked::links(&comments, bug),
    })
}

/// The package under review on `bug`, or why it cannot be told.
pub fn links(bug: u64) -> Result<Links, String> {
    linked::links(&comments(bug)?, bug)
}

/// What generated the spec of `build`, which decides whether there is
/// anything to digest: worth knowing before all of it is downloaded.
pub fn generator(build: &Build) -> Result<Generator, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let spec = tmp.path().join("spec");
    download(&format!("{}/{}.spec", build.url, build.package), &spec)?;
    let text = small_text(&spec).ok_or("the spec is too large")?;
    Ok(detect_generator(&text))
}

/// What the hidden directories start with that the results for `bug` are
/// moved to while a new one is made.
pub fn aside_prefix(bug: &str) -> String {
    format!(".{bug}-before-")
}

/// Where to move the result in `dir` for `bug` while a new one is made: in
/// a new directory under `reviews`, hidden, so that it isn't taken for a
/// result of the bug's. It stays when this process is interrupted.
pub fn aside(bug: &str, dir: &Path, reviews: &Path) -> Result<PathBuf, String> {
    let name = dir.file_name().ok_or("the review directory has no name")?;
    let made = tempfile::Builder::new()
        .prefix(&aside_prefix(bug))
        .tempdir_in(reviews)
        .map_err(|e| format!("making a directory in {}: {e}", reviews.display()))?
        .keep();
    // As `reviews` is given, not with the full path tempfile makes of it.
    Ok(reviews
        .join(made.file_name().unwrap_or_default())
        .join(name))
}

/// Download `build` into `<bug>-<package>` under `reviews`, laid out as
/// `fedora-review` does it, and record in it where it came from. The
/// directory is only there with everything in it. `replaces` is the
/// directory of an older build, deleted once the new one is complete and
/// is known to be one that can be digested; an error says what became of
/// it.
pub fn fetch(
    bug: u64,
    build: &Build,
    reviews: &Path,
    replaces: Option<&Path>,
) -> Result<PathBuf, String> {
    let (name, hint, probe) = sandogasa_archive::TOOL;
    sandogasa_cli::require_tools(&[(name, hint, probe)])?;
    let dir = reviews.join(format!("{bug}-{}", build.package));
    let replaced = |old: &Path| fs::canonicalize(old).ok() == fs::canonicalize(&dir).ok();
    if dir.exists() && !replaces.is_some_and(replaced) {
        return Err(format!("{} is already there", dir.display()));
    }
    let unchanged = |why: String| match replaces {
        Some(old) => format!("{why}\n{} is left as it was", old.display()),
        None => why,
    };
    eprintln!(
        "Downloading the Fedora review service's build from {}/",
        build.url
    );
    let tmp = tempfile::Builder::new()
        .prefix(&format!(".{bug}-"))
        .tempdir_in(reviews)
        .map_err(|e| format!("making a directory in {}: {e}", reviews.display()))?;
    let new = tmp.path().join("review");
    let complete = || -> Result<(), String> {
        fs::create_dir(&new).map_err(|e| e.to_string())?;
        collect(&new, &build.url, &build.package, download)?;
        unpack(&new)?;
        Record::of(build).write(&new)?;
        if replaces.is_some() && printable(&new)?.spec.generator == Generator::Unknown {
            return Err("the new build's spec is not one that can be digested".into());
        }
        Ok(())
    };
    complete().map_err(unchanged)?;
    let Some(old) = replaces else {
        return match put(&new, &dir, None, &new) {
            Ok(()) => Ok(dir),
            Err(Failure::Unchanged(why) | Failure::Stranded(why)) => Err(why),
        };
    };
    let aside = aside(&bug.to_string(), old, reviews).map_err(unchanged)?;
    let done = put(&new, &dir, replaces, &aside);
    if let Err(Failure::Stranded(why)) = done {
        return Err(format!(
            "{why}\nThe earlier build is now in {}",
            aside.display()
        ));
    }
    // Only when it is empty, as when the old build could not be deleted.
    let _ = aside.parent().map(fs::remove_dir);
    match done {
        Ok(()) => Ok(dir),
        Err(Failure::Unchanged(why) | Failure::Stranded(why)) => Err(unchanged(why)),
    }
}

/// Whether the files `links` lead to are the ones that the build in the
/// review directory `dir` was made from; `record` names it when it is the
/// review service's.
pub fn check(dir: &Path, record: Option<&Record>, links: &Links) -> Checked {
    let build = record.map(|record| record.build.as_str());
    linked::check(dir, build, links, |url, path| Ok(download(url, path)?))
}

/// Unpack the archives of the source package in the review directory `dir`
/// under [`SOURCES`], which `fedora-review` makes and leaves empty. What
/// is there already stays, and an archive that is missing from it, as
/// after Ctrl-C, is unpacked.
pub fn unpack_sources(dir: &Path) -> Result<(), String> {
    let to = dir.join(SOURCES);
    let mut archives = files(dir, "srpm-unpacked")?;
    archives.retain(|file| !to.join(file.file_name().unwrap_or_default()).exists());
    fs::create_dir_all(&to).map_err(|e| format!("making {}: {e}", to.display()))?;
    if fs::read_dir(&to).is_ok_and(|mut there| there.next().is_none()) {
        eprintln!("Unpacking the upstream sources into {}…", to.display());
    }
    unpack_each(&archives, &to);
    Ok(())
}

/// Read the review in `dir`, which [`fetch`] made with `record`.
///
/// Its texts go to the terminal and into the review comment, so control
/// characters are kept out of them.
pub fn read(dir: &Path, record: &Record) -> Result<Review, String> {
    let mut review = printable(dir)?;
    for issue in &mut review.issues {
        let parts = [&mut issue.name, &mut issue.text];
        for part in parts.into_iter().chain(issue.note.as_mut()) {
            *part = part.replace(unprintable, " ");
        }
    }
    if let Some(deps) = &mut review.static_deps {
        for license in &mut deps.summary {
            *license = license.replace(unprintable, " ");
        }
    }
    for file in review.license_files.iter_mut().flatten() {
        file.package = file.package.replace(unprintable, " ");
        file.path = file.path.replace(unprintable, " ");
    }
    review.from_service = true;
    review.service_date = Some(record.reported.clone());
    if review.spec.generator == Generator::Rust2Rpm {
        let (name, version) = crate_id(
            &review.spec_text,
            &review.upstream_name,
            &review.spec.version,
        );
        let license = packaged_cargo_toml(dir, &name, &version)
            .ok_or_else(|| "no Cargo.toml in the package".to_string())
            .and_then(|text| manifest_license(&text, &name, &version));
        match license {
            Ok(license) => review.upstream_license = Some(license),
            Err(e) => {
                eprintln!("warning: {e}; checking crates.io for the license");
                review.upstream_license = None;
                review.rust_license_source = "crates.io";
            }
        }
    } else if review
        .upstream_license
        .as_ref()
        .is_some_and(|l| l.contains(char::is_control))
    {
        review.upstream_license = None;
    }
    Ok(review)
}

/// The comments on `bug`.
fn comments(bug: u64) -> Result<CommentResponse, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = tmp.path().join("comments.json");
    download(&format!("{BUGZILLA_URL}/rest/bug/{bug}/comment"), &path)?;
    serde_json::from_reader(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| format!("reading Bugzilla comments: {e}"))
}

/// The review in `dir`, unless its spec has control characters.
fn printable(dir: &Path) -> Result<Review, String> {
    let review = Review::from_dir(dir)?;
    match review.spec_text.contains(unprintable) {
        true => Err("the spec has control characters".into()),
        false => Ok(review),
    }
}

/// Why [`put`] failed, by where that leaves the directory to replace.
#[derive(Debug)]
enum Failure {
    /// It is where it was.
    Unchanged(String),
    /// It could not be moved back, and is still aside.
    Stranded(String),
}

/// Move the complete directory `new` to `dir`, and delete the one it
/// `replaces`, which is moved to `aside` first and back when `new` cannot
/// take its place; `rename` moves them.
fn put_with(
    new: &Path,
    dir: &Path,
    replaces: Option<&Path>,
    aside: &Path,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), Failure> {
    if let Some(old) = replaces {
        rename(old, aside)
            .map_err(|e| Failure::Unchanged(format!("moving {}: {e}", old.display())))?;
    }
    if let Err(e) = rename(new, dir) {
        let why = format!("making {}: {e}", dir.display());
        if let Some(old) = replaces
            && let Err(e) = rename(aside, old)
        {
            return Err(Failure::Stranded(format!(
                "{why}, and moving {} back: {e}",
                old.display()
            )));
        }
        return Err(Failure::Unchanged(why));
    }
    if replaces.is_some()
        && let Err(e) = fs::remove_dir_all(aside)
    {
        eprintln!(
            "warning: removing the old build, now {}: {e}",
            aside.display()
        );
    }
    Ok(())
}

/// [`put_with`] the file system's own rename.
fn put(new: &Path, dir: &Path, replaces: Option<&Path>, aside: &Path) -> Result<(), Failure> {
    put_with(new, dir, replaces, aside, &|from, to| fs::rename(from, to))
}

/// Whether `part` can stand as one part of a URL's path as it is.
fn plain(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+~^-".contains(&b))
}

// Only accept this bug's service project, with literal path components.
// A failed rebuild must not silently select an earlier successful review.
fn latest(response: &CommentResponse, bug: u64) -> Result<Option<(&str, &str, String)>, String> {
    let comment = response
        .bugs
        .get(&bug.to_string())
        .into_iter()
        .flat_map(|bucket| &bucket.comments)
        .filter(|c| {
            c.creator_id == Some(BOT_ID)
                && c.text
                    .contains("This comment was created by the fedora-review-service")
        })
        .max_by_key(|c| c.id)
        .ok_or("no Fedora review service comment")?;
    if !comment
        .text
        .lines()
        .any(|line| line.trim() == "(succeeded)")
    {
        return Ok(None);
    }
    let base = comment
        .text
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_suffix("/fedora-review/review.txt"))
        .ok_or("latest Fedora review service comment has no review template")?;
    let invalid = "unexpected Copr review URL";
    let path = base
        .strip_prefix(ROOT)
        .and_then(|p| p.strip_prefix(&format!("fedora-review-{bug}-")))
        .ok_or(invalid)?;
    let parts: Vec<_> = path.split('/').collect();
    let [_, _, build] = parts.as_slice() else {
        return Err(invalid.into());
    };
    if !parts.iter().all(|p| plain(p)) {
        return Err(invalid.into());
    }
    let (id, package) = build.split_once('-').ok_or(invalid)?;
    if id.parse::<u64>().is_err() || package.is_empty() {
        return Err(invalid.into());
    }
    let reported = comment.creation_time.format("%Y-%m-%d %H:%M UTC");
    Ok(Some((base, package, reported.to_string())))
}

/// Why a file was not downloaded.
#[derive(Debug)]
enum Failed {
    /// The server has no such file.
    Missing(String),
    Other(String),
}

impl From<Failed> for String {
    fn from(failed: Failed) -> Self {
        match failed {
            Failed::Missing(why) | Failed::Other(why) => why,
        }
    }
}

/// The largest file downloaded, in bytes: a package, or anything else.
const RPM_MAX: &str = "4294967296";
const FILE_MAX: &str = "268435456";

/// Download `url` to `path`. It may take as long as it needs, unless
/// hardly anything arrives for a minute.
fn download(url: &str, path: &Path) -> Result<(), Failed> {
    let max = match url.ends_with(".rpm") {
        true => RPM_MAX,
        false => FILE_MAX,
    };
    let out = Command::new("curl")
        .args([
            "-q",
            "-fsSL",
            "--globoff",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "30",
            "--speed-limit",
            "1000",
            "--speed-time",
            "60",
            "--write-out",
            "%{http_code}",
            "--max-filesize",
            max,
            "--output",
        ])
        .arg(path)
        .arg(url)
        .output()
        .map_err(|e| Failed::Other(format!("running curl: {e}")))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = format!("fetching {url}: {}", why.trim());
        return Err(match out.stdout.as_slice() {
            b"404" => Failed::Missing(why),
            _ => Failed::Other(why),
        });
    }
    Ok(())
}

/// What `cmd` prints, failing when it fails or prints more than `max`
/// bytes: a small archive can unpack to any size.
fn output_up_to(cmd: &mut Command, max: u64) -> Result<Vec<u8>, String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("running {program}: {e}"))?;
    let mut out = Vec::new();
    let mut pipe = child.stdout.take().unwrap().take(max + 1);
    let read = pipe.read_to_end(&mut out);
    // Close the pipe, so that a command with more to print stops.
    drop(pipe);
    let status = child.wait().map_err(|e| e.to_string())?;
    read.map_err(|e| format!("reading {program}'s output: {e}"))?;
    if out.len() as u64 > max {
        return Err(format!("{program} unpacks more than {} MB", max >> 20));
    }
    match status.success() {
        true => Ok(out),
        false => Err(format!("{program} failed ({status})")),
    }
}

/// A control character other than the ones text is laid out with.
fn unprintable(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\r' | '\t')
}

/// Download the build at `base` into `dir`: its spec and source package,
/// its binary packages and build log, and `fedora-review`'s own results.
/// `get` downloads one file. What a review can do without may be missing
/// from Copr, which is warned about. A download that fails is an error
/// for any of them, as the directory would lack that file for good.
fn collect(
    dir: &Path,
    base: &str,
    package: &str,
    get: impl Fn(&str, &Path) -> Result<(), Failed> + Sync,
) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    for sub in ["results", "srpm"] {
        fs::create_dir(dir.join(sub)).map_err(io)?;
    }
    let spec = format!("{package}.spec");
    let needed = [
        (spec.clone(), format!("srpm/{spec}")),
        ("fedora-review/review.json".into(), "review.json".into()),
        ("fedora-review/rpmlint.txt".into(), "rpmlint.txt".into()),
        ("results.json".into(), "results/results.json".into()),
    ];
    for (_, result) in side_by_side(&needed, |(from, to)| {
        get(&format!("{base}/{from}"), &dir.join(to))
    }) {
        result?;
    }
    // Copr's is the one out of the source package, which stays in
    // `srpm-unpacked/`; `fedora-review` has the submitted one here.
    let spec = dir.join("srpm").join(spec);
    let text = fs::read(&spec).map_err(io)?;
    fs::write(&spec, as_submitted(&String::from_utf8_lossy(&text))).map_err(io)?;
    let read = |name: &str| -> Result<serde_json::Value, String> {
        serde_json::from_reader(fs::File::open(dir.join(name)).map_err(io)?)
            .map_err(|e| format!("reading {name}: {e}"))
    };
    if !read("review.json")?["issues"].is_array() {
        return Err("missing issues in review.json".into());
    }
    let results = read("results/results.json")?;
    let packages = results["packages"]
        .as_array()
        .ok_or("missing packages in results.json")?;
    let (sources, binaries) = rpms(packages);
    // The SRPM the service built, whatever the links on the bug lead to
    // by now. Copr serves it from the build's directory, by a redirect
    // for a build kept in Pulp.
    let source = sources
        .first()
        .ok_or("Copr lists no source package for the build")?;
    get(&format!("{base}/{source}"), &dir.join("srpm").join(source))?;
    if binaries.len() > PACKAGES_MAX {
        return Err(format!("the build has over {PACKAGES_MAX} packages"));
    }
    let mut more: Vec<(String, String)> = binaries
        .iter()
        .map(|rpm| (rpm.clone(), format!("results/{rpm}")))
        .collect();
    let packages = more.len();
    more.extend(
        ["review.txt", "licensecheck.txt", "files.dir"]
            .map(|name| (format!("fedora-review/{name}"), name.to_string())),
    );
    more.push(("build.log.gz".into(), "results/build.log.gz".into()));
    let done = side_by_side(&more, |(from, to)| {
        get(&format!("{base}/{from}"), &dir.join(to))
    });
    for (i, ((_, to), result)) in done.into_iter().enumerate() {
        match result {
            Err(Failed::Missing(why)) if i >= packages => {
                eprintln!("warning: {why}");
                // Nothing that was made for it passes for the file.
                let _ = fs::remove_file(dir.join(to));
            }
            result => result?,
        }
    }
    let packed = dir.join("results/build.log.gz");
    if packed.exists() {
        match output_up_to(Command::new("gzip").arg("-dc").arg(&packed), LOG_MAX) {
            Ok(log) => {
                // Tests can print anything; a reader of the log gets text.
                let log = String::from_utf8_lossy(&log);
                fs::write(dir.join("results/build.log"), log.as_bytes()).map_err(io)?;
                fs::remove_file(packed).map_err(io)?;
            }
            // Without it, the checklist asks for a check by hand.
            Err(e) => eprintln!("warning: cannot read the build log: {e}"),
        }
    }
    Ok(())
}

/// How many files are downloaded at once.
const JOBS: usize = 4;

/// Do `job` for each of `items`, a few at a time; each with its result,
/// in their order.
fn side_by_side<T: Sync>(
    items: &[T],
    job: impl Fn(&T) -> Result<(), Failed> + Sync,
) -> Vec<(&T, Result<(), Failed>)> {
    let mut done = Vec::with_capacity(items.len());
    for few in items.chunks(JOBS) {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = few.iter().map(|item| scope.spawn(|| job(item))).collect();
            for (item, running) in few.iter().zip(jobs) {
                let result = running
                    .join()
                    .unwrap_or_else(|_| Err(Failed::Other("a download died".into())));
                done.push((item, result));
            }
        });
    }
    done
}

/// The file names of the source and the binary packages Copr lists,
/// without those that hold debugging symbols.
fn rpms(packages: &[serde_json::Value]) -> (Vec<String>, Vec<String>) {
    let (mut sources, mut binaries) = (Vec::new(), Vec::new());
    for p in packages {
        let field = |key: &str| p[key].as_str().filter(|v| plain(v));
        let (Some(name), Some(version), Some(release), Some(arch)) = (
            field("name"),
            field("version"),
            field("release"),
            field("arch"),
        ) else {
            continue;
        };
        let file = format!("{name}-{version}-{release}.{arch}.rpm");
        match arch {
            "src" | "nosrc" => sources.push(file),
            _ if name.ends_with("-debuginfo") || name.ends_with("-debugsource") => {}
            _ => binaries.push(file),
        }
    }
    (sources, binaries)
}

/// The regular files in the directory `sub` of `dir`, sorted.
fn files(dir: &Path, sub: &str) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir.join(sub))
        .map_err(|e| format!("reading {sub}: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.is_symlink())
        .collect();
    files.sort();
    Ok(files)
}

fn is_rpm(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "rpm")
}

/// Unpack each of `files` that is an archive into a directory named after
/// it, in the directory `to`. One that cannot be is warned about, and
/// nothing is left of it.
fn unpack_each(files: &[PathBuf], to: &Path) {
    for file in files {
        let name = file.file_name().unwrap_or_default();
        match reader().open_in(file, &to.join(name)) {
            Ok(_) | Err(ArchiveError::NotAnArchive { .. }) => {}
            Err(e) => eprintln!("warning: {e}"),
        }
    }
}

/// Unpack the packages in `dir`, each where `fedora-review` does: the
/// source package in `srpm-unpacked/`, the archives in it under
/// `upstream-unpacked/`, and the binary packages under `rpms-unpacked/`.
/// The source package has to unpack; the rest is warned about.
fn unpack(dir: &Path) -> Result<(), String> {
    let source = files(dir, "srpm")?.into_iter().find(|p| is_rpm(p));
    let source = source.ok_or("no source package was downloaded")?;
    reader()
        .open_in(source, &dir.join("srpm-unpacked"))
        .map_err(|e| format!("unpacking the source package: {e}"))?;
    let mut built = files(dir, "results")?;
    built.retain(|p| is_rpm(p));
    for (files, to) in [
        (files(dir, "srpm-unpacked")?, SOURCES),
        (built, "rpms-unpacked"),
    ] {
        let to = dir.join(to);
        fs::create_dir(&to).map_err(|e| format!("making {}: {e}", to.display()))?;
        unpack_each(&files, &to);
    }
    Ok(())
}

/// What reads the archives: `bsdtar`, looked for on `PATH`.
fn reader() -> Reader {
    Reader::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn comments(newest: &str) -> CommentResponse {
        let comment = |id: u64, creator_id: u64, body: &str| {
            json!({
                "id": id, "creator": "fedora-review-bot", "creator_id": creator_id,
                "is_private": false,
                "creation_time": "2026-12-26T09:29:28Z",
                "text": format!("{body}\nThis comment was created by the fedora-review-service")
            })
        };
        let old = format!(
            "(succeeded)\n{ROOT}fedora-review-42-old/rawhide/1-old/fedora-review/review.txt"
        );
        serde_json::from_value(json!({"bugs":{"42":{"comments":[
            comment(2,BOT_ID,newest),
            comment(1,BOT_ID,&old),
            // Another account, whose name reads the same.
            comment(3,1,&old)
        ]}}}))
        .unwrap()
    }

    /// A review directory as [`fetch`] leaves it, of a spec in
    /// `version`.
    fn made(version: &str, cargo_toml: &str) -> (tempfile::TempDir, Record) {
        let tmp = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| {
            let path = tmp.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put(
            "srpm/rust-example.spec",
            &format!("# Generated by rust2rpm 28\nName: rust-example\nVersion: {version}\n"),
        );
        put(
            "review.json",
            &json!({"issues": [{"name": "Check", "result": "fail", "text": "a\u{1b}[2Kb"}]})
                .to_string(),
        );
        put(
            "upstream-unpacked/example-1.crate/example-1/Cargo.toml",
            cargo_toml,
        );
        let record = Record::of(&Build {
            url: "https://example.org/1-rust-example".into(),
            package: "rust-example".into(),
            reported: "2026-12-26 09:29 UTC".into(),
        });
        (tmp, record)
    }

    #[test]
    #[serial_test::serial]
    fn the_sources_are_unpacked_where_fedora_review_leaves_them_out() {
        let dir = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        sandogasa_config::test_support::install_stand_in(
            &bin.path().join("bsdtar"),
            "#!/bin/sh\nPATH=/usr/bin:/bin\ncase $1 in\n\
             -tvvf) echo '-rw-r--r--  0 0 0 9 Dec 26 01:00 demo-1/lib.rs'\n\
             echo 'Archive Format: POSIX ustar format,  Compression: gzip' ;;\n\
             -xf) mkdir \"$4/demo-1\"; echo code > \"$4/demo-1/lib.rs\" ;;\nesac\n",
        );
        let path = std::env::var("PATH").unwrap();
        let path = format!("{}:{path}", bin.path().display());
        let _env = sandogasa_config::test_support::EnvGuard::new(&[("PATH", &path)]);
        let (from, to) = (dir.path().join("srpm-unpacked"), dir.path().join(SOURCES));
        assert!(unpack_sources(dir.path()).is_err(), "nothing to unpack");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("demo-1.crate"), b"\x1f\x8b\x08crate").unwrap();
        unpack_sources(dir.path()).unwrap();
        let unpacked = to.join("demo-1.crate/demo-1/lib.rs");
        assert_eq!(fs::read_to_string(&unpacked).unwrap(), "code\n");
        // What is there may be the reviewer's; what is missing is added.
        fs::write(&unpacked, "read").unwrap();
        fs::write(from.join("vendor.tar.gz"), b"\x1f\x8b\x08more").unwrap();
        unpack_sources(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&unpacked).unwrap(), "read");
        assert!(to.join("vendor.tar.gz/demo-1/lib.rs").exists());
    }

    #[test]
    fn control_characters_do_not_reach_the_terminal_or_the_comment() {
        let cargo = "[package]\nname='example'\nversion='1'\nlicense='MIT'\n";
        let (dir, record) = made("1", cargo);
        let review = read(dir.path(), &record).unwrap();
        assert_eq!(review.issues[0].text, "a [2Kb");
        assert_eq!(review.upstream_license.as_deref(), Some("MIT"));
        assert!(review.from_service);
        assert_eq!(review.service_date.as_deref(), Some("2026-12-26 09:29 UTC"));
        let (dir, record) = made("1\u{1b}[2K", cargo);
        let err = read(dir.path(), &record).unwrap_err();
        assert!(err.contains("control characters"), "{err}");
    }

    #[test]
    fn only_the_packaged_crates_own_manifest_gives_the_license() {
        let other = "[package]\nname='other'\nversion='1'\nlicense='MIT'\n";
        for cargo in [other, "[broken"] {
            let (dir, record) = made("1", cargo);
            let review = read(dir.path(), &record).unwrap();
            assert_eq!(review.upstream_license, None);
            assert_eq!(review.rust_license_source, "crates.io");
        }
    }

    #[test]
    fn the_packages_are_named_by_what_copr_lists() {
        let listed = |arch: &str, name: &str| json!({"name": name, "version": "1", "release": "1.fc46", "arch": arch});
        let packages = [
            listed("src", "demo"),
            listed("noarch", "demo-devel"),
            listed("testarch", "demo"),
            listed("testarch", "demo-debuginfo"),
            listed("testarch", "demo-debugsource"),
            listed("testarch", "../demo"),
            json!({"arch": "noarch"}),
        ];
        assert_eq!(
            rpms(&packages),
            (
                vec!["demo-1-1.fc46.src.rpm".to_string()],
                vec![
                    "demo-devel-1-1.fc46.noarch.rpm".to_string(),
                    "demo-1-1.fc46.testarch.rpm".to_string()
                ]
            )
        );
    }

    #[test]
    fn a_newer_build_takes_the_place_of_the_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (new, dir) = (tmp.path().join("new"), tmp.path().join("1-demo"));
        for (path, file) in [(&new, "newer"), (&dir, "older")] {
            fs::create_dir(path).unwrap();
            fs::write(path.join(file), "").unwrap();
        }
        let aside = tmp.path().join("aside");
        // Never over a directory it was not told to replace.
        let err = put(&new, &dir, None, &aside).unwrap_err();
        assert!(
            matches!(&err, Failure::Unchanged(e) if e.contains("making")),
            "{err:?}"
        );
        // The old one is back when there is nothing to replace it.
        let none = tmp.path().join("none");
        let err = put(&none, &dir, Some(&dir), &aside).unwrap_err();
        assert!(matches!(err, Failure::Unchanged(_)), "{err:?}");
        assert!(dir.join("older").exists());
        // Nor can it be moved back, as something took its place meanwhile:
        // it is still aside, and said to be.
        let first = std::cell::Cell::new(true);
        let once = |from: &Path, to: &Path| match first.replace(false) {
            true => fs::rename(from, to),
            false => Err(std::io::ErrorKind::DirectoryNotEmpty.into()),
        };
        let err = put_with(&new, &dir, Some(&dir), &aside, &once).unwrap_err();
        assert!(matches!(err, Failure::Stranded(_)), "{err:?}");
        assert!(aside.join("older").exists() && !dir.exists());
        fs::rename(&aside, &dir).unwrap();
        put(&new, &dir, Some(&dir), &aside).unwrap();
        assert!(dir.join("newer").exists() && !dir.join("older").exists());
        assert!(!new.exists() && !aside.exists());
    }

    #[test]
    fn jobs_run_side_by_side_and_keep_their_order() {
        let numbers: Vec<u32> = (0..9).collect();
        let done = side_by_side(&numbers, |n| match n % 4 {
            3 => Err(Failed::Other(format!("no {n}"))),
            _ => Ok(()),
        });
        let done: Vec<String> = done
            .into_iter()
            .map(|(n, r)| r.map_or_else(String::from, |()| n.to_string()))
            .collect();
        assert_eq!(done, ["0", "1", "2", "no 3", "4", "5", "6", "no 7", "8"]);
    }

    #[test]
    fn a_command_that_prints_too_much_or_fails_is_an_error() {
        let sh = |script: &str, max| output_up_to(Command::new("sh").args(["-c", script]), max);
        assert_eq!(sh("printf abc", 3).unwrap(), b"abc");
        assert!(sh("printf abcd", 3).unwrap_err().contains("more than"));
        assert!(sh("exit 3", 3).unwrap_err().contains("failed"));
        // One that would go on printing is stopped.
        assert!(sh("while echo y; do :; done", 1024).is_err());
        let missing = output_up_to(&mut Command::new("/nonexistent/tool"), 3).unwrap_err();
        assert!(
            missing.starts_with("running /nonexistent/tool:"),
            "{missing}"
        );
    }

    #[test]
    fn newest_service_build_only() {
        let base = format!(
            "{ROOT}fedora-review-42-rust-lz4_flex/fedora-rawhide-x86_64/11596772-rust-lz4_flex"
        );
        let body = format!("(succeeded)\n\nReview template:\n{base}/fedora-review/review.txt");
        assert_eq!(
            latest(&comments(&body), 42).unwrap().unwrap(),
            (
                base.as_str(),
                "rust-lz4_flex",
                "2026-12-26 09:29 UTC".to_string()
            )
        );
        // A newer build that failed does not leave the older one to use.
        let failed = body.replace("succeeded", "failed");
        assert_eq!(latest(&comments(&failed), 42), Ok(None));
        for bad in [
            body.replace(ROOT, "https://example.org/"),
            body.replace("-42-", "-43-"),
            body.replace("fedora-rawhide-x86_64", ".."),
            "(succeeded)".into(),
        ] {
            assert!(latest(&comments(&bad), 42).is_err());
        }
    }
}
