// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch autopkgtest` as a whole, with a stub `dpkg-deb` standing in
//! for a built package that installs `/usr/bin/hello`. As in the other
//! tests here, each run gets a `PATH` holding only the stubs (and
//! `timeout`, which the probe runs), and the binary runs as a child.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn which(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not found"))
}

/// A stub `dpkg-deb` for a package `hello` whose only file is
/// `/usr/bin/hello`, a program that answers to `hello_verb` and
/// fails on anything else.
fn stubs(hello_verb: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let dpkg_deb = dir.path().join("dpkg-deb");
    sandogasa_config::test_support::install_stand_in(
        &dpkg_deb,
        &format!(
            r#"#!/bin/sh
case "$1" in
-c) echo 'drwxr-xr-x root/root 0 2026-01-01 00:00 ./usr/bin/'
    echo '-rwxr-xr-x root/root 40 2026-01-01 00:00 ./usr/bin/hello' ;;
-x) /bin/mkdir -p "$3/usr/bin"
    printf '#!/bin/sh\n[ "$1" = "{hello_verb}" ]\n' > "$3/usr/bin/hello"
    /bin/chmod 755 "$3/usr/bin/hello" ;;
-f) case "$3" in Package) echo hello ;; Version) echo 1.0-1 ;; esac ;;
*) exit 2 ;;
esac
"#
        ),
    );
    for tool in ["env", "timeout"] {
        std::os::unix::fs::symlink(which(tool), dir.path().join(tool)).unwrap();
    }
    dir
}

/// A package directory with a `debian/` and no tests yet.
fn package() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("debian")).unwrap();
    std::fs::write(
        dir.path().join("debian/control"),
        "Source: hello\nMaintainer: M <m@x>\n\nPackage: hello\nArchitecture: any\n",
    )
    .unwrap();
    dir
}

/// Run `dbranch autopkgtest` in `repo`; whether it passed, and its
/// stdout and stderr.
fn autopkgtest(repo: &Path, bin: &Path, args: &[&str]) -> (bool, String, String) {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "autopkgtest",
            "--deb",
            "hello_1.0-1_amd64.deb",
        ])
        .args(args)
        .current_dir(repo)
        .env("PATH", bin)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_program_is_probed_and_a_smoke_test_written_for_it() {
    let bin = stubs("help");
    let repo = package();
    let (ok, out, err) = autopkgtest(repo.path(), bin.path(), &[]);
    assert!(ok, "{out}\n{err}");
    assert!(out.contains("/usr/bin/hello answers to help"), "{out}");
    let control = std::fs::read_to_string(repo.path().join("debian/tests/control")).unwrap();
    assert!(control.contains("smoke"), "{control}");
    let smoke = std::fs::read_to_string(repo.path().join("debian/tests/smoke")).unwrap();
    assert!(smoke.contains("hello"), "{smoke}");
}

#[test]
fn a_program_that_answers_no_help_verb_is_tested_as_such() {
    let bin = stubs("--version");
    let repo = package();
    let (ok, out, err) = autopkgtest(repo.path(), bin.path(), &[]);
    assert!(ok, "{out}\n{err}");
    assert!(
        out.contains("/usr/bin/hello answered to none of --help, help, -h"),
        "{out}"
    );
}

#[test]
fn a_directory_with_no_debian_dir_is_refused() {
    let bin = stubs("--help");
    let empty = tempfile::tempdir().unwrap();
    let (ok, _, err) = autopkgtest(empty.path(), bin.path(), &[]);
    assert!(!ok);
    assert!(err.contains("has no debian/ directory"), "{err}");
}

#[test]
fn a_dry_run_reads_and_probes_the_package_but_writes_nothing() {
    // `help` is not the first verb tried, so the answer shows the
    // probe really ran rather than a dry run's assumed success.
    let bin = stubs("help");
    let repo = package();
    let (ok, out, err) = autopkgtest(repo.path(), bin.path(), &["--dry-run"]);
    assert!(ok, "{out}\n{err}");
    assert!(out.contains("$ dpkg-deb -c /"), "{out}");
    assert!(out.contains("/hello_1.0-1_amd64.deb\n"), "{out}");
    assert!(out.contains("/usr/bin/hello answers to help"), "{out}");
    assert!(out.contains("would write"), "{out}");
    assert!(!repo.path().join("debian/tests").exists());
}

#[test]
fn a_relative_deb_is_found_from_where_dbranch_was_started_not_from_c() {
    // A `dpkg-deb` that, like the real one, fails on a path it cannot
    // open, run from the directory above the package with `-C`.
    let bin = tempfile::tempdir().unwrap();
    sandogasa_config::test_support::install_stand_in(
        &bin.path().join("dpkg-deb"),
        r#"#!/bin/sh
[ -f "$2" ] || { echo "cannot read archive '$2'" >&2; exit 2; }
case "$1" in
-c) echo '-rwxr-xr-x root/root 40 2026-01-01 00:00 ./usr/bin/hello' ;;
-x) /bin/mkdir -p "$3/usr/bin"
    printf '#!/bin/sh\nexit 0\n' > "$3/usr/bin/hello"
    /bin/chmod 755 "$3/usr/bin/hello" ;;
-f) case "$3" in Package) echo hello ;; Version) echo 1.0-1 ;; esac ;;
esac
"#,
    );
    for tool in ["env", "timeout"] {
        std::os::unix::fs::symlink(which(tool), bin.path().join(tool)).unwrap();
    }
    let top = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(top.path().join("hello/debian")).unwrap();
    std::fs::write(top.path().join("hello_1.0-1_all.deb"), "").unwrap();
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dbranch"))
        .args([
            "--no-defaults",
            "autopkgtest",
            "-C",
            "hello",
            "--deb",
            "hello_1.0-1_all.deb",
            "--dry-run",
        ])
        .current_dir(top.path())
        .env("PATH", bin.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let (out, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        out.contains("/usr/bin/hello answers to --help"),
        "{out}\n{err}"
    );
}
