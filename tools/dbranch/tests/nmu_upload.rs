// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch update --stage upload` for a non-maintainer upload,
//! against stub `rmadison` and `dput`. Each run's `PATH` holds only
//! the stubs and git, so nothing reaches the network or the archive.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CONTROL: &str = "\
Source: libdeflate
Maintainer: Deflate Team <libdeflate@packages.debian.org>
Uploaders: Nick Black <dankamongmen@gmail.com>,
           Andrea Pappacoda <tachi@debian.org>

Package: libdeflate0
Architecture: any
";

/// A libdeflate packaging repository whose top entry is `version`,
/// starting with `first` and signed by `signer`, with its source
/// `.changes` beside it.
fn fixture(version: &str, first: &str, signer: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = &dir.path().join("libdeflate");
    std::fs::create_dir_all(p.join("debian")).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(p)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q", "-b", "fix-ftbfs"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "user.email", "t@x"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://salsa.debian.org/deflate-team/libdeflate.git",
    ]);
    git(&[
        "remote",
        "add",
        "fork",
        "git@salsa.debian.org:michel/libdeflate.git",
    ]);
    std::fs::write(
        p.join("debian/changelog"),
        format!(
            "libdeflate ({version}) unstable; urgency=medium\n\n  * {first}\n  \
             * Fix FTBFS with glibc 2.43 (Closes: #1145454).\n\n \
             -- {signer}  Fri, 13 Nov 2026 21:19:42 +0000\n"
        ),
    )
    .unwrap();
    std::fs::write(p.join("debian/control"), CONTROL).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    // The merge request's head, for the glab stub: this commit, unless
    // a test writes another.
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(p)
        .output()
        .unwrap();
    std::fs::write(dir.path().join("mr-sha"), head.stdout).unwrap();
    std::fs::write(
        dir.path()
            .join(format!("libdeflate_{version}_source.changes")),
        "Files:\n libdeflate_1.25-1.1.dsc\n",
    )
    .unwrap();
    dir
}

/// The libdeflate NMU as it was prepared for #1145454.
fn nmu() -> tempfile::TempDir {
    fixture(
        "1.25-1.1",
        "Non-maintainer upload.",
        "Michel Lind <michel@michel-slm.name>",
    )
}

/// The tags `bts status` reports for #1145454 unless a test says
/// otherwise.
const TAGS: &str = "patch";

/// Stub `rmadison` (knowing libdeflate), `dput`, `bts` (answering
/// `status` with the tags in `state/tags`, or [`TAGS`]), `glab` (with
/// one open merge request, !7, in the team project) and `xdg-email`,
/// recording the writes, plus git.
fn stubs(state: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let calls = state.join("calls");
    let calls = calls.display();
    let tags = state.join("tags");
    let tags = tags.display();
    let sha = state.join("mr-sha");
    let sha = sha.display();
    let state = state.display();
    let tools = [
        (
            "bts",
            format!(
                "[ -e {state}/bts-fail ] && exit 2\n\
                 t='{TAGS}'; [ -e {tags} ] && read -r t < {tags}\n\
                 printf 'bug_num\\t1145454\\ntags\\t%s\\n' \"$t\""
            ),
        ),
        (
            "glab",
            format!(
                "case \"$*\" in *'mr list'*) [ -e {state}/glab-list-fail ] && exit 1 ;; esac\n\
                 case \"$*\" in *'mr note'*) [ -e {state}/glab-note-fail ] && exit 1 ;; esac\n\
                 case \"$*\" in\n\
                 *'mr list'*deflate-team*) read -r sha < {sha}; printf '%s%s%s' \
                 '[{{\"iid\": 7, \"web_url\": \"https://salsa.debian.org/deflate-team/libdeflate/-/merge_requests/7\", \"sha\": \"' \
                 \"$sha\" '\"}}]'; echo 'a glab notice' >&2 ;;\n\
                 *'mr list'*) printf '[]' ;;\n\
                 *'api '*notes*) if [ -e {state}/mr-noted ]; then printf '%s' \
                 '[{{\"body\": \"Uploaded as a non-maintainer upload of libdeflate 1.25-1.1 to DELAYED/2.\"}}]'; \
                 else printf '[]'; fi ;;\n\
                 *'note --help'*) [ -e {state}/glab-old ] && exit 0; \
                 printf '  COMMANDS\\n    create [<id>] [--flags]  Create a comment\\n' ;;\n\
                 *) echo \"glab $*\" >> {calls} ;;\n\
                 esac"
            ),
        ),
        ("xdg-email", format!("echo \"xdg-email $*\" >> {calls}")),
        // ftp-master's deferred status: libdeflate 1.25-1.1 in the
        // queue, unless a test empties it or makes the fetch fail.
        (
            "curl",
            format!(
                "[ -e {state}/curl-fail ] && exit 7\n\
                 [ -e {state}/queue-empty ] && exit 0\n\
                 printf 'Changes-file: libdeflate_1.25-1.1_source.changes\\n\
                 Delayed-Until: 2026-12-03 11:53:05\\nDelay-Remaining: 1 days 23:57\\n\
                 Source: libdeflate\\nVersion: 1.25-1.1\\n'"
            ),
        ),
        (
            "rmadison",
            "printf 'libdeflate | 1.25-1 | unstable | source\\n\
             libdeflate0 | 1.25-1 | unstable | amd64\\n'"
                .to_string(),
        ),
        ("dput", format!("echo \"dput $*\" >> {calls}")),
    ];
    for (name, body) in tools {
        let path = dir.path().join(name);
        sandogasa_config::test_support::install_stand_in(&path, &format!("#!/bin/sh\n{body}\n"));
    }
    std::os::unix::fs::symlink(which("git"), dir.path().join("git")).unwrap();
    dir
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// Run `dbranch update --stage upload` with `extra` arguments (an
/// explicit `--upload-target`, or `--dry-run`, keeps the run off the
/// Debian-host check), returning success, the output and the calls.
fn upload(dir: &tempfile::TempDir, extra: &[&str]) -> (bool, String, String) {
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "update", "--stage", "upload"])
        .args(extra)
        .current_dir(dir.path().join("libdeflate"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text, calls)
}

