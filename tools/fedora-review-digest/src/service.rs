// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read the latest public Fedora review service result without caching it.

mod srpm;

use std::fs;
use std::path::Path;
use std::process::Command;

use sandogasa_bugzilla::models::CommentResponse;

use crate::review::{Generator, Review};
use crate::secrets::BUGZILLA_URL;

const ROOT: &str = "https://download.copr.fedorainfracloud.org/results/@fedora-review/";

pub fn fetch(bug: u64) -> Result<Review, String> {
    eprintln!("Looking up the latest Fedora review service comment on bug {bug}…");
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = tmp.path().join("comments.json");
    download(&format!("{BUGZILLA_URL}/rest/bug/{bug}/comment"), &path)?;
    let comments = serde_json::from_reader(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| format!("reading Bugzilla comments: {e}"))?;
    let (base, package, comment_id) = latest(&comments, bug)?;
    eprintln!("Reading review from {base}/");
    let mut review = collect(tmp.path(), base, package, download)?;
    if review.spec.generator == Generator::Rust2Rpm && review.upstream_license.is_none() {
        let license = srpm_url(&comments, bug, comment_id)
            .ok_or_else(|| "no preceding HTTPS SRPM URL".to_string())
            .and_then(|url| {
                srpm::license(tmp.path(), url, &review.upstream_name, &review.spec.version)
            });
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

// A later submission may be waiting for its own service build.
fn srpm_url(response: &CommentResponse, bug: u64, before: u64) -> Option<&str> {
    let url = response
        .bugs
        .get(&bug.to_string())?
        .comments
        .iter()
        .filter(|c| c.id < before)
        .filter_map(|c| {
            let url = c
                .text
                .lines()
                .filter_map(|line| {
                    let (label, value) = line.split_once(':')?;
                    label
                        .trim()
                        .eq_ignore_ascii_case("SRPM URL")
                        .then_some(value.trim())
                })
                .next_back()?;
            Some((c.id, url))
        })
        .max_by_key(|(id, _)| *id)?
        .1;
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    (!host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !url.contains(char::is_whitespace)
        && path.split(['?', '#']).next()?.ends_with(".src.rpm"))
    .then_some(url)
}

// Only accept this bug's service project, with literal path components.
// A failed rebuild must not silently select an earlier successful review.
fn latest(response: &CommentResponse, bug: u64) -> Result<(&str, &str, u64), String> {
    let comment = response
        .bugs
        .get(&bug.to_string())
        .into_iter()
        .flat_map(|bucket| &bucket.comments)
        .filter(|c| {
            c.creator == "fedora-review-bot"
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
    if parts.iter().any(|p| {
        matches!(*p, "" | "." | "..")
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    }) {
        return Err(invalid.into());
    }
    let (id, package) = build.split_once('-').ok_or(invalid)?;
    if id.parse::<u64>().is_err() || package.is_empty() {
        return Err(invalid.into());
    }
    Ok((base, package, comment.id))
}

fn download(url: &str, path: &Path) -> Result<(), String> {
    let out = Command::new("curl")
        .args([
            "-q",
            "-fsS",
            "--globoff",
            "--proto",
            "=https",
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

fn collect(
    dir: &Path,
    base: &str,
    package: &str,
    get: impl Fn(&str, &Path) -> Result<(), String> + Sync,
) -> Result<Review, String> {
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
    review.from_service = true;
    review.rust_license_source = "crates.io";
    review.build_ok = packages
        .iter()
        .any(|p| matches!(p["arch"].as_str(), Some(a) if !matches!(a, "src" | "nosrc")));
    if let Some(deps) = &mut review.static_deps {
        let log = dir.join("build.log.gz");
        get(&format!("{base}/build.log.gz"), &log)?;
        let out = Command::new("gzip")
            .arg("-dc")
            .arg(log)
            .output()
            .map_err(|e| format!("running gzip: {e}"))?;
        if !out.status.success() {
            return Err("cannot decompress Copr build.log.gz".into());
        }
        deps.summary = crate::review::parse_license_summary(&String::from_utf8_lossy(&out.stdout));
    }
    Ok(review)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn comments(newest: &str) -> CommentResponse {
        let comment = |id: u64, creator: &str, body: &str| {
            json!({
                "id": id, "creator": creator, "is_private": false,
                "creation_time": "2026-12-26T09:29:28Z",
                "text": format!("{body}\nThis comment was created by the fedora-review-service")
            })
        };
        let old = format!(
            "(succeeded)\n{ROOT}fedora-review-42-old/rawhide/1-old/fedora-review/review.txt"
        );
        serde_json::from_value(json!({"bugs":{"42":{"comments":[
            comment(2,"fedora-review-bot",newest),
            comment(1,"fedora-review-bot",&old),
            comment(3,"reviewer",&old)
        ]}}}))
        .unwrap()
    }

    #[test]
    fn srpm_is_the_latest_submission_before_the_build() {
        let mut data = comments("SRPM URL: https://example.org/new.src.rpm");
        let bucket = data.bugs.get_mut("42").unwrap();
        bucket.comments[1].text = "srpm url: https://example.org/old.src.rpm".into();
        bucket.comments[2].text = "SRPM URL: https://example.org/pending.src.rpm".into();
        assert_eq!(
            srpm_url(&data, 42, 3),
            Some("https://example.org/new.src.rpm")
        );
        assert_eq!(
            srpm_url(&data, 42, 2),
            Some("https://example.org/old.src.rpm")
        );
        assert!(srpm_url(&comments("SRPM URL: file:///tmp/x.src.rpm"), 42, 3).is_none());
    }

    #[test]
    fn newest_service_build_only() {
        let base = format!(
            "{ROOT}fedora-review-42-rust-lz4_flex/fedora-rawhide-x86_64/11596772-rust-lz4_flex"
        );
        let body = format!("(succeeded)\n\nReview template:\n{base}/fedora-review/review.txt");
        assert_eq!(
            latest(&comments(&body), 42).unwrap(),
            (base.as_str(), "rust-lz4_flex", 2)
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
        let review = collect(tmp.path(), "base", "rust-example", |url, path| {
            let data = match url {
                "base/rust-example.spec" => {
                    "# Generated by rust2rpm 28\nName: rust-example\nVersion: 1\nLicense: MIT\n"
                }
                "base/fedora-review/review.json" => {
                    r#"{"issues":[{"name":"CheckExample","result":"fail","text":"example"}]}"#
                }
                "base/fedora-review/rpmlint.txt" => "0 errors, 0 warnings",
                "base/results.json" => r#"{"packages":[{"arch":"noarch"}]}"#,
                _ => panic!("{url}"),
            };
            fs::write(path, data).map_err(|e| e.to_string())
        })
        .unwrap();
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
