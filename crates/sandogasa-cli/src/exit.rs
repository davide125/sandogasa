// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The exit statuses of a command whose status reports what it found,
//! the same in every tool (`docs/exit-status.md`): 0 when it checked and
//! found nothing, [`FINDINGS`], or [`NO_RESULT`].

/// Checked, with findings; the report is on standard output.
pub const FINDINGS: i32 = 1;

/// No result: a query failed, or what was asked about doesn't exist.
/// Clap exits with the same for a wrong command line.
pub const NO_RESULT: i32 = 2;

/// Say on standard error why there is no result, and exit with
/// [`NO_RESULT`]. Standard output has to be empty by then, so that a
/// caller takes nothing on it for a report.
pub fn no_result(error: impl std::fmt::Display) -> ! {
    eprintln!("Error: {error}");
    std::process::exit(NO_RESULT);
}

/// End a check that printed its report: exit with [`FINDINGS`] when it
/// `found` something, and return otherwise.
pub fn after_report(found: bool) {
    if found {
        std::process::exit(FINDINGS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the child of [`statuses_and_output`] is to do.
    const ACTION: &str = "SANDOGASA_EXIT_TEST";

    /// Ends the process, when it is the child that is asked to.
    #[test]
    fn child() {
        match std::env::var(ACTION).as_deref() {
            Ok("no result") => no_result("CBS is down"),
            Ok("found") => after_report(true),
            Ok("clean") => after_report(false),
            _ => {}
        }
    }

    #[test]
    fn statuses_and_output() {
        for (action, status, error) in [
            ("no result", Some(NO_RESULT), "Error: CBS is down\n"),
            ("found", Some(FINDINGS), ""),
            // Returns, for the test to end as any does.
            ("clean", Some(0), ""),
        ] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "exit::tests::child", "--nocapture"])
                .env(ACTION, action)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), status, "{action}");
            assert_eq!(String::from_utf8_lossy(&out.stderr), error, "{action}");
        }
    }
}
