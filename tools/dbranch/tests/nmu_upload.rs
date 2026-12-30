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
             -- {signer}  Fri, 13 Nov 2026 21:19:42 +0000\n\n\
             libdeflate (1.25-1) unstable; urgency=low\n\n  * New upstream version 1.25\n\n \
             -- A Maintainer <maintainer@example.org>  Sat, 30 May 2026 09:17:44 +0100\n"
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
    std::fs::write(dir.path().join(format!("libdeflate_{version}.dsc")), "").unwrap();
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
                 s=serious; [ -e {state}/severity ] && read -r s < {state}/severity\n\
                 printf 'bug_num\\t1145454\\nseverity\\t%s\\ndate\\t1787653024\\n\
                 tags\\t%s\\noriginator\\tR <r@example.org>\\n' \"$s\" \"$t\"\n\
                 [ -e {state}/done ] && printf 'done\\tR <r@example.org>\\n'\n\
                 [ -e {state}/merged ] && printf 'mergedwith\\t2\\n\\nbug_num\\t2\\n\
                 severity\\tserious\\ndate\\t1787653024\\nmergedwith\\t1145454\\n'; exit 0"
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
        // The bug's log, with the reporter's message alone; else
        // ftp-master's deferred status: libdeflate 1.25-1.1 in the
        // queue, unless a test empties it or makes the fetch fail.
        (
            "curl",
            format!(
                "case \"$*\" in *bugreport.cgi*)\n\
                 [ -e {state}/log-timeout ] && exit 124\n\
                 [ -e {state}/log-fail ] && {{ printf '\\n-- end of bug log, curl exit 22\\n'; exit 22; }}\n\
                 printf 'From r@example.org Tue Aug 25 10:15:28 2026\\n\
                 From: R <r@example.org>\\n\\nIt fails.\\n'\n\
                 [ -e {state}/diff-sent ] && printf '\\nFrom m@example.org Fri Nov 13 22:06:39 2026\\n\
                 From: Michel Lind <m@example.org>\\n\
                 Subject: libdeflate: diff for NMU version 1.25-1.1\\n\\nHello.\\n'\n\
                 [ -e {state}/accepted ] && printf '\\nFrom f@example.org Thu Dec  3 21:46:03 2026\\n\
                 From: Debian FTP Masters <f@example.org>\\n\
                 Subject: Bug#1145454: fixed in libdeflate 1.25-1.1\\n\\nHello.\\n'\n\
                 printf '\\n-- end of bug log, curl exit 0\\n'\n\
                 exit 0 ;; esac\n\
                 [ -e {state}/curl-fail ] && exit 7\n\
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
        // The replaced version, as `debsnap -d <dir> <package> <version>`
        // puts it in <dir>.
        (
            "debsnap",
            format!(
                "[ -e {state}/debsnap-fail ] && exit 2\n\
                 [ -e {state}/no-snapshot-$4 ] && {{ echo 'debsnap: No matching versions found' >&2; exit 2; }}\n\
                 mkdir \"$2\" && : > \"$2/$3_$4.dsc\"\n\
                 [ -e {state}/debsnap-partial ] && printf \
                 'Checksums-Sha256:\\n aa 1 gone.tar.xz\\n' > \"$2/$3_$4.dsc\"; exit 0"
            ),
        ),
        // Names what it compares, with a byte that isn't UTF-8.
        (
            "debdiff",
            format!(
                "[ -e {state}/debdiff-fail ] && exit 255\n\
                 [ -e {state}/debdiff-same ] && exit 0\n\
                 how=; if [ \"$1\" = --apply-patches ]; then \
                 [ -e {state}/debdiff-apply-fail ] && {{ echo partial; exit 255; }}; how=\"$1 $3\"; shift 3; fi\n\
                 [ -e \"$1\" ] && [ -e \"$2\" ] || exit 2\n\
                 [ -n \"$how\" ] && printf '%s\\n' \"$how\" \
                 'diff -Nru l-1/debian/patches/series l-1/debian/patches/series' \
                 '@@ -0,0 +1 @@' '+debian-changes' 'diff -Nru l-1/f l-1/f'\n\
                 [ -z \"$how\" ] && [ -e {state}/generated ] && \
                 echo 'diff -Nru l-1/debian/patches/debian-changes l-1/debian/patches/debian-changes'\n\
                 printf '\\351 %s %s\\n' \"$1\" \"$2\"; exit 1"
            ),
        ),
        // dput-ng's, told by its imports without running it.
        (
            "dcut",
            format!("echo \"dcut $*\" >> {calls}\n: import dput.command"),
        ),
    ];
    for (name, body) in tools {
        let path = dir.path().join(name);
        sandogasa_config::test_support::install_stand_in(&path, &format!("#!/bin/sh\n{body}\n"));
    }
    // A curl that is there but can't be started.
    if Path::new(&format!("{state}/curl-unrunnable")).exists() {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
        std::fs::set_permissions(dir.path().join("curl"), mode).unwrap();
    }
    for tool in ["git", "mkdir", "mv", "timeout"] {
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

/// Where the NMU's diff is written, beside the repository.
const DIFF: &str = "libdeflate-1.25-1.1-nmu.diff";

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
        out.contains("Subject: libdeflate: diff for NMU version 1.25-1.1"),
        "{out}"
    );
    assert!(out.contains("Control: tag -1 + pending"), "{out}");
    assert!(out.contains("on 2026-12-03 unless"), "{out}");
    // With the diff from the version it replaces, byte for byte.
    let diff = dir.path().join(DIFF);
    assert!(
        out.contains(&format!(
            "Attach: {}",
            diff.canonicalize().unwrap().display()
        )),
        "{out}"
    );
    let diff = std::fs::read(diff).unwrap();
    assert!(diff.starts_with(b"\xe9 "), "{diff:?}");
    let diff = String::from_utf8_lossy(&diff);
    assert!(diff.contains("/old/libdeflate_1.25-1.dsc "), "{diff}");
    assert!(diff.contains("/libdeflate_1.25-1.1.dsc\n"), "{diff}");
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
fn a_bug_gets_only_what_it_lacks() {
    let args = ["--upload-target", "ftp-master", "--delayed", "2"];
    let dir = nmu();
    // Tagged pending, without the diff.
    std::fs::write(dir.path().join("tags"), "pending\n").unwrap();
    let (ok, out, _) = upload(&dir, &args);
    assert!(ok, "{out}");
    assert!(out.contains("Control: tag -1 + patch\n"), "{out}");
    assert!(out.contains("Attach: "), "{out}");
    std::fs::remove_file(dir.path().join(DIFF)).unwrap();

    // Both: nothing to send, and no diff to make.
    std::fs::write(dir.path().join("diff-sent"), "").unwrap();
    let (ok, out, _) = upload(&dir, &args);
    assert!(ok, "{out}");
    assert!(
        out.contains("#1145454 has the diff of libdeflate 1.25-1.1 already, sent 2026-11-13"),
        "{out}"
    );
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(!dir.path().join(DIFF).exists());
    assert!(out.contains("Note for https://"), "{out}");

    // The diff, but no word of the delay.
    std::fs::write(dir.path().join("tags"), "patch\n").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(
        out.contains("Subject: libdeflate 1.25-1.1 uploaded to DELAYED/2"),
        "{out}"
    );
    assert!(out.contains("Control: tag -1 + pending\n"), "{out}");
    assert!(!out.contains("Attach: "), "{out}");

    // Closed: its fix is in the archive, with nothing to wait for.
    std::fs::write(dir.path().join("done"), "").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(!out.contains("Send this mail"), "{out}");
    // The diff is still worth having, without touching the tags.
    std::fs::remove_file(dir.path().join("diff-sent")).unwrap();
    std::fs::write(dir.path().join("tags"), "ftbfs\n").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(out.contains("Attach: "), "{out}");
    assert!(!out.contains("Control:"), "{out}");
    std::fs::remove_file(dir.path().join("done")).unwrap();

    // Tagged pending, and no telling what else: left to the packager.
    std::fs::write(dir.path().join("tags"), "pending\n").unwrap();
    std::fs::write(dir.path().join("log-fail"), "").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(
        out.contains("check whether #1145454 has the diff of libdeflate 1.25-1.1"),
        "{out}"
    );
    assert!(!out.contains("Send this mail"), "{out}");
}

#[test]
fn a_package_with_changes_in_git_gets_a_diff_of_its_files() {
    let args = ["--upload-target", "ftp-master", "--delayed", "2"];
    let dir = nmu();
    let diff = || {
        let bytes = std::fs::read(dir.path().join(DIFF)).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let (_, out, _) = upload(&dir, &args);
    assert!(!out.contains("changes to the files themselves"), "{out}");
    assert!(!diff().contains("--apply-patches"), "{}", diff());

    std::fs::write(dir.path().join("generated"), "").unwrap();
    let (ok, out, _) = upload(&dir, &args);
    assert!(ok, "{out}");
    assert!(out.contains("changes to the files"), "{out}");
    let made = diff();
    assert!(
        made.starts_with("--apply-patches debian-changes\n"),
        "{made}"
    );
    assert!(!made.contains("debian/patches"), "{made}");

    // The other one is better than none.
    std::fs::write(dir.path().join("debdiff-apply-fail"), "").unwrap();
    let (ok, out, _) = upload(&dir, &args);
    assert!(ok, "{out}");
    assert!(out.contains("debdiff --apply-patches failed"), "{out}");
    assert!(!out.contains("changes to the files"), "{out}");
    assert!(out.contains("Attach: "), "{out}");
    assert!(diff().starts_with("diff -Nru"), "{}", diff());
}

#[test]
fn a_diff_that_cannot_be_made_leaves_the_rest_of_the_mail() {
    let args = ["--upload-target", "ftp-master", "--delayed", "2"];
    let dir = nmu();
    let without = |why: &str| {
        let (ok, out, _) = upload(&dir, &args);
        assert!(ok, "{out}");
        assert!(out.contains(why), "{out}");
        assert!(out.contains("Control: tag -1 + pending\n"), "{out}");
        assert!(!out.contains("Attach: "), "{out}");
        assert!(!dir.path().join(DIFF).exists());
    };
    let flag = |name: &str| dir.path().join(name);
    std::fs::write(flag("debdiff-fail"), "").unwrap();
    without("debdiff failed (exit 255)");
    std::fs::remove_file(flag("debdiff-fail")).unwrap();
    std::fs::write(flag("debdiff-same"), "").unwrap();
    without("debdiff found no difference");
    std::fs::remove_file(flag("debdiff-same")).unwrap();
    std::fs::write(flag("debsnap-fail"), "").unwrap();
    without("debsnap failed (exit 2), and ");

    // A file in the way of the diff costs only the diff.
    std::fs::remove_file(flag("debsnap-fail")).unwrap();
    std::fs::create_dir(flag(DIFF)).unwrap();
    let (_, out, calls) = upload(&dir, &[&args[..], &["--yes"]].concat());
    assert!(out.contains("the diff could not be made ("), "{out}");
    assert!(out.contains("Send this mail"), "{out}");
    assert!(calls.contains("glab mr note create 7"), "{calls}");
    std::fs::remove_dir(flag(DIFF)).unwrap();
    std::fs::write(flag("no-snapshot-1.25-1"), "").unwrap();
    without("snapshot.debian.org has none of the earlier versions");
    std::fs::remove_file(flag("no-snapshot-1.25-1")).unwrap();
    std::fs::write(flag("debsnap-partial"), "").unwrap();
    without("debsnap did not fetch gone.tar.xz, and ");
    std::fs::remove_file(flag("debsnap-partial")).unwrap();
    // A diff made earlier outlives a failure.
    std::fs::write(flag(DIFF), "earlier").unwrap();
    std::fs::write(flag("debdiff-fail"), "").unwrap();
    upload(&dir, &args);
    assert_eq!(std::fs::read_to_string(flag(DIFF)).unwrap(), "earlier");
    std::fs::remove_file(flag("debdiff-fail")).unwrap();
    std::fs::remove_file(flag(DIFF)).unwrap();
    std::fs::write(flag("debsnap-fail"), "").unwrap();

    // The replaced version beside the repository does instead.
    let old = flag("libdeflate_1.25-1.dsc");
    std::fs::write(&old, "").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(
        out.contains("note: debsnap failed (exit 2); using "),
        "{out}"
    );
    assert!(out.contains("Attach: "), "{out}");
    std::fs::remove_file(flag(DIFF)).unwrap();

    std::fs::remove_file(flag("libdeflate_1.25-1.1.dsc")).unwrap();
    without("libdeflate_1.25-1.1.dsc is not there");

    // Tagged pending as well: nothing is left to say.
    std::fs::write(flag("tags"), "pending\n").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(!out.contains("Send this mail"), "{out}");
}

#[test]
fn merged_bugs_share_a_mail() {
    let dir = nmu();
    std::fs::write(dir.path().join("merged"), "").unwrap();
    let changelog = dir.path().join("libdeflate/debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace("#1145454)", "#1145454, #2)")).unwrap();
    let (ok, out, _) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "2"]);
    assert!(ok, "{out}");
    assert_eq!(out.matches("Send this mail").count(), 1, "{out}");
    assert!(
        out.contains("#2 is merged with #1145454, whose mail covers it"),
        "{out}"
    );
}

#[test]
fn a_cancelled_nmu_is_not_what_the_diff_starts_from() {
    let dir = nmu();
    let changelog = dir.path().join("libdeflate/debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    let next = text.split("\n\nlibdeflate").next().unwrap();
    let next = next.replace("1.25-1.1", "1.25-1.2");
    std::fs::write(&changelog, format!("{next}\n\n{text}")).unwrap();
    for file in [
        "libdeflate_1.25-1.2.dsc",
        "libdeflate_1.25-1.2_source.changes",
        "no-snapshot-1.25-1.1",
    ] {
        std::fs::write(dir.path().join(file), "").unwrap();
    }
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "none"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("snapshot.debian.org has no libdeflate 1.25-1.1; trying"),
        "{out}"
    );
    assert!(
        out.contains("The diff from 1.25-1 to 1.25-1.2 is in "),
        "{out}"
    );

    // Whether it was accepted can't be told: no diff rather than one
    // that leaves out most of the change.
    std::fs::write(dir.path().join("debsnap-fail"), "").unwrap();
    let args = ["--upload-target", "ftp-master", "--delayed", "none"];
    let (_, out, _) = upload(&dir, &args);
    assert!(
        out.contains("accepted 1.25-1.1, an NMU, is unknown"),
        "{out}"
    );
    assert!(!out.contains("Attach: "), "{out}");
}

#[test]
fn a_closed_bug_still_gets_the_diff_once_the_upload_left_the_queue() {
    let dir = nmu();
    std::fs::write(dir.path().join("queue-empty"), "").unwrap();
    std::fs::write(dir.path().join("done"), "").unwrap();
    let args = ["--upload-target", "ftp-master", "--delayed", "2"];
    // Something else closed it: the upload may not be listed yet.
    let (_, out, _) = upload(&dir, &args);
    assert!(!out.contains("Send this mail"), "{out}");

    std::fs::write(dir.path().join("accepted"), "").unwrap();
    let (ok, out, _) = upload(&dir, &args);
    assert!(ok, "{out}");
    assert!(out.contains("Attach: "), "{out}");
    assert!(!out.contains("), fixing this bug, to"), "{out}");
    assert!(!out.contains("reaches the archive"), "{out}");
    assert!(!out.contains("Control:"), "{out}");

    // Reopened since: this upload didn't settle it.
    std::fs::remove_file(dir.path().join("done")).unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(!out.contains("Send this mail"), "{out}");
    std::fs::write(dir.path().join("done"), "").unwrap();

    // The same when the queue isn't asked.
    let (_, out, _) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", "0"]);
    assert!(out.contains("Attach: "), "{out}");
    assert!(!out.contains("reaches the archive"), "{out}");

    // It may have it: its log can't tell.
    std::fs::write(dir.path().join("log-fail"), "").unwrap();
    let (_, out, _) = upload(&dir, &args);
    assert!(out.contains("check whether #1145454 has"), "{out}");
    assert!(!out.contains("Send this mail"), "{out}");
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
    // In the archive already: the diff, with nothing pending, and the
    // note.
    assert!(out.contains("fixing this bug. The\n"), "{out}");
    assert!(!out.contains("Control:"), "{out}");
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
    assert!(out.contains("debsnap -d "), "{out}");
    assert!(
        out.lines()
            .any(|l| l.contains("$ mv -T ") && l.ends_with(DIFF)),
        "{out}"
    );
    assert!(out.contains(" --attach "), "{out}");
    assert!(!dir.path().join(DIFF).exists());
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
    assert!(out.contains("bts failed (exit 2)"), "{out}");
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
    // With dput's default host, the archive is named all the same: the
    // default may be another queue where notify runs.
    assert!(text.contains("dcut ftp-master cancel -f"), "{text}");
    assert!(
        text.contains("(ftp-master is only needed where dput's default host is another one"),
        "{text}"
    );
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
        out.contains("Once it is listed, run --stage notify"),
        "{out}"
    );
    assert!(!out.contains("Send this mail"), "{out}");
    assert!(!out.contains("cancel -f"), "{out}");
    // The merge request note doesn't wait on the queue.
    assert!(calls.contains("glab mr note create 7"), "{calls}");

    // Listed: it says until when, and goes ahead.
    std::fs::remove_file(dir.path().join("queue-empty")).unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("in the DELAYED queue until 2026-12-03 11:53:05\n"),
        "{out}"
    );
    assert!(out.contains("Send this mail"), "{out}");
    // And how to take it back, at ftp-master, in the
    // syntax of the dcut installed, which is not run.
    assert!(
        out.contains("    dcut ftp-master cancel -f libdeflate_1.25-1.1_source.changes\n"),
        "{out}"
    );
    assert!(
        out.contains(
            "    dcut ftp-master reschedule -f libdeflate_1.25-1.1_source.changes -d <DAYS>\n"
        ),
        "{out}"
    );
    assert!(!calls.contains("dcut"), "{calls}");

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

