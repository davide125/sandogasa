// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Identify the host OS via `/etc/os-release` (relocated with
//! `$SANDOGASA_ETC`, as the workspace relocates `/etc`). Used to gate
//! operations
//! that only work on a Debian host — the proposed-update flow needs
//! `gbp dch --stable` (a newer gbp), a Debian stable build chroot, and
//! `dput` to the Debian archive, none of which an Ubuntu host provides.

use std::fs;
use std::path::PathBuf;

/// The `ID=` field of `/etc/os-release` (e.g. `debian`, `ubuntu`),
/// unquoted and lowercased; `None` if the file is missing or has no
/// `ID`.
pub fn os_release_id() -> Option<String> {
    parse_os_release_id(&fs::read_to_string(os_release_path()).ok()?)
}

/// `/etc/os-release`, or `$SANDOGASA_ETC/os-release` when that is set
/// to something: the variable relocates `/etc` across the workspace, so
/// a test can run a flow that needs a Debian host on any host.
///
/// Duplicated on purpose; don't fold it into `sandogasa-config`. It
/// repeats that crate's `system_root` (with `root_from`: an empty value
/// counts as unset), which is `pub(crate)`. Calling it would make
/// `sandogasa-config` a runtime dependency of `dbranch`, which uses it
/// only in tests, for three lines. Keep the two rules the same; a
/// comment at `system_root` points back here.
fn os_release_path() -> PathBuf {
    match std::env::var_os("SANDOGASA_ETC") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("os-release"),
        _ => PathBuf::from("/etc/os-release"),
    }
}

/// Whether the host is Debian (`ID=debian`). A missing/unreadable
/// os-release reads as "not Debian" (the safe default for the gate).
pub fn is_debian() -> bool {
    os_release_id().as_deref() == Some("debian")
}

/// Parse the `ID=` value from os-release text, stripping surrounding
/// quotes and lowercasing. Ignores `ID_LIKE=` and other keys.
fn parse_os_release_id(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("ID="))
        .map(|v| {
            v.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase()
        })
        .next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_id_handles_quotes_and_ignores_id_like() {
        assert_eq!(
            parse_os_release_id("NAME=Debian\nID=debian\nID_LIKE=\n").as_deref(),
            Some("debian")
        );
        // Quoted, and not confused by ID_LIKE appearing first.
        assert_eq!(
            parse_os_release_id("ID_LIKE=\"debian\"\nID=\"ubuntu\"\n").as_deref(),
            Some("ubuntu")
        );
        // Uppercase value is normalized.
        assert_eq!(
            parse_os_release_id("ID=Debian\n").as_deref(),
            Some("debian")
        );
        // No ID at all.
        assert_eq!(parse_os_release_id("NAME=Whatever\n"), None);
    }

    #[test]
    fn the_host_is_debian_exactly_when_os_release_says_so() {
        // Whatever the host, the two agree, and the ID is what the
        // file holds.
        let id = os_release_id();
        assert_eq!(is_debian(), id.as_deref() == Some("debian"));
        let expected = fs::read_to_string(os_release_path())
            .ok()
            .and_then(|t| parse_os_release_id(&t));
        assert_eq!(id, expected);
    }
}