const CHANGES: &str = "../libdeflate_1.25-1.1_source.changes";

#[test]
fn an_nmu_goes_to_delayed_and_prints_the_bug_steps() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "2"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "libdeflate 1.25-1.1 is a non-maintainer upload: michel@michel-slm.name \
             is not in Maintainer or Uploaders"
        ),
        "{out}"
    );
    assert!(!out.contains("not an NMU version"), "{out}");
    assert!(!out.contains("should start with"), "{out}");
    assert_eq!(
        calls.trim(),
        format!("dput --delayed 2 ftp-master {CHANGES}")
    );
    // No terminal: the mail and the merge request note are printed,
    // neither sent.
    assert!(out.contains("Send this mail"), "{out}");
    assert!(out.contains("To: 1145454@bugs.debian.org"), "{out}");
    assert!(
        out.contains("Subject: libdeflate 1.25-1.1 uploaded to DELAYED/2"),
        "{out}"
    );
    assert!(out.contains("Control: tag -1 + pending"), "{out}");
    assert!(
        out.contains(
            "Note for https://salsa.debian.org/deflate-team/libdeflate/-/merge_requests/7"
        ),
        "{out}"
    );
    assert!(out.contains("glab mr note create 7 -R"), "{out}");
}

#[test]
fn yes_posts_the_merge_request_note_but_mails_nothing_without_a_terminal() {
    let dir = nmu();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        calls[1],
        "glab mr note create 7 -R https://salsa.debian.org/deflate-team/libdeflate.git -m \
         Uploaded as a non-maintainer upload of libdeflate 1.25-1.1 to DELAYED/2, \
         closing https://bugs.debian.org/1145454."
    );
    assert!(out.contains("Send this mail"), "{out}");
}

#[test]
fn a_bug_tagged_pending_already_gets_no_mail() {
    let dir = nmu();
    std::fs::write(dir.path().join("tags"), "patch pending\n").unwrap();
    let (ok, out, _) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "2"]);
    assert!(ok, "{out}");
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(
        out.contains("#1145454 is tagged pending already; no mail needed"),
        "{out}"
    );
    assert!(out.contains("Note for https://"), "{out}");
}

#[test]
fn an_nmu_without_a_delay_and_no_terminal_is_refused() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(!ok);
    assert!(
        out.contains("--delayed none to upload with no delay"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn delayed_none_uploads_an_nmu_straight_away() {
    let dir = nmu();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "none"],
    );
    assert!(ok, "{out}");
    assert_eq!(calls.trim(), format!("dput ftp-master {CHANGES}"));
    // In the archive already: no DELAYED mail, only the note.
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(!out.contains("DELAYED/"), "{out}");
    assert!(
        out.contains("non-maintainer upload of libdeflate 1.25-1.1, closing"),
        "{out}"
    );
}

#[test]
fn a_dry_run_notes_the_question_it_would_ask() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--dry-run"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("a real run asks how long the NMU waits"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");

    let (ok, out, _) = upload(&dir, &["--dry-run", "--delayed", "5"]);
    assert!(ok, "{out}");
    assert!(out.contains("glab mr list -R"), "{out}");
    assert!(out.contains("glab mr note create '<iid>' -R"), "{out}");
    assert!(
        out.contains(&format!("dput --delayed 5 {CHANGES}")),
        "{out}"
    );
}

#[test]
fn a_maintainer_upload_can_still_be_delayed() {
    let dir = fixture(
        "1.25-2",
        "Fix FTBFS.",
        "Andrea Pappacoda <tachi@debian.org>",
    );
    let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "3"]);
    assert!(ok, "{out}");
    assert!(!out.contains("non-maintainer"), "{out}");
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(!out.contains("Note for"), "{out}");
    assert!(
        calls.contains("dput --delayed 3 ftp-master ../libdeflate_1.25-2_source.changes"),
        "{calls}"
    );
}

#[test]
fn delayed_needs_the_archive() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--upload-target", "mentors", "--delayed", "2"]);
    assert!(!ok);
    assert!(
        out.contains("DELAYED queue, which this destination does not have"),
        "{out}"
    );
    assert!(calls.is_empty(), "{calls}");
}

