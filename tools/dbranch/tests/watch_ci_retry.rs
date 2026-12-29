// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch watch-ci` on a pipeline whose jobs failed on the CI
//! infrastructure (salsa's runners, 2026-12-23), against a stub `glab`
//! that serves the pipeline and its jobs and records retries. Each
//! run's `PATH` holds only the stubs, git and the few tools the stub
//! runs.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The pipeline, failed until a job is retried, then passed.
const FAILED: &str = r#"[{"id": 1246279, "status": "failed",
    "web_url": "https://salsa.debian.org/michel/archlinux-keyring/-/pipelines/1246279"}]"#;
const PASSED: &str = r#"[{"id": 1246279, "status": "success",
    "web_url": "https://salsa.debian.org/michel/archlinux-keyring/-/pipelines/1246279"}]"#;

/// Its jobs: lintian failed on the runner (an image it could not
/// pull), build source passed. Retried, lintian gets a new id.
const JOBS_FAILED: &str = r#"[
    {"id": 10905398, "name": "lintian", "stage": "test", "status": "failed",
     "failure_reason": "runner_system_failure", "allow_failure": false},
    {"id": 10905362, "name": "build source", "stage": "build", "status": "success",
     "failure_reason": null, "allow_failure": false}
]"#;
const JOBS_PASSED: &str = r#"[
    {"id": 10905420, "name": "lintian", "stage": "test", "status": "success",
     "failure_reason": null, "allow_failure": false},
    {"id": 10905362, "name": "build source", "stage": "build", "status": "success",
     "failure_reason": null, "allow_failure": false}
]"#;

/// The jobs of distribution-gpg-keys' pipeline 1246361 (2026-12-23),
/// with `script-failure` set: both build jobs failed in their scripts,
/// `build source` because salsa cut off its `gbp pull`, `build` here
/// because of the build itself.
const JOBS_SCRIPT: &str = r#"[
    {"id": 10906072, "name": "build source", "stage": "build", "status": "failed",
     "failure_reason": "script_failure", "allow_failure": false},
    {"id": 10906070, "name": "build", "stage": "build", "status": "failed",
     "failure_reason": "script_failure", "allow_failure": false},
    {"id": 10906074, "name": "test-build-any", "stage": "test", "status": "success",
     "failure_reason": null, "allow_failure": false}
]"#;

