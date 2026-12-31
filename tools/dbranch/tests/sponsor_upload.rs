// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch update` for a package someone else prepared, against stub
//! `gpg`, `debuild`, `debsign` and `dput`. Each run's `PATH` holds only
//! the stubs, git, rm and sh, so nothing reaches the network or the archive.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SPONSOR: &str = "Jane Example <jane@example.org>";
const SPONSEE: &str = "John Sample <john@example.net>";
const FINGERPRINT: &str = "AAAA0000AAAA0000AAAA0000AAAA0000AAAA0000";

/// The clone of the sponsee's packaging, its home and its stubs.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// examplepkg 1.0-2, whose top entry is for `distribution` and
    /// signed by `signer`, with its source `.changes` beside it. The
    /// sponsor's key is in devscripts' configuration when `configured`.
    fn new(distribution: &str, signer: &str, configured: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture { dir };
        let repo = fixture.repo();
        std::fs::create_dir_all(repo.join("debian")).unwrap();
        std::fs::write(
            repo.join("debian/changelog"),
            format!(
                "examplepkg (1.0-2) {distribution}; urgency=medium\n\n  * Fix a typo.\n\n \
                 -- {signer}  Fri, 13 Nov 2026 21:19:42 +0000\n"
            ),
        )
        .unwrap();
        std::fs::write(
            repo.join("debian/control"),
            format!(
                "Source: examplepkg\nMaintainer: {SPONSEE}\n\nPackage: examplepkg\n\
                 Architecture: all\n"
            ),
        )
        .unwrap();
        fixture.git(&["init", "-q", "-b", "debian/latest"]);
        fixture.git(&["config", "user.name", "T"]);
        fixture.git(&["config", "user.email", "t@example.com"]);
        fixture.git(&["config", "commit.gpgsign", "false"]);
        fixture.git(&["config", "tag.gpgsign", "false"]);
        fixture.git(&["add", "-A"]);
        fixture.git(&["commit", "-qm", "init"]);
        std::fs::write(
            fixture.path("examplepkg_1.0-2_source.changes"),
            format!("Changed-By: {signer}\nFiles:\n examplepkg_1.0-2.dsc\n"),
        )
        .unwrap();
        std::fs::write(fixture.path("examplepkg_1.0-2.dsc"), "").unwrap();
        // Set either way, as the host's /etc/devscripts.conf is read too.
        let key = if configured { FINGERPRINT } else { "" };
        std::fs::write(
            fixture.path(".devscripts"),
            format!("DEBSIGN_KEYID={key}\nDEBSIGN_MAINT=\n"),
        )
        .unwrap();
        fixture.stub(
            "rmadison",
            "echo 'examplepkg | 1.0-1 | unstable | source, all'",
        );
        for tool in [
            "debsign",
            "debuild",
            "dh",
            "dput",
            "gbp",
            "glab",
            "pristine-tar",
            "uscan",
        ] {
            let calls = fixture.path("calls");
            fixture.stub(
                tool,
                &format!(
                    "[ \"$1\" = --version ] || echo \"{tool} $*\" >> {}",
                    calls.display()
                ),
            );
        }
        fixture.stub("gpgconf", "exit 0");
        fixture.stub(
            "gpg",
            &format!(
                "case \"$*\" in *--verify*) echo \"[GNUPG:] VALIDSIG x {FINGERPRINT}\"; exit;; esac\n\
                 echo 'sec:u:255:22:0123456789ABCDEF:1500000000:::u:::scESC:::+::ed25519:::0:'\n\
                 echo 'fpr:::::::::{FINGERPRINT}:'\n\
                 echo 'uid:u::::1500000000::HASH::{SPONSOR}::::::::::0:'"
            ),
        );
        for tool in ["git", "rm", "sh"] {
            let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|d| d.join(tool))
                .find(|p| p.exists())
                .unwrap();
            std::os::unix::fs::symlink(real, fixture.path("bin").join(tool)).unwrap();
        }
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn repo(&self) -> PathBuf {
        self.path("examplepkg")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.repo())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        let bin = self.path("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let text = format!("#!/bin/sh\n{body}\n");
        sandogasa_config::test_support::install_stand_in(&bin.join(name), &text);
    }

    /// Run `dbranch update` with `args`: whether it succeeded, and what
    /// it printed.
    fn update(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
            .args(["--no-defaults", "update"])
            .args(args)
            .arg("-C")
            .arg(Path::new(&self.repo()))
            // The stubs also run before -C applies (`gbp --version`), and
            // one that writes must not do so in this checkout.
            .current_dir(self.dir.path())
            .env("PATH", self.path("bin"))
            .env("HOME", self.dir.path())
            .env_remove("DEBEMAIL")
            .env_remove("EMAIL")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text)
    }

    /// The writes the stubs recorded.
    fn calls(&self) -> String {
        std::fs::read_to_string(self.path("calls")).unwrap_or_default()
    }
}

