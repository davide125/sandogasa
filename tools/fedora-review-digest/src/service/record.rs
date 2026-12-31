// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What this tool keeps in a review directory: for one made from the review
//! service's build, which build that is, and for any, whether the reviewer
//! has inspected it.

use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::Build;

/// The file a [`Record`] is kept in, in the review directory.
pub const FILE: &str = "service-review.toml";

/// The file a [`Local`] is kept in.
pub const LOCAL_FILE: &str = "local-review.toml";

/// A review the reviewer can mark as inspected, which is kept with it.
pub trait Marked {
    /// Where the build that was reviewed is from.
    fn origin(&self) -> &'static str;
    /// What makes a new build, which is asked about anew.
    fn again(&self) -> &'static str;
    /// The day it was marked.
    fn inspected(&self) -> Option<&str>;
    /// Mark it on `day`, in the review directory `dir`.
    fn mark(&mut self, day: String, dir: &Path) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The build's directory on Copr, which no other build has.
    pub build: String,
    /// When the service reported it.
    pub reported: String,
    /// When the reviewer marked it as inspected. A newer
    /// build is a new directory, and is asked about again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspected: Option<String>,
}

/// What is kept of a review `fedora-review` made. A new run makes a new
/// directory, without it, but `fedora-review --cache` builds in the old
/// one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Local {
    /// When the reviewer marked it as inspected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspected: Option<String>,
    /// The files of the build that was marked, as [`built`] tells them.
    #[serde(default)]
    pub build: Vec<String>,
}

impl Record {
    pub fn of(build: &Build) -> Self {
        Self {
            build: build.url.clone(),
            reported: build.reported.clone(),
            inspected: None,
        }
    }

    /// The bug the build is for, which its directory on Copr names
    /// (`…/fedora-review-<bug>-<package>/…`).
    pub fn bug(&self) -> Option<u64> {
        let (_, rest) = self.build.split_once("/fedora-review-")?;
        rest.split_once('-')?.0.parse().ok()
    }

    /// The record in `dir`; `None` for a review `fedora-review` made. One
    /// that cannot be read is an error, as the review would pass for a
    /// local one.
    pub fn read(dir: &Path) -> Result<Option<Self>, String> {
        read(&dir.join(FILE))
    }

    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let made = "Made by fedora-review-digest from the Fedora review service's build.";
        write(&dir.join(FILE), made, self)
    }
}

impl Marked for Record {
    fn origin(&self) -> &'static str {
        "the Fedora review service's build"
    }

    fn again(&self) -> &'static str {
        "To download it again and be asked anew"
    }

    fn inspected(&self) -> Option<&str> {
        self.inspected.as_deref()
    }

    fn mark(&mut self, day: String, dir: &Path) -> Result<(), String> {
        self.inspected = Some(day);
        self.write(dir)
    }
}

impl Local {
    /// What is kept in `dir`: nothing yet for a review nobody marked, or
    /// one of another build than the one that was.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let kept: Self = read(&dir.join(LOCAL_FILE))?.unwrap_or_default();
        if let Some(day) = &kept.inspected
            && kept.build != built(dir)
        {
            eprintln!(
                "note: {} was built again since it was marked as inspected on {day}.",
                dir.display()
            );
            return Ok(Self::default());
        }
        Ok(kept)
    }
}

impl Marked for Local {
    fn origin(&self) -> &'static str {
        "the local build"
    }

    fn again(&self) -> &'static str {
        "To run fedora-review again (add the build options it needs) and be asked anew"
    }

    fn inspected(&self) -> Option<&str> {
        self.inspected.as_deref()
    }

    fn mark(&mut self, day: String, dir: &Path) -> Result<(), String> {
        self.inspected = Some(day);
        self.build = built(dir);
        let made = "Made by fedora-review-digest for this local review.";
        write(&dir.join(LOCAL_FILE), made, self)
    }
}

/// What tells one local build in `dir` from another: the name, size and
/// time of its source package and of its build log, which a new build
/// writes anew.
fn built(dir: &Path) -> Vec<String> {
    let packages = std::fs::read_dir(dir.join("srpm")).into_iter().flatten();
    let mut files: Vec<_> = packages.flatten().map(|entry| entry.path()).collect();
    files.retain(|path| path.extension().is_some_and(|e| e == "rpm"));
    files.sort();
    files.push(dir.join("results/build.log"));
    let told = |path: &std::path::PathBuf| {
        let meta = std::fs::metadata(path).ok()?;
        let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let name = path.file_name()?.to_string_lossy();
        Some(format!("{name} {} {}", meta.len(), time.as_secs()))
    };
    files.iter().filter_map(told).collect()
}

/// What the file at `path` holds; `None` when there is none.
fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| format!("reading {}: {e}", path.display()))
}

/// Keep `what` in the file at `path`, under a comment on how it was `made`.
fn write(path: &Path, made: &str, what: &impl Serialize) -> Result<(), String> {
    let text = toml::to_string(what).map_err(|e| e.to_string())?;
    std::fs::write(path, format!("# {made}\n{text}"))
        .map_err(|e| format!("writing {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bug_is_in_the_builds_address() {
        let of = |build: &str| {
            let (build, reported) = (build.to_string(), String::new());
            super::Record {
                build,
                reported,
                inspected: None,
            }
            .bug()
        };
        let results = "https://download.copr.fedorainfracloud.org/results/@fedora-review";
        let build = format!("{results}/fedora-review-2489102-rust-demo/rawhide/12-rust-demo");
        assert_eq!(of(&build), Some(2489102));
        assert_eq!(of("https://example.org/12-demo"), None);
    }

    use super::*;

    #[test]
    fn a_local_review_keeps_its_mark() {
        let dir = tempfile::tempdir().unwrap();
        let mut local = Local::read(dir.path()).unwrap();
        assert_eq!(local.inspected(), None);
        local.mark("2026-12-31".into(), dir.path()).unwrap();
        assert_eq!(Local::read(dir.path()), Ok(local));
        // Built again in the same directory, it is another one.
        std::fs::create_dir(dir.path().join("srpm")).unwrap();
        std::fs::write(dir.path().join("srpm/demo-1-1.src.rpm"), "").unwrap();
        let mut again = Local::read(dir.path()).unwrap();
        assert_eq!(again, Local::default());
        again.mark("2027-01-01".into(), dir.path()).unwrap();
        assert_eq!(Local::read(dir.path()), Ok(again));
        // It does not pass for one of the service's.
        assert_eq!(Record::read(dir.path()), Ok(None));
        std::fs::write(dir.path().join(LOCAL_FILE), "inspected = 1").unwrap();
        assert!(Local::read(dir.path()).unwrap_err().contains(LOCAL_FILE));
    }

    #[test]
    fn a_record_is_read_back_and_a_local_review_has_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Record::read(dir.path()), Ok(None));
        let mut record = Record::of(&Build {
            url: "https://example.org/12-rust-demo".into(),
            package: "rust-demo".into(),
            reported: "2026-12-26 01:00 UTC".into(),
        });
        record.write(dir.path()).unwrap();
        assert_eq!(Record::read(dir.path()), Ok(Some(record.clone())));
        record.inspected = Some("2026-12-30".into());
        record.write(dir.path()).unwrap();
        assert_eq!(Record::read(dir.path()), Ok(Some(record)));
        std::fs::write(dir.path().join(FILE), "build = 1").unwrap();
        assert!(Record::read(dir.path()).unwrap_err().contains(FILE));
    }
}
