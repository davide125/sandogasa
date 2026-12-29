// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `meetings` command as it is run, under the tool's own async
//! runtime, which the unit tests of the code below it do without.

use std::process::Command;

#[test]
fn a_meetbot_that_cannot_be_reached_is_an_error_not_a_panic() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sandogasa-hattrack"))
        .args(["--no-defaults", "meetings", "me", "--meeting", "fesco"])
        .args(["--no-fas", "--url", "http://127.0.0.1:9"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .output()
        .unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("meetbot search failed"), "{err}");
}