const UPLOAD: [&str; 4] = ["--stage", "upload", "--upload-target", "ftp-master"];
const BUILD: [&str; 5] = [
    "--stage",
    "source,upload",
    "--upload-target",
    "ftp-master",
    "--yes",
];

#[test]
fn a_package_someone_else_prepared_is_uploaded_as_it_is() {
    let fixture = Fixture::new("unstable", SPONSEE, false);
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let (ok, text) = fixture.update(&BUILD);
    assert!(ok, "{text}");
    assert!(
        text.contains(&format!("examplepkg 1.0-2 was prepared by {SPONSEE}")),
        "{text}"
    );
    assert!(text.contains("--no-sponsor turns this off"), "{text}");
    assert!(
        text.contains(&format!("Changed-By: {SPONSEE}; signed by: {SPONSOR}")),
        "{text}"
    );
    // No salsa-ci.yml was committed, and debsign gets the sponsor's key.
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fixture.git(&["status", "--porcelain"]), "");
    let calls = fixture.calls();
    assert!(calls.contains(&format!("-k{FINGERPRINT}")), "{calls}");
    assert!(calls.contains("dput ftp-master"), "{calls}");
}

#[test]
fn a_configured_key_is_left_to_debsign() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    let (ok, text) = fixture.update(&BUILD);
    assert!(ok, "{text}");
    let calls = fixture.calls();
    assert!(calls.contains("debuild -S"), "{calls}");
    assert!(!calls.contains("-k"), "{calls}");
}

#[test]
fn ones_own_entry_is_not_sponsored() {
    for signer in [SPONSOR, "T <t@example.com>"] {
        let fixture = Fixture::new("unstable", signer, true);
        let (_, text) = fixture.update(&[&UPLOAD[..], &["--delayed", "none"]].concat());
        assert!(!text.contains("was prepared by"), "{signer}: {text}");
        assert!(fixture.calls().contains("dput"), "{signer}: {text}");
    }
}

#[test]
fn no_sponsor_turns_the_detection_off() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    let (ok, text) = fixture.update(&[&UPLOAD[..], &["--no-sponsor"]].concat());
    assert!(ok, "{text}");
    assert!(!text.contains("prepared by"), "{text}");
}

#[test]
fn stages_that_change_the_packaging_are_refused() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    let (ok, text) = fixture.update(&["--stage", "wrap-and-sort,copyright,source,push"]);
    assert!(!ok, "{text}");
    assert!(text.contains("wrap-and-sort, copyright, push"), "{text}");
    assert!(text.contains("--no-sponsor"), "{text}");
    let (ok, text) = fixture.update(&["--stage", "import", "--sponsor"]);
    assert!(!ok, "{text}");
    assert!(text.contains("without them: import."), "{text}");
    assert_eq!(fixture.calls(), "");
}

