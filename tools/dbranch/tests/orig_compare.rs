// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch check --orig`, end to end: git and tar are the real ones,
//! with upstream's repository on disk, and `bsdtar` is a stand-in that
//! has tar do the work, on a `PATH` that holds nothing else, so nothing
//! reaches the network.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `bsdtar -tvvf` and `-xf`, by GNU tar.
const BSDTAR: &str = r#"#!/bin/sh
PATH=/usr/bin:/bin
case $1 in
-tvvf) tar --numeric-owner -tvf "$2" |
         sed -E 's|^([^ ]+) ([0-9]+)/([0-9]+) +([0-9]+) [^ ]+ [^ ]+ |\1 0 \2 \3 \4 Dec 30 17:00 |'
       echo 'Archive Format: GNU tar format,  Compression: none';;
-xf) tar -xf "$2" -C "$4";;
esac
"#;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@x"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// `up/`, upstream's repository with the tag `v1.0`, and `pkg/`, which
/// packages it at 1.0-1 and has it as the remote `upstream`.
fn fixture() -> tempfile::TempDir {
    fixture_with("sha1")
}

/// [`fixture`], with upstream's repository in this object format.
fn fixture_with(objects: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let (up, p) = (&dir.path().join("up"), &dir.path().join("pkg"));
    write(
        up,
        &[
            ("README", "hello\n"),
            ("src/main.c", "int main;\n"),
            (".gitattributes", "ci.yml export-ignore\n"),
            ("ci.yml", "x\n"),
        ],
    );
    git(up, &["init", "-q", &format!("--object-format={objects}")]);
    git(up, &["add", "-A"]);
    git(up, &["commit", "-qm", "1.0"]);
    git(up, &["tag", "-am", "1.0", "v1.0"]);
    write(
        p,
        &[(
            "debian/changelog",
            "examplepkg (1.0-1) unstable; urgency=medium\n\n  * x\n\n \
             -- T <t@x>  Fri, 13 Nov 2026 21:19:42 +0000\n",
        )],
    );
    git(p, &["init", "-q"]);
    git(p, &["remote", "add", "upstream", up.to_str().unwrap()]);
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for tool in ["git", "env", "sh"] {
        std::os::unix::fs::symlink(which(tool), bin.join(tool)).unwrap();
    }
    sandogasa_config::test_support::install_stand_in(&bin.join("bsdtar"), BSDTAR);
    dir
}

/// Make the orig tarball: upstream's files, and `files` over them.
fn orig(dir: &tempfile::TempDir, files: &[(&str, &str)]) {
    let tree = dir.path().join("examplepkg-1.0");
    write(
        &tree,
        &[
            ("README", "hello\n"),
            ("src/main.c", "int main;\n"),
            (".gitattributes", "ci.yml export-ignore\n"),
        ],
    );
    write(&tree, files);
    orig_again(dir);
}

/// Run `dbranch check --orig --json`: whether it passed, the finding, and
/// stderr.
fn check(dir: &tempfile::TempDir) -> (bool, Option<serde_json::Value>, String) {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args(["--no-defaults", "check", "--orig", "--json"])
        .current_dir(dir.path().join("pkg"))
        .env("PATH", dir.path().join("bin"))
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let findings: Vec<serde_json::Value> =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {err}"));
    let about_orig = findings
        .into_iter()
        .find(|f| f["check"] == "orig-differs-from-git");
    (out.status.success(), about_orig, err)
}

#[test]
fn what_differs_from_upstreams_tag_is_listed() {
    let dir = fixture();
    orig(
        &dir,
        &[
            ("README", "bye\n"),
            ("configure", "#!/bin/sh\n"),
            ("po/a.gmo", "a"),
            ("po/b.gmo", "b"),
        ],
    );
    std::fs::remove_file(dir.path().join("examplepkg-1.0/src/main.c")).unwrap();
    orig_again(&dir);
    let (ok, finding, err) = check(&dir);
    assert!(ok, "it is no blocker: {err}");
    let finding = finding.expect(&err);
    assert_eq!(finding["severity"], "note");
    let message = finding["message"].as_str().unwrap();
    assert!(
        message.contains("upstream's tag v1.0 (")
            && message.contains("1 file differs, 3 are only in the tarball, 1 is only in git."),
        "{message}"
    );
    assert_eq!(
        finding["items"],
        serde_json::json!([
            "differs: README (4 bytes, 6 bytes in git)",
            "only in the tarball: configure",
            "only in the tarball: po/*.gmo (2 files)",
            "only in git: src/main.c",
        ])
    );

    // The command it gives shows the same.
    let out = Command::new("sh")
        .args(["-c", finding["command"].as_str().unwrap()])
        .current_dir(dir.path().join("pkg"))
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains("README differ") && shown.contains("compare-orig/examplepkg-1.0: configure"),
        "{out:?}"
    );
}

/// Make the tarball again from what its directory has now.
fn orig_again(dir: &tempfile::TempDir) {
    let made = Command::new("tar")
        .args(["-czf", "examplepkg_1.0.orig.tar.gz", "examplepkg-1.0"])
        .current_dir(dir.path())
        .status();
    assert!(made.unwrap().success());
}

