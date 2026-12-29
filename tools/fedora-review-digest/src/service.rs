// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read the latest public Fedora review service result without caching it.

mod srpm;

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use sandogasa_bugzilla::models::CommentResponse;

use crate::review::{Generator, Review, crate_id};
use crate::secrets::BUGZILLA_URL;

const ROOT: &str = "https://download.copr.fedorainfracloud.org/results/@fedora-review/";

/// The review service's Bugzilla account. An anonymous reader gets an
/// account's name without its domain, so `fedora-review-bot` at any other
/// domain reads the same; the number is the service's alone.
const BOT_ID: u64 = 486826;

/// The largest build log read, unpacked, in bytes.
const LOG_MAX: u64 = 64 << 20;

pub fn fetch(bug: u64) -> Result<Review, String> {
    eprintln!("Looking up the latest Fedora review service comment on bug {bug}…");
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = tmp.path().join("comments.json");
    download(&format!("{BUGZILLA_URL}/rest/bug/{bug}/comment"), &path)?;
    let comments = serde_json::from_reader(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| format!("reading Bugzilla comments: {e}"))?;
    let (base, package, reported) = latest(&comments, bug)?;
    eprintln!("Reading review from {base}/");
    let (mut review, srpm) = collect(tmp.path(), base, package, download)?;
    review.service_date = Some(reported);
    if review.spec.generator == Generator::Rust2Rpm && review.upstream_license.is_none() {
        let (name, version) = crate_id(
            &review.spec_text,
            &review.upstream_name,
            &review.spec.version,
        );
        // The SRPM the service built, whatever the links on the bug lead
        // to by now. Copr serves it from the build's directory, by a
        // redirect for a build kept in Pulp.
        let license = srpm
            .map(|file| format!("{base}/{file}"))
            .ok_or_else(|| "Copr lists no source package for the build".to_string())
            .and_then(|url| srpm::license(tmp.path(), &url, &name, &version));
        match license {
            Ok(value) => {
                review.upstream_license = Some(value);
                review.rust_license_source = "Cargo.toml";
            }
            Err(e) => eprintln!("warning: {e}; checking crates.io for the license"),
        }
    }
    Ok(review)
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
fn latest(response: &CommentResponse, bug: u64) -> Result<(&str, &str, String), String> {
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
        return Err("latest Fedora review service build did not succeed".into());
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
    Ok((base, package, reported.to_string()))
}

fn download(url: &str, path: &Path) -> Result<(), String> {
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
            "--max-filesize",
            "268435456",
            "--max-time",
            "60",
            "--output",
        ])
        .arg(path)
        .arg(url)
        .output()
        .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "fetching {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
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