#[test]
fn an_unreleased_entry_goes_back_to_the_sponsee() {
    let fixture = Fixture::new("UNRELEASED", SPONSEE, true);
    let (ok, text) = fixture.update(&UPLOAD);
    assert!(!ok, "{text}");
    assert!(text.contains("ask John Sample to release it"), "{text}");
    assert_eq!(fixture.calls(), "");
    // A source build alone is work in progress, unless told otherwise.
    let (ok, text) = fixture.update(&["--stage", "source"]);
    assert!(ok, "{text}");
    assert!(!text.contains("prepared by"), "{text}");
    let (ok, text) = fixture.update(&["--stage", "source", "--sponsor"]);
    assert!(!ok, "{text}");
}

#[test]
fn sponsoring_ones_own_entry_warns() {
    let fixture = Fixture::new("unstable", SPONSOR, true);
    let args = [&UPLOAD[..], &["--sponsor", "--delayed", "none"]].concat();
    let (ok, text) = fixture.update(&args);
    assert!(ok, "{text}");
    assert!(text.contains("is you"), "{text}");
}

#[test]
fn without_a_key_only_asking_for_it_sponsors() {
    let fixture = Fixture::new("unstable", SPONSEE, false);
    fixture.stub("gpg", "exit 2");
    let (ok, text) = fixture.update(&UPLOAD);
    assert!(ok, "{text}");
    assert!(!text.contains("prepared by"), "{text}");
    let (ok, text) = fixture.update(&[&UPLOAD[..], &["--sponsor"]].concat());
    assert!(!ok, "{text}");
    assert!(text.contains("no secret key"), "{text}");
}

#[test]
fn a_changes_file_the_sponsee_built_is_not_uploaded() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    fixture.stub("pbuilder-dist", "exit 0");
    let gpg = std::fs::read_to_string(fixture.path("bin/gpg")).unwrap();
    // Signed with the sponsee's key, then signed but another's upload.
    let theirs = gpg.replace(&format!("VALIDSIG x {FINGERPRINT}"), "VALIDSIG x BBBB");
    fixture.stub("gpg", &theirs);
    let (ok, text) = fixture.update(&UPLOAD);
    assert!(!ok, "{text}");
    assert!(text.contains("not signed with your key"), "{text}");
    // Nor is their .dsc built, or uploaded in a .changes signed here.
    let (ok, text) = fixture.update(&["--stage", "build"]);
    assert!(!ok, "{text}");
    assert!(text.contains("1.0-2.dsc is not signed"), "{text}");
    let theirs = format!("case \"$*\" in *.dsc) exit 1;; esac\n{gpg}");
    fixture.stub("gpg", &theirs);
    let (ok, text) = fixture.update(&UPLOAD);
    assert!(!ok, "{text}");
    assert!(text.contains("1.0-2.dsc is not signed"), "{text}");
    fixture.stub("gpg", &gpg);
    std::fs::write(
        fixture.path("examplepkg_1.0-2_source.changes"),
        format!("Changed-By: {SPONSOR}\n"),
    )
    .unwrap();
    let (ok, text) = fixture.update(&UPLOAD);
    assert!(!ok, "{text}");
    assert!(text.contains("not John Sample"), "{text}");
    assert!(!fixture.calls().contains("dput"), "{}", fixture.calls());
}

#[test]
fn a_build_that_has_to_make_the_source_package_signs_it_with_the_sponsors_key() {
    let fixture = Fixture::new("unstable", SPONSEE, false);
    std::fs::remove_file(fixture.path("examplepkg_1.0-2.dsc")).unwrap();
    fixture.stub("pbuilder-dist", "exit 0");
    let (_, text) = fixture.update(&["--stage", "build", "--yes"]);
    assert!(text.contains("prepared by"), "{text}");
    let calls = fixture.calls();
    assert!(calls.contains(&format!("-k{FINGERPRINT}")), "{calls}");
}

