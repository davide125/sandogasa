// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a program that runs `hs-relmon`'s checks goes by: an exit status
//! of 2, and empty standard output, when there is no result.

use std::process::Command;

/// Exit status, standard output and standard error of a run that can't
/// reach CBS: its requests go to a proxy that isn't there.
fn without_cbs(args: &[&str]) -> (Option<i32>, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_hs-relmon"))
        .arg("--no-defaults")
        .args(args)
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("https_proxy", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn a_check_that_could_not_be_made_exits_with_2_and_prints_nothing_on_stdout() {
    for check in ["dupe-subpkgs", "file-conflicts"] {
        for (args, error) in [
            (&[check, "--json"][..], "HTTP error"),
            (&[check, "--release", "11"], "unknown release '11'"),
            (&[check, "--nosuch"], "--nosuch"),
        ] {
            let (code, out, err) = without_cbs(args);
            assert_eq!(code, Some(2), "{args:?}: {err}");
            assert_eq!(out, "", "{args:?}");
            assert!(err.contains(error), "{args:?}: {err}");
        }
    }
}
