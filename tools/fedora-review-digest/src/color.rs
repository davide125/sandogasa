// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Colors for the specs and differences shown at a terminal, by
//! `pygmentize`, which may not be installed.

use std::io::Write;
use std::process::Command;

/// What to tell a reviewer who would get colors with `pygmentize`.
pub const NOT_INSTALLED: &str = "\
pygmentize is not installed, so the spec is shown without colors.
To install it: sudo dnf install python3-pygments";

/// Whether colors are wanted: unless `NO_COLOR` is set
/// (<https://no-color.org>), or the terminal has none.
pub fn wanted() -> bool {
    let set = |var: &str| std::env::var_os(var).filter(|value| !value.is_empty());
    set("NO_COLOR").is_none() && set("TERM").is_none_or(|term| term != "dumb")
}

/// Whether `pygmentize` is there to ask for them.
pub fn installed() -> bool {
    crate::pyp2spec::which("pygmentize").is_some()
}

/// Whether the command `pager` is `less`, which shows colors when told to.
/// Another pager may show their codes instead.
pub fn is_less(pager: &str) -> bool {
    let program = pager.split_whitespace().next().unwrap_or_default();
    program.rsplit('/').next() == Some("less")
}

/// `text` without the codes that set a color.
fn without_colors(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("\x1b[") {
        plain.push_str(before);
        let codes = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        match codes.strip_prefix('m') {
            Some(after) => rest = after,
            // Not a color: kept, for the comparison to fail.
            None => {
                plain.push_str("\x1b[");
                rest = after;
            }
        }
    }
    plain + rest
}

/// `text` in color, read as `language` (`spec`, `diff`), or `None` when
/// that is not to be had. It is the same text: one with codes of its own,
/// which could hide something, gets no color.
pub fn colored(text: &str, language: &str) -> Option<String> {
    if text.contains('\x1b') {
        return None;
    }
    let mut file = tempfile::NamedTempFile::new().ok()?;
    file.write_all(text.as_bytes()).ok()?;
    let out = Command::new("pygmentize")
        .args(["-f", "terminal", "-l", language])
        .args(["-O", "bg=dark,encoding=utf-8,stripnl=False"])
        .arg(file.path())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    // Its light gray, for the headers of a spec's sections, is not to be
    // seen on a light background.
    let shown = String::from_utf8(out.stdout)
        .ok()?
        .replace("\x1b[37m", "\x1b[36m");
    (without_colors(&shown).trim_end_matches('\n') == text.trim_end_matches('\n')).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_config::test_support::{EnvGuard, install_stand_in};

    /// A `pygmentize` that runs `script`, the only program there is.
    fn pygmentize(script: &str) -> (tempfile::TempDir, EnvGuard) {
        let dir = tempfile::tempdir().unwrap();
        let script = format!("#!/bin/sh\n{script}\n");
        install_stand_in(&dir.path().join("pygmentize"), &script);
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let env = EnvGuard::new(&[("PATH", &path)]);
        (dir, env)
    }

    #[test]
    #[serial_test::serial]
    fn colors_are_added_and_nothing_else() {
        // The file is the last of the arguments.
        let red =
            "for file; do :; done; printf '\\033[37m'; cat \"$file\"; printf '\\033[39;49;00m'";
        let (_dir, _env) = pygmentize(red);
        assert!(installed());
        assert_eq!(
            colored("%build\n", "spec").as_deref(),
            Some("\x1b[36m%build\n\x1b[39;49;00m")
        );
        // Codes in the text itself could hide some of it.
        assert_eq!(colored("a\x1b[8mhidden\n", "spec"), None);
    }

    #[test]
    #[serial_test::serial]
    fn a_text_that_comes_out_different_is_not_used() {
        for script in [
            "echo other",
            "for file; do :; done; cat \"$file\"; printf '\\033[2K'",
            "exit 1",
        ] {
            let (_dir, _env) = pygmentize(script);
            assert_eq!(colored("%build\n", "spec"), None, "{script}");
        }
    }

    #[test]
    #[serial_test::serial]
    fn no_color_turns_them_off() {
        for (no_color, term, expected) in [
            ("", "xterm", true),
            ("1", "xterm", false),
            ("", "dumb", false),
        ] {
            let _env = EnvGuard::new(&[("NO_COLOR", no_color), ("TERM", term)]);
            assert_eq!(wanted(), expected, "{no_color} {term}");
        }
    }

    #[test]
    fn only_less_is_given_colors() {
        for pager in ["less", "/usr/bin/less -F"] {
            assert!(is_less(pager), "{pager}");
        }
        for pager in ["more", "lessish", "nvim -R", ""] {
            assert!(!is_less(pager), "{pager}");
        }
    }
}