#[test]
fn an_nmu_closing_no_bug_still_gets_the_cancel_command() {
    let dir = nmu();
    let changelog = dir.path().join("libdeflate/debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace(" (Closes: #1145454)", "")).unwrap();
    let (ok, out, _) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(out.contains("dcut ftp-master cancel -f"), "{out}");
    assert!(!out.contains("Send this mail"), "{out}");

    // A check that can't run doesn't cost it the merge request note.
    std::fs::write(dir.path().join("curl-unrunnable"), "").unwrap();
    std::fs::remove_file(dir.path().join("calls")).unwrap();
    let (ok, out, calls) = upload(
        &dir,
        &["--upload-target", "ftp-master", "--delayed", "2", "--yes"],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("warning: fetching the DELAYED queue failed ("),
        "{out}"
    );
    assert!(calls.contains("glab mr note create 7"), "{calls}");
}

#[test]
fn the_recommended_delay_is_shown_with_what_it_rests_on() {
    let dir = nmu();
    let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(!ok);
    assert!(out.contains("recommends a delay of 0 days:"), "{out}");
    assert!(out.contains("#1145454: serious, reported "), "{out}");
    assert!(out.contains("no reply from anyone else"), "{out}");
    assert!(out.contains("for a fix in progress"), "{out}");
    assert!(out.contains("DELAYED queue (0 days recommended)"), "{out}");
    assert!(!out.contains("Its recommendations, by"), "{out}");
    assert!(calls.is_empty(), "{calls}");

    // The log can't be read: not taken for a silent maintainer.
    std::fs::write(dir.path().join("log-fail"), "").unwrap();
    let (_, out, _) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(out.contains("warning: curl failed (exit 22)"), "{out}");
    assert!(out.contains("recommends a delay of 2 days:"), "{out}");
    assert!(
        out.contains("the log of #1145454 could not be read"),
        "{out}"
    );

    std::fs::write(dir.path().join("log-timeout"), "").unwrap();
    let (_, out, _) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(out.contains("curl gave no answer in 60 seconds"), "{out}");
    assert!(out.contains("recommends a delay of 2 days:"), "{out}");

    // Nothing known of the bug: no suggestion, and the same refusal.
    std::fs::write(dir.path().join("bts-fail"), "").unwrap();
    let (ok, out, _) = upload(&dir, &["--upload-target", "ftp-master"]);
    assert!(!ok);
    assert!(out.contains("no delay suggested"), "{out}");
    assert!(out.contains("for the DELAYED queue, or"), "{out}");
}

#[test]
fn without_a_terminal_a_delay_other_than_recommended_is_noted_and_kept() {
    let dir = nmu();
    std::fs::write(dir.path().join("severity"), "important\n").unwrap();
    for (delay, differs) in [
        ("2", Some("shorter")),
        ("none", Some("shorter")),
        ("5", None),
        ("10", Some("longer")),
    ] {
        let (ok, out, calls) = upload(&dir, &["--upload-target", "ftp-master", "--delayed", delay]);
        assert!(ok, "{out}");
        let note = |how| format!("note: --delayed {delay} is {how} than the recommended 5 days");
        match differs {
            Some(how) => assert!(out.contains(&note(how)), "{out}"),
            None => assert!(!out.contains("than the recommended"), "{out}"),
        }
        let last = calls.lines().last().unwrap_or_default().to_string();
        assert_eq!(
            last.contains(&format!("--delayed {delay} ")),
            delay != "none",
            "{calls}"
        );
    }
}

#[test]
fn explain_shows_the_queries_and_every_recommendation() {
    let dir = nmu();
    let args = ["--upload-target", "ftp-master", "--explain"];
    let (_, out, _) = upload(&dir, &args);
    assert!(
        out.contains("$ timeout 30 bts status 1145454 fields:bug_num,severity,"),
        "{out}"
    );
    assert!(out.contains("bugreport.cgi?mbox=yes;bug=1145454"), "{out}");
    assert!(out.contains("15 days: other NMUs"), "{out}");
    // A dry run shows them and asks the tracker nothing.
    std::fs::write(dir.path().join("bts-fail"), "").unwrap();
    let (ok, out, _) = upload(&dir, &["--upload-target", "ftp-master", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("bugreport.cgi?mbox=yes;bug=1145454"), "{out}");
    assert!(!out.contains("recommends"), "{out}");
    assert!(!out.contains("failed"), "{out}");
}