#[test]
fn a_commit_the_sponsee_pushed_later_stops_the_run() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    let origin = fixture.path("origin.git");
    let origin = origin.to_str().unwrap();
    fixture.git(&["init", "-q", "--bare", origin]);
    fixture.git(&["remote", "add", "origin", origin]);
    fixture.git(&["commit", "-qm", "later", "--allow-empty"]);
    fixture.git(&["push", "-q", "-u", "origin", "debian/latest"]);
    fixture.git(&["reset", "-q", "--hard", "HEAD^"]);
    let (ok, text) = fixture.update(&BUILD);
    assert!(!ok, "{text}");
    assert!(text.contains("has commits debian/latest lacks"), "{text}");
    // Nor does a misspelled remote go unnoticed.
    let (ok, text) = fixture.update(&["--stage", "source,tag", "--remote", "elsewhere"]);
    assert!(!ok, "{text}");
    assert!(text.contains("no git remote named elsewhere"), "{text}");
    assert_eq!(fixture.calls(), "");
}

#[test]
fn an_orig_made_from_upstreams_git_is_not_committed() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    fixture.git(&[
        "remote",
        "add",
        "upstream",
        "https://example.org/examplepkg.git",
    ]);
    std::fs::write(
        fixture.repo().join("debian/gbp.conf"),
        "[DEFAULT]\nupstream-tag = v%(version)s\n",
    )
    .unwrap();
    fixture.git(&["add", "-A"]);
    fixture.git(&["commit", "-qm", "gbp.conf"]);
    let (ok, text) = fixture.update(&["--stage", "source"]);
    assert!(ok, "{text}");
    let calls = fixture.calls();
    let made = "gbp export-orig --no-pristine-tar --no-pristine-tar-commit";
    assert!(calls.contains(made), "{calls}\n{text}");
    std::fs::remove_file(fixture.path("calls")).unwrap();
    // With an entry for the tarball there, gbp makes it from that, even
    // if only the remote has the branch.
    fixture.git(&["checkout", "-q", "-b", "pristine-tar"]);
    let entry = "examplepkg_1.0.orig.tar.xz.delta";
    std::fs::write(fixture.repo().join(entry), "x").unwrap();
    fixture.git(&["add", "-A"]);
    fixture.git(&["commit", "-qm", "entry"]);
    fixture.git(&["checkout", "-q", "debian/latest"]);
    let origin = fixture.path("origin.git");
    let origin = origin.to_str().unwrap();
    fixture.git(&["init", "-q", "--bare", origin]);
    fixture.git(&["remote", "add", "origin", origin]);
    fixture.git(&["push", "-q", "origin", "debian/latest", "pristine-tar"]);
    fixture.git(&["branch", "-q", "-D", "pristine-tar"]);
    let (ok, text) = fixture.update(&["--stage", "source"]);
    assert!(ok, "{text}");
    fixture.git(&["rev-parse", "--verify", "pristine-tar"]);
    let calls = fixture.calls();
    assert!(
        calls.contains("export-orig --pristine-tar --no-"),
        "{calls}"
    );
}

#[test]
fn sponsor_needs_an_entry_with_a_signer() {
    let fixture = Fixture::new("unstable", "nobody", true);
    let (ok, text) = fixture.update(&["--stage", "source", "--sponsor"]);
    assert!(!ok, "{text}");
    assert!(text.contains("names no one who signed it"), "{text}");
    assert_eq!(fixture.calls(), "");
}

#[test]
fn local_changes_are_pointed_out() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    std::fs::write(fixture.repo().join("debian/rules"), "x").unwrap();
    std::fs::write(fixture.repo().join("main.c"), "x").unwrap();
    let (_, text) = fixture.update(&["--stage", "source"]);
    assert!(text.contains("what the sponsee prepared"), "{text}");
    assert!(text.contains("\n  debian/rules\n  main.c"), "{text}");
}

#[test]
fn a_sponsored_release_is_tagged_and_its_push_left() {
    let fixture = Fixture::new("unstable", SPONSEE, true);
    let git = fixture.path("bin/git");
    fixture.stub(
        "gbp",
        &format!(
            "[ \"$1\" = tag ] || exit 0\n{} tag -m x debian/1.0-2",
            git.display()
        ),
    );
    let (ok, text) = fixture.update(&["--stage", "tag"]);
    assert!(ok, "{text}");
    assert_eq!(fixture.git(&["tag"]).trim(), "debian/1.0-2");
    assert!(text.contains("a sponsored release is not pushed"), "{text}");
}
