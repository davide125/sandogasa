// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a program that runs `hs-intake` goes by: the exit status, and
//! standard output that is empty when there is no result. `PATH` holds
//! only a stand-in for `fedrq`.

use std::process::Command;

/// A `fedrq` that has `foo` on both branches, `bar` on f44 only, and no
/// branch called `nosuch`. `foo` is the same on both.
const FEDRQ: &str = r#"#!/bin/sh
case "$*" in
  *nosuch*) echo "no such branch" >&2; exit 1 ;;
  *f44*bar) echo "bar = 1.0" ;;
  *foo) echo "foo = 1.0" ;;
esac
"#;

/// Exit status, standard output and standard error of a run.
fn hs_intake(args: &[&str]) -> (Option<i32>, String, String) {
    let dir = tempfile::tempdir().unwrap();
    sandogasa_config::test_support::install_stand_in(&dir.path().join("fedrq"), FEDRQ);
    let out = Command::new(env!("CARGO_BIN_EXE_hs-intake"))
        .arg("--no-defaults")
        .args(args)
        .env("PATH", dir.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn a_verdict_exits_with_0_or_1_and_prints_a_report() {
    let (code, out, err) = hs_intake(&["safe-to-backport", "foo", "c10s", "f44"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, "Backporting foo from f44 to c10s: SAFE\n");

    for json in [&[][..], &["--json"]] {
        let args = [&["safe-to-backport", "bar", "c10s", "f44"], json].concat();
        let (code, out, err) = hs_intake(&args);
        assert_eq!(code, Some(1), "{err}");
        assert!(
            out.contains("Require(s) added — may not be available on c10s"),
            "{out}"
        );
    }
}

#[test]
fn no_result_exits_with_2_and_prints_nothing_on_stdout() {
    for (args, error) in [
        (
            &["safe-to-backport", "typo", "c10s", "f44"][..],
            "no source package typo in f44",
        ),
        (
            &["safe-to-backport", "foo", "nosuch", "f44", "--json"],
            "no such branch",
        ),
        (
            &["compare-provides", "typo", "c10s", "f44"],
            "no source package typo in c10s or f44",
        ),
        (&["safe-to-backport", "foo"], "required arguments"),
    ] {
        let (code, out, err) = hs_intake(args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert_eq!(out, "", "{args:?}");
        assert!(err.contains(error), "{args:?}: {err}");
    }
}