/// A stub `glab`: `auth status` passes; `ci list` fails once if
/// `state/list-fail` exists (removing it), then serves the pipeline,
/// as running once a retry was tried if `state/then-running` exists
/// (its jobs as retried too, with `state/by-hand`);
/// `api …/jobs` serves its jobs (`JOBS_SCRIPT` if `state/script-failure`
/// exists) and `api …/trace` a job's log, salsa's 504 for 10906072 and
/// a build error for any other; `ci retry` is recorded in
/// `state/calls` and, unless `state/retry-fail` exists (removed, and
/// answered with salsa's 503), marks the pipeline retried.
fn stubs(state: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let s = state.display();
    let write = |name: &str, body: &str| std::fs::write(state.join(name), body).unwrap();
    write("failed.json", FAILED);
    write("passed.json", PASSED);
    write("running.json", &FAILED.replace("failed", "running"));
    write("jobs-failed.json", JOBS_FAILED);
    write("jobs-passed.json", JOBS_PASSED);
    write("jobs-script.json", JOBS_SCRIPT);
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/salsa-gbp-pull-504.log"),
        state.join("trace-504.log"),
    )
    .unwrap();
    let glab = format!(
        "#!/bin/sh\n\
         case \"$*\" in\n\
         '--version'|'auth status'*) exit 0 ;;\n\
         'ci list'*) if [ -e {s}/list-denied ]; then echo 'glab: HTTP 401 Unauthorized' >&2; \
         exit 1; fi\n\
           if [ -e {s}/list-fail ]; then rm {s}/list-fail; \
         echo 'glab: HTTP 503' >&2; exit 1; fi\n\
           if [ -e {s}/then-running ] && [ -e {s}/calls ]; then cat {s}/running.json; \
         elif [ -e {s}/retried ]; then cat {s}/passed.json; else cat {s}/failed.json; fi ;;\n\
         'api '*/10906072/trace) cat {s}/trace-504.log ;;\n\
         'api '*/trace) echo 'make: *** [Makefile:12: all] Error 2' ;;\n\
         'api '*jobs*) if [ -e {s}/retried ] || {{ [ -e {s}/by-hand ] && [ -e {s}/calls ]; }}; \
         then cat {s}/jobs-passed.json; \
         elif [ -e {s}/script-failure ]; then cat {s}/jobs-script.json; \
         else cat {s}/jobs-failed.json; fi ;;\n\
         'ci retry'*) echo \"glab $*\" >> {s}/calls; if [ -e {s}/retry-fail ]; then \
         rm {s}/retry-fail; printf 'ERROR\\n\\n  POST https://salsa.debian.org/api/v4/\
         projects/michel%%2Farchlinux-keyring/jobs/10905398/retry: 503 failed to parse\\n  \
         Reason: origin overloaded (queue timeout, salsa_godard)\\n  .\\n' >&2; exit 1; fi\n\
           touch {s}/retried ;;\n\
         *) echo \"unexpected: glab $*\" >&2; exit 2 ;;\n\
         esac\n"
    );
    let path = dir.path().join("glab");
    sandogasa_config::test_support::install_stand_in(&path, &glab);
    for tool in ["cat", "git", "rm", "touch"] {
        std::os::unix::fs::symlink(which(tool), dir.path().join(tool)).unwrap();
    }
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A package checkout on `main`, with salsa as its only remote.
fn package() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q", "-b", "main"]);
    git(p, &["config", "user.name", "Test"]);
    git(p, &["config", "user.email", "test@example.com"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    std::fs::create_dir(p.join("debian")).unwrap();
    std::fs::write(
        p.join("debian/changelog"),
        "archlinux-keyring (0~20261204-1) unstable\n",
    )
    .unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-q", "-m", "init"]);
    git(
        p,
        &[
            "remote",
            "add",
            "origin",
            "git@salsa.debian.org:michel/archlinux-keyring.git",
        ],
    );
    dir
}

/// Run `dbranch watch-ci` with `args`, returning success, the output
/// and the recorded retries.
fn watch(args: &[&str]) -> (bool, String, String) {
    watch_with(args, &[])
}

fn watch_with(args: &[&str], fail_once: &[&str]) -> (bool, String, String) {
    let repo = package();
    let state = tempfile::tempdir().unwrap();
    for flag in fail_once {
        std::fs::write(state.path().join(flag), "").unwrap();
    }
    let bin = stubs(state.path());
    // The watch's time is up from the start, to see where it stops.
    let time_up = fail_once.contains(&"then-running");
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .envs(time_up.then_some(("DBRANCH_TEST_NO_WATCH_TIME", "1")))
        .args(["--no-defaults", "watch-ci"])
        .args(args)
        .current_dir(repo.path())
        .env("PATH", bin.path())
        .env("HOME", state.path())
        .env("XDG_CONFIG_HOME", state.path())
        .env("NO_COLOR", "1")
        .env("DBRANCH_TEST_NO_BACKOFF", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let calls = std::fs::read_to_string(state.path().join("calls")).unwrap_or_default();
    (out.status.success(), text, calls)
}

#[test]
fn without_a_terminal_a_runner_failure_is_named_with_its_retry_command() {
    let (ok, out, calls) = watch(&[]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("  ✗ lintian (test) — failed (runner_system_failure)"),
        "{out}"
    );
    assert!(
        out.contains(
            "these jobs failed on the CI infrastructure, not in what they build or test:\n  \
             lintian (runner_system_failure)\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "$ glab ci retry 10905398 -R 'git@salsa.debian.org:michel/archlinux-keyring.git'"
        ),
        "{out}"
    );
    assert!(out.contains("CI pipeline 1246279 (failed)"), "{out}");
    assert_eq!(calls, "", "nothing retried without a terminal or --yes");
}

#[test]
fn with_yes_a_runner_failure_is_retried_and_the_watch_goes_on() {
    let (ok, out, calls) = watch(&["--yes"]);
    assert!(ok, "{out}");
    assert_eq!(
        calls,
        "glab ci retry 10905398 -R git@salsa.debian.org:michel/archlinux-keyring.git\n"
    );
    assert!(out.contains("pipeline 1246279 for "), "{out}");
    assert!(out.contains(": success"), "{out}");
    assert!(out.contains("  ✓ lintian (test)"), "{out}");
}

#[test]
fn a_failed_poll_is_polled_again() {
    let (ok, out, _) = watch_with(&[], &["list-fail"]);
    assert!(
        out.contains("failed (1 of 5 in a row), polling again in 0s: glab: HTTP 503"),
        "{out}"
    );
    assert!(!ok, "{out}");
    assert!(out.contains("CI pipeline 1246279 (failed)"), "{out}");
}

#[test]
fn a_retry_the_api_refused_is_offered_again() {
    let (ok, out, calls) = watch_with(&["--yes"], &["retry-fail"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "could not retry lintian: POST https://salsa.debian.org/api/v4/projects/\
             michel%2Farchlinux-keyring/jobs/10905398/retry: 503 failed to parse; \
             Reason: origin overloaded (queue timeout, salsa_godard)\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "pipeline 1246279: the GitLab API is failing; retrying again in 0s:\n  lintian\n"
        ),
        "{out}"
    );
    let retry = "glab ci retry 10905398 -R git@salsa.debian.org:michel/archlinux-keyring.git\n";
    assert_eq!(calls, format!("{retry}{retry}"));
    assert!(out.contains("  ✓ lintian (test)"), "{out}");
}

#[test]
fn the_time_cap_holds_while_a_refused_retry_waits_for_the_pipeline() {
    // The retry is refused, then another job runs on and on.
    let (ok, out, calls) = watch_with(&["--yes"], &["retry-fail", "then-running"]);
    // Not a pass, which would let an upload go on.
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "are still failed; retry them, then run dbranch watch-ci:
  lintian
"
        ),
        "{out}"
    );
    assert!(
        out.contains("giving up watching pipeline 1246279 after the time cap (still running)"),
        "{out}"
    );
    assert_eq!(calls.matches("ci retry").count(), 1, "{calls}");
}