#[test]
fn an_nmu_that_does_not_look_like_one_is_warned_about() {
    let dir = fixture(
        "1.25-2",
        "Fix FTBFS.",
        "Michel Lind <michel@michel-slm.name>",
    );
    let (ok, out, _) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "2"]);
    assert!(ok, "{out}");
    assert!(out.contains("1.25-2 is not an NMU version"), "{out}");
    assert!(out.contains("\"* Non-maintainer upload.\""), "{out}");
}

#[test]
fn an_nmu_to_mentors_needs_no_delay_and_gets_no_bug_steps() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--upload-target", "mentors"]);
    assert!(ok, "{out}");
    assert!(out.contains("non-maintainer upload"), "{out}");
    assert_eq!(calls.trim(), format!("dput mentors {CHANGES}"));
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(!out.contains("Note for"), "{out}");
}

#[test]
fn a_team_upload_is_not_treated_as_an_nmu() {
    let dir = fixture("1.25-2", "Team upload.", "Someone <member@x>");
    let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(ok, "{out}");
    assert!(!out.contains("non-maintainer"), "{out}");
    assert!(calls.contains("dput ftp-master"), "{calls}");
}

#[test]
fn delayed_without_the_upload_stage_is_warned_about() {
    let dir = nmu();
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "update",
            "--stage",
            "lint",
            "--dry-run",
            "--delayed",
            "2",
        ])
        .current_dir(dir.path().join("libdeflate"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("--delayed applies to the upload and notify stages"),
        "{text}"
    );
}

#[test]
fn another_forks_merge_request_of_the_same_name_is_left_alone() {
    let dir = nmu();
    std::fs::write(
        dir.path().join("mr-sha"),
        "0123456789abcdef0123456789abcdef01234567\n",
    )
    .unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(!out.contains("Note for"), "{out}");
    assert!(out.contains("left out https://salsa.debian.org/"), "{out}");
    assert!(!calls.contains("glab mr note"), "{calls}");
}

#[test]
fn failed_queries_and_posts_are_warnings_not_failures() {
    let dir = nmu();
    for flag in ["bts-fail", "glab-note-fail"] {
        std::fs::write(dir.path().join(flag), "").unwrap();
    }
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(out.contains("bts status failed (exit 2)"), "{out}");
    // The tags are unknown, so the mail is offered anyway.
    assert!(out.contains("Send this mail"), "{out}");
    assert!(out.contains("posting the note on https://"), "{out}");

    std::fs::write(dir.path().join("glab-list-fail"), "").unwrap();
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("glab mr list failed for deflate-team/libdeflate"),
        "{out}"
    );
    assert!(!out.contains("Note for"), "{out}");
}

#[test]
fn notify_alone_does_the_follow_up_for_an_earlier_upload() {
    let dir = nmu();
    let bin = stubs(dir.path());
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "update",
            "--stage",
            "notify",
            "--upload-target",
            "ftp-master",
            "--delayed",
            "2",
            "--yes",
        ])
        .current_dir(dir.path().join("libdeflate"))
        .env("PATH", bin.path())
        .env("HOME", dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
    // Nothing uploaded; the mail and the note follow all the same.
    assert!(!calls.contains("dput"), "{calls}");
    assert!(text.contains("Send this mail"), "{text}");
    assert!(calls.contains("glab mr note create 7"), "{calls}");
}

#[test]
fn notify_waits_until_the_upload_is_in_the_delayed_queue() {
    let dir = nmu();
    std::fs::write(dir.path().join("queue-empty"), "").unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("is not in ftp-master's DELAYED queue"),
        "{out}"
    );
    assert!(
        out.contains("run --stage notify once it is listed"),
        "{out}"
    );
    assert!(!out.contains("Send this mail"), "{out}");
    // The merge request note doesn't wait on the queue.
    assert!(calls.contains("glab mr note create 7"), "{calls}");

    // Listed: it says until when, and goes ahead.
    std::fs::remove_file(dir.path().join("queue-empty")).unwrap();
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("in the DELAYED queue until 2026-12-03 11:53:05\n"),
        "{out}"
    );
    assert!(out.contains("Send this mail"), "{out}");

    // Unknown: it warns and goes ahead.
    std::fs::write(dir.path().join("curl-fail"), "").unwrap();
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("fetching the DELAYED queue failed (exit 7)"),
        "{out}"
    );
    assert!(out.contains("Send this mail"), "{out}");
}

#[test]
fn an_older_glab_gets_the_note_without_create() {
    let dir = nmu();
    std::fs::write(dir.path().join("glab-old"), "").unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(calls.contains("glab mr note 7 -R"), "{calls}");
    assert!(!calls.contains("note create"), "{calls}");
}

#[test]
fn a_merge_request_with_the_note_already_is_not_noted_again() {
    let dir = nmu();
    std::fs::write(dir.path().join("mr-noted"), "").unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("merge_requests/7 has a note on this upload already"),
        "{out}"
    );
    assert!(!calls.contains("glab mr note"), "{calls}");
}
