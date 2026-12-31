// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Running a registry lookup (crates.io, Hackage, PyPI) for the "latest
//! version is packaged" item: one `curl` invocation, its exit status
//! checked, its output handed to the registry's parser.

/// The versions a registry has that a packaged one is compared with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Latest {
    /// The latest stable version; `None` when there are only
    /// pre-releases.
    pub stable: Option<String>,
    /// The newest pre-release, when it is newer than any stable version.
    pub pre_release: Option<String>,
}

impl Latest {
    /// The latest stable version alone, from a registry that isn't asked
    /// about pre-releases.
    pub fn stable(version: String) -> Self {
        Self {
            stable: Some(version),
            pre_release: None,
        }
    }
}
/// Run `argv` (a `curl` command line for `registry`), and parse what it
/// prints with `parse`. `Ok(None)` when the response carried no version;
/// `Err` when the command is missing or fails (network down, HTTP
/// error, unknown project).
pub fn fetch<T>(
    argv: &[String],
    registry: &str,
    name: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, String> {
    let out = command(&argv[0])
        .args(&argv[1..])
        .output()
        .map_err(|e| format!("running {}: {e}", argv[0]))?;
    if !out.status.success() {
        return Err(format!(
            "{registry} lookup for {name} failed ({} exit {:?})",
            argv[0],
            out.status.code()
        ));
    }
    Ok(parse(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
thread_local! {
    /// A script run with `sh` in place of `curl`, for the tests on this
    /// thread.
    static CURL: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// A command running `program`, or in a test, the stand-in for `curl`.
fn command(program: &str) -> std::process::Command {
    #[cfg(test)]
    if program == "curl"
        && let Some(script) = CURL.with(|c| c.borrow().clone())
    {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg(script);
        return cmd;
    }
    std::process::Command::new(program)
}

/// For this thread's tests, run `script` with `sh` in place of `curl`;
/// it writes its arguments to `args` in the returned directory.
#[cfg(test)]
pub(crate) fn stand_in_curl(script: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("curl");
    let log = dir.path().join("args");
    std::fs::write(
        &path,
        format!("echo \"$*\" > '{}'\n{script}\n", log.display()),
    )
    .unwrap();
    CURL.with(|c| *c.borrow_mut() = Some(path));
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_line(s: &str) -> Option<String> {
        s.lines().next().map(str::to_string)
    }

    #[test]
    fn a_lookup_reads_the_output_or_reports_the_failure() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ok = argv(&["sh", "-c", "echo 1.2"]);
        assert_eq!(fetch(&ok, "PyPI", "x", first_line), Ok(Some("1.2".into())));
        let err = fetch(&argv(&["false"]), "PyPI", "x", first_line).unwrap_err();
        assert_eq!(err, "PyPI lookup for x failed (false exit Some(1))");
        let err = fetch(&argv(&["/nonexistent/curl"]), "PyPI", "x", first_line).unwrap_err();
        assert!(err.starts_with("running /nonexistent/curl"), "{err}");
    }
}
