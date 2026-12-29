// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a program that runs `hs-intake` goes by: the exit status,
//! standard output that is empty when there is no result, and the
//! `--json-file`. `PATH` holds only a stand-in for `fedrq`.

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

#[test]
fn json_file_holds_what_json_prints_and_the_report_is_still_printed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("out.json");
    let path = file.to_str().unwrap();
    for (srpm, status) in [("foo", 0), ("bar", 1)] {
        let check = ["safe-to-backport", srpm, "c10s", "f44"];
        let (_, report, _) = hs_intake(&check);
        let (_, json, _) = hs_intake(&[&check[..], &["--json"]].concat());
        // Longer than any result, so a file not replaced would show.
        std::fs::write(&file, "x".repeat(1 << 16)).unwrap();
        let (code, out, err) = hs_intake(&[&check[..], &["--json-file", path]].concat());
        assert_eq!(code, Some(status), "{err}");
        assert_eq!(out, report);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), json);
    }

    // No result: the older one stays, and the status says not to read it.
    let older = std::fs::read_to_string(&file).unwrap();
    let (code, out, err) = hs_intake(&[
        "safe-to-backport",
        "typo",
        "c10s",
        "f44",
        "--json-file",
        path,
    ]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), older);

    // A path that can't be written fails before the branch is queried.
    let (code, out, err) = hs_intake(&[
        "safe-to-backport",
        "foo",
        "nosuch",
        "f44",
        "--json-file",
        dir.path().join("missing/out.json").to_str().unwrap(),
    ]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(
        err.contains("cannot write") && !err.contains("no such branch"),
        "{err}"
    );

    // A full disk: no result, but the report is not lost.
    let (_, report, _) = hs_intake(&["safe-to-backport", "bar", "c10s", "f44"]);
    let full = [
        "safe-to-backport",
        "bar",
        "c10s",
        "f44",
        "--json-file",
        "/dev/full",
    ];
    let (code, out, err) = hs_intake(&full);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(
        err.starts_with(&report) && err.contains("cannot write /dev/full"),
        "{err}"
    );
}
