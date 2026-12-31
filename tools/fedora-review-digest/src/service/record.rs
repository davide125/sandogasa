// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a review directory made from the review service's build says of
//! itself: which build it is, and whether the reviewer has inspected it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::Build;

/// The file it is kept in, in the review directory.
pub const FILE: &str = "service-review.toml";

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
        let path = dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        toml::from_str(&text)
            .map(Some)
            .map_err(|e| format!("reading {}: {e}", path.display()))
    }

    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(FILE);
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        let text = format!(
            "# Made by fedora-review-digest from the Fedora review service's build.\n{text}"
        );
        std::fs::write(&path, text).map_err(|e| format!("writing {}: {e}", path.display()))
    }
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