#[test]
fn a_refused_retry_done_by_hand_since_is_no_failure_at_the_time_cap() {
    let (ok, out, _) = watch_with(&["--yes"], &["retry-fail", "then-running", "by-hand"]);
    assert!(ok, "{out}");
    assert!(out.contains("giving up watching pipeline 1246279"), "{out}");
}

#[test]
fn an_error_that_is_not_temporary_ends_the_watch_at_once() {
    let (ok, out, _) = watch_with(&[], &["list-denied"]);
    assert!(!ok, "{out}");
    assert!(out.contains("failed: glab: HTTP 401 Unauthorized"), "{out}");
    assert!(!out.contains("polling again"), "{out}");
}

#[test]
fn with_yes_a_script_that_salsa_failed_is_retried_and_a_build_failure_is_not() {
    let (ok, out, calls) = watch_with(&["--yes"], &["script-failure"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "pipeline 1246279: reading the logs of 2 job(s) that failed in their scripts, \
             for a failure on salsa or the network"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "these jobs failed on the CI infrastructure, not in what they build or test:\n  \
             build source (script_failure: gbp:error: Error running git fetch: error: RPC \
             failed; HTTP 504 curl 22 The requested URL returned error: 504)\n"
        ),
        "{out}"
    );
    assert!(out.contains("  build (script_failure)\n"), "{out}");
    assert_eq!(
        calls,
        "glab ci retry 10906072 -R git@salsa.debian.org:michel/archlinux-keyring.git\n"
    );
}

#[test]
fn without_a_terminal_a_script_that_salsa_failed_is_named_with_its_retry_command() {
    let (ok, out, calls) = watch_with(&[], &["script-failure"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "$ glab ci retry 10906072 -R 'git@salsa.debian.org:michel/archlinux-keyring.git'"
        ),
        "{out}"
    );
    assert!(!out.contains("glab ci retry 10906070"), "{out}");
    assert_eq!(calls, "");
}