/// The review of the build at `base`, and the file name of its source
/// package.
fn collect(
    dir: &Path,
    base: &str,
    package: &str,
    get: impl Fn(&str, &Path) -> Result<(), String> + Sync,
) -> Result<(Review, Option<String>), String> {
    let io = |e: std::io::Error| e.to_string();
    fs::create_dir(dir.join("srpm")).map_err(io)?;
    let spec = format!("{package}.spec");
    let files = [
        (spec.as_str(), "srpm/package.spec"),
        ("fedora-review/review.json", "review.json"),
        ("fedora-review/rpmlint.txt", "rpmlint.txt"),
        ("results.json", "results.json"),
    ];
    std::thread::scope(|scope| {
        let jobs = files.map(|(remote, local)| {
            let get = &get;
            scope.spawn(move || get(&format!("{base}/{remote}"), &dir.join(local)))
        });
        for job in jobs {
            job.join().unwrap()?;
        }
        Ok::<_, String>(())
    })?;
    let read = |name: &str| -> Result<serde_json::Value, String> {
        serde_json::from_reader(fs::File::open(dir.join(name)).map_err(io)?)
            .map_err(|e| format!("reading {name}: {e}"))
    };
    if !read("review.json")?["issues"].is_array() {
        return Err("missing issues in review.json".into());
    }
    let results = read("results.json")?;
    let packages = results["packages"]
        .as_array()
        .ok_or("missing packages in results.json")?;
    let mut review = Review::from_dir(dir)?;
    // They go to the terminal and into the review comment.
    if review.spec_text.contains(unprintable) {
        return Err("the spec has control characters".into());
    }
    for issue in &mut review.issues {
        let parts = [&mut issue.name, &mut issue.text];
        for part in parts.into_iter().chain(issue.note.as_mut()) {
            *part = part.replace(unprintable, " ");
        }
    }
    review.from_service = true;
    review.rust_license_source = "crates.io";
    review.build_ok = packages
        .iter()
        .any(|p| matches!(p["arch"].as_str(), Some(a) if !matches!(a, "src" | "nosrc")));
    if let Some(deps) = &mut review.static_deps {
        let log = dir.join("build.log.gz");
        get(&format!("{base}/build.log.gz"), &log)?;
        match output_up_to(Command::new("gzip").arg("-dc").arg(log), LOG_MAX) {
            Ok(text) => {
                let text = String::from_utf8_lossy(&text).replace(unprintable, " ");
                deps.summary = crate::review::parse_license_summary(&text);
            }
            // Without it, the checklist asks for a check by hand.
            Err(e) => eprintln!("warning: cannot read the build log: {e}"),
        }
    }
    let srpm = packages.iter().find(|p| p["arch"] == "src").and_then(|p| {
        let field = |key: &str| p[key].as_str().filter(|v| plain(v));
        let (name, version, release) = (field("name")?, field("version")?, field("release")?);
        Some(format!("{name}-{version}-{release}.src.rpm"))
    });
    Ok((review, srpm))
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

    #[test]
    fn control_characters_do_not_reach_the_terminal_or_the_comment() {
        let collected = |version: &'static str| {
            let tmp = tempfile::tempdir().unwrap();
            collect(tmp.path(), "base", "rust-example", move |url, path| {
                let data = match url.strip_prefix("base/").unwrap() {
                    "rust-example.spec" => format!("Name: rust-example\nVersion: {version}\n"),
                    "fedora-review/review.json" => {
                        json!({"issues": [{"name": "Check", "result": "fail", "text": "a\u{1b}[2Kb"}]})
                            .to_string()
                    }
                    "results.json" => json!({"packages": []}).to_string(),
                    _ => String::new(),
                };
                fs::write(path, data).map_err(|e| e.to_string())
            })
        };
        let (review, srpm) = collected("1").unwrap();
        assert_eq!(review.issues[0].text, "a [2Kb");
        assert_eq!(srpm, None);
        let err = collected("1\u{1b}[2K").unwrap_err();
        assert!(err.contains("control characters"), "{err}");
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
            latest(&comments(&body), 42).unwrap(),
            (
                base.as_str(),
                "rust-lz4_flex",
                "2026-12-26 09:29 UTC".to_string()
            )
        );
        for bad in [
            body.replace("succeeded", "failed"),
            body.replace(ROOT, "https://example.org/"),
            body.replace("-42-", "-43-"),
            body.replace("fedora-rawhide-x86_64", ".."),
            "(succeeded)".into(),
        ] {
            assert!(latest(&comments(&bad), 42).is_err());
        }
    }

    #[test]
    fn copr_results_supply_build_and_review_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let (review, srpm) = collect(tmp.path(), "base", "rust-example", |url, path| {
            let data = match url {
                "base/rust-example.spec" => {
                    "# Generated by rust2rpm 28\nName: rust-example\nVersion: 1\nLicense: MIT\n"
                }
                "base/fedora-review/review.json" => {
                    r#"{"issues":[{"name":"CheckExample","result":"fail","text":"example"}]}"#
                }
                "base/fedora-review/rpmlint.txt" => "0 errors, 0 warnings",
                "base/results.json" => {
                    r#"{"packages":[{"arch":"noarch"},{"name":"rust-example","version":"1",
                       "release":"1.fc46","arch":"src"}]}"#
                }
                _ => panic!("{url}"),
            };
            fs::write(path, data).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(srpm.as_deref(), Some("rust-example-1-1.fc46.src.rpm"));
        assert!(review.from_service && review.build_ok && review.rpmlint_clean);
        let items = crate::checklist::infer(&review, None);
        assert!(
            items[4]
                .note
                .as_ref()
                .unwrap()
                .contains("crates.io: not found")
        );
        assert_eq!(review.spec.name, "rust-example");
        assert_eq!(review.issues[0].name, "CheckExample");
    }
}