#[test]
fn a_tarball_of_the_tag_is_said_to_be_the_same() {
    // Without what upstream's own archives leave out.
    let dir = fixture();
    orig(&dir, &[]);
    let (ok, finding, err) = check(&dir);
    assert!(ok && finding.is_none(), "{finding:?} {err}");
    assert!(
        err.contains("examplepkg_1.0.orig.tar.gz has the same files as upstream's tag v1.0 ("),
        "{err}"
    );
}

#[test]
fn an_upstream_with_sha_256_ids_is_read_too() {
    let dir = fixture_with("sha256");
    orig(&dir, &[]);
    let (ok, finding, err) = check(&dir);
    assert!(ok && finding.is_none(), "{finding:?} {err}");
    assert!(err.contains("has the same files as"), "{err}");
}

#[test]
fn what_could_not_be_compared_fails_and_says_why() {
    let fails = |dir: &tempfile::TempDir, why: &str| {
        let (ok, finding, err) = check(dir);
        assert!(!ok && finding.is_none(), "{finding:?} {err}");
        assert!(
            err.contains("orig tarball not compared with upstream's git: ") && err.contains(why),
            "{err}"
        );
    };
    let dir = fixture();
    let p = &dir.path().join("pkg");
    fails(&dir, "no examplepkg_1.0.orig.tar.* next to the repository");
    orig(&dir, &[]);
    git(&dir.path().join("up"), &["tag", "-d", "v1.0"]);
    fails(&dir, "it has no tag for 1.0");
    git(p, &["remote", "set-url", "upstream", "../nowhere"]);
    fails(&dir, "git ls-remote --tags -- upstream failed");
    git(p, &["remote", "remove", "upstream"]);
    fails(&dir, "there is no remote named upstream");
    // Someone else's package doesn't get to name what git opens here.
    for url in [
        "ext::sh -c id",
        "../up",
        "file:///etc",
        "https://x\u{1b}[2J",
    ] {
        write(
            p,
            &[("debian/upstream/metadata", &format!("Repository: {url}\n"))],
        );
        fails(&dir, "not a git URL to read over the network");
    }
}

#[test]
fn a_forges_own_archive_is_the_same_with_its_tag_filled_in() {
    let dir = fixture();
    let up = &dir.path().join("up");
    write(
        up,
        &[
            (".gitattributes", "_version.py export-subst\n"),
            ("_version.py", "names = \"$Format:%d$\"\n"),
        ],
    );
    git(up, &["add", "-A"]);
    git(up, &["commit", "-qm", "1.0 again"]);
    git(up, &["tag", "-f", "v1.0"]);
    // Or the branch is on the commit too, and named beside the tag.
    git(up, &["commit", "-q", "--allow-empty", "-m", "later"]);
    let to = dir.path().join("examplepkg_1.0.orig.tar.gz");
    let to = format!("--output={}", to.display());
    git(up, &["archive", "--prefix=x/", &to, "v1.0"]);
    let (ok, finding, err) = check(&dir);
    assert!(ok && finding.is_none(), "{finding:?} {err}");
    assert!(err.contains("has the same files as"), "{err}");
}

#[test]
fn a_file_beside_the_releases_directory_is_listed_as_such() {
    let dir = fixture();
    orig(&dir, &[("README", "bye\n")]);
    // PECL's tarballs; a digit in the name is no part of the version.
    write(
        dir.path(),
        &[("package.xml", "x"), ("m4/a.m4", "a"), ("m4/b.m4", "b")],
    );
    let made = Command::new("sh")
        .args([
            "-c",
            "mv examplepkg-1.0 ssh2-1.0 && \
             tar -czf examplepkg_1.0.orig.tar.gz package.xml m4 ssh2-1.0",
        ])
        .current_dir(dir.path())
        .status();
    assert!(made.unwrap().success());
    let (ok, finding, err) = check(&dir);
    assert!(ok, "{err}");
    assert_eq!(
        finding.expect(&err)["items"],
        serde_json::json!([
            "differs: README (4 bytes, 6 bytes in git)",
            "only in the tarball, beside ssh2-1.0/: m4/a.m4",
            "only in the tarball, beside ssh2-1.0/: m4/b.m4",
            "only in the tarball, beside ssh2-1.0/: package.xml",
        ])
    );
}

#[test]
fn a_password_in_the_remotes_url_is_not_printed() {
    let dir = fixture();
    orig(&dir, &[]);
    // Nothing answers there.
    let url = "https://user:sesame@127.0.0.1:1/x.git";
    git(
        &dir.path().join("pkg"),
        &["remote", "set-url", "upstream", url],
    );
    let (ok, _, err) = check(&dir);
    assert!(!ok && err.contains("https://127.0.0.1:1/x.git"), "{err}");
    assert!(!err.contains("sesame"), "{err}");
}

#[test]
fn a_native_package_has_nothing_to_compare() {
    let dir = fixture();
    let changelog = dir.path().join("pkg/debian/changelog");
    let text = std::fs::read_to_string(&changelog).unwrap();
    std::fs::write(&changelog, text.replace("1.0-1", "1.0")).unwrap();
    let (ok, finding, err) = check(&dir);
    assert!(ok && finding.is_none(), "{err}");
    assert!(err.contains("is a native package"), "{err}");
    // With a revision too.
    std::fs::write(&changelog, text).unwrap();
    write(
        &dir.path().join("pkg"),
        &[("debian/source/format", "3.0 (native)\n")],
    );
    let (ok, _, err) = check(&dir);
    assert!(ok && err.contains("is a native package"), "{err}");
}
