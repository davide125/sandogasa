// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a package's own header says, read with `rpm`: the build, its
//! Vendor and the source RPM it was built from. An RPM file's header
//! and an installed package's are the same record, so a file on disk
//! and the local RPM database are read the same way.

use std::fmt;
use std::process::{Command, ExitStatus};

use crate::parse::Nevra;

/// What a package's header says about where it comes from.
///
/// It may gain a field, so it is read from `rpm` or made with
/// [`Header::new`], not written out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Header {
    /// The package itself. A source package's architecture reads `src`
    /// here, or `nosrc` when it leaves out a source or a patch,
    /// whatever its header's own `ARCH` tag says: that one names the
    /// machine it was built on.
    pub build: Nevra,
    /// Its Vendor tag (`CentOS`, `Fedora Project`, `CentOS Hyperscale
    /// SIG`), when it has one.
    pub vendor: Option<String>,
    /// The source package it was built from; `None` for a source
    /// package.
    pub source: Option<Nevra>,
}

impl Header {
    /// The header of `build`, with no Vendor and no source package: set
    /// those on it when it has them. For callers that fake a query.
    pub fn new(build: Nevra) -> Self {
        Self {
            build,
            vendor: None,
            source: None,
        }
    }

    /// The source package's name: the one it was built from, or its own
    /// when it is a source package.
    pub fn source_name(&self) -> &str {
        match &self.source {
            Some(source) => &source.name,
            None => &self.build.name,
        }
    }
}

/// The `rpm` program, as the command line that starts it: `rpm` itself,
/// or what a test puts in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rpm {
    argv: Vec<String>,
}

impl Rpm {
    /// `rpm` started as `argv`, its own arguments following.
    pub fn new(argv: Vec<String>) -> Self {
        Self { argv }
    }

    /// The header of the RPM file at `path`; `None` when there is no
    /// such file. A file that is no package is an error, and so is one
    /// `rpm` cannot read, with what `rpm` said of it. The file is read
    /// as a package and as nothing else: left to itself, `rpm` takes a
    /// text file for a list of packages, and answers with the first one
    /// it names.
    pub fn of_file(&self, path: &str) -> Result<Option<Header>, Error> {
        if !std::path::Path::new(path).is_file() {
            return Ok(None);
        }
        self.query(FILE, path)
    }

    /// The header of the installed package `build` names; `None` when
    /// it is not installed here. A source package never is, so `rpm`
    /// is not asked about a `.src` or `.nosrc` build.
    pub fn of_installed(&self, build: &Nevra) -> Result<Option<Header>, Error> {
        if build.is_source() {
            return Ok(None);
        }
        self.query("-q", &build.to_string())
    }

    /// The header of the installed package that owns the file at
    /// `path`; `None` when there is no such file here, or no package
    /// owns it. A symbolic link is a file a package can own whether or
    /// not what it points to is here: a `-devel` package's `.so`, with
    /// the library not installed.
    pub fn of_owner(&self, path: &str) -> Result<Option<Header>, Error> {
        if std::fs::symlink_metadata(path).is_err() {
            return Ok(None);
        }
        self.query("-qf", path)
    }

    /// The command line of one query, for a caller that shows it: of
    /// an RPM file (`-qp`, which is run with `--nomanifest`), an
    /// installed build (`-q`) or a file's owner (`-qf`).
    pub fn command_line(&self, mode: &str, what: &str) -> Vec<String> {
        let mut argv = self.argv.clone();
        argv.push(mode.to_string());
        if mode == FILE {
            argv.push("--nomanifest".to_string());
        }
        argv.extend(["--qf", QUERY_FORMAT, "--", what].map(str::to_string));
        argv
    }

    /// Run one query and read its first package. `rpm` exits non-zero
    /// when no such package is installed or no package owns the file,
    /// which is an answer, and says so in a line; any other failure is
    /// an error: a file it cannot read, a database it cannot open. It
    /// prints that line for a database it could not open as well, after
    /// its errors, so the line is an answer only when no error came
    /// with it. An `rpm` that succeeds has a package to tell of, so one
    /// that prints nothing readable as a header is an error too.
    fn query(&self, mode: &str, what: &str) -> Result<Option<Header>, Error> {
        let Some(program) = self.argv.first() else {
            return Err(Error::NoProgram);
        };
        // In C, so that the lines telling an absence read as below
        // whatever the person's language.
        let output = Command::new(program)
            .args(&self.command_line(mode, what)[1..])
            .env("LC_ALL", "C")
            .output()
            .map_err(|source| match source.kind() {
                std::io::ErrorKind::NotFound => Error::NotInstalled(program.clone()),
                _ => Error::Spawn {
                    program: program.clone(),
                    source,
                },
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            return match stdout.lines().find_map(parse_line) {
                Some(header) => Ok(Some(header)),
                None => Err(Error::Unread {
                    what: what.to_string(),
                    stdout: stdout.trim().to_string(),
                }),
            };
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        // A file that does not start as a package does: with
        // `--nomanifest`, `rpm` passes over it without a word, and
        // exits non-zero.
        let silent = stdout.trim().is_empty() && stderr.trim().is_empty();
        if mode == FILE && silent && output.status.code().is_some() {
            return Err(Error::NotAPackage(what.to_string()));
        }
        let failed = stderr
            .lines()
            .any(|line| line.trim_start().starts_with("error:"));
        let absent = stdout
            .lines()
            .chain(stderr.lines())
            .any(|line| ABSENT.iter().any(|told| line.contains(told)));
        match absent && !failed {
            true => Ok(None),
            false => Err(Error::Failed {
                what: what.to_string(),
                status: output.status,
                stderr: stderr.trim().to_string(),
            }),
        }
    }
}

/// Why `rpm` gave no answer: it could not be run, or it failed at
/// something other than having no such package.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The command line that starts `rpm` is empty.
    NoProgram,
    /// The program, which is not installed.
    NotInstalled(String),
    /// The program could not be started.
    Spawn {
        program: String,
        source: std::io::Error,
    },
    /// `rpm` ran and failed, asked about `what`: a package file that
    /// is cut short, a database it cannot open.
    Failed {
        /// The build or the path it was asked about.
        what: String,
        status: ExitStatus,
        /// What it printed as its error.
        stderr: String,
    },
    /// The file at this path is not an RPM package.
    NotAPackage(String),
    /// `rpm` succeeded, asked about `what`, and printed nothing that
    /// reads as a package's header: an `rpm` that answers the query in
    /// another form, or another program in its place.
    Unread {
        /// The build or the path it was asked about.
        what: String,
        /// What it printed instead.
        stdout: String,
    },
}

impl Default for Rpm {
    /// The `rpm` on the `PATH`.
    fn default() -> Self {
        Self::new(vec!["rpm".to_string()])
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoProgram => write!(f, "no rpm program was given"),
            Error::NotInstalled(program) => write!(f, "{program} is not installed"),
            Error::Spawn { program, source } => write!(f, "cannot run {program}: {source}"),
            Error::Failed {
                what,
                status,
                stderr,
            } => {
                // The last line `rpm` printed is its error, which names
                // a file it was asked about before saying what is wrong.
                let said = stderr
                    .lines()
                    .map(str::trim)
                    .rfind(|line| !line.is_empty())
                    .map(|line| line.strip_prefix("error: ").unwrap_or(line))
                    .map(|line| {
                        line.strip_prefix(what.as_str())
                            .and_then(|rest| rest.strip_prefix(": "))
                            .unwrap_or(line)
                    });
                match (said, status.code()) {
                    (Some(said), _) => write!(f, "rpm could not answer for {what}: {said}"),
                    (None, Some(code)) => write!(
                        f,
                        "rpm could not answer for {what}: it exited with status {code}"
                    ),
                    // Stopped by a signal, which the status names.
                    (None, None) => write!(f, "rpm could not answer for {what}: {status}"),
                }
            }
            Error::NotAPackage(path) => write!(f, "{path} is not an RPM package"),
            Error::Unread { what, stdout } => {
                match stdout.lines().map(str::trim).find(|line| !line.is_empty()) {
                    Some(said) => write!(
                        f,
                        "rpm answered for {what} with nothing that reads as a package: {said}"
                    ),
                    None => write!(f, "rpm answered for {what} with nothing"),
                }
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Spawn { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The query of an RPM file.
const FILE: &str = "-qp";

/// One line per package: the tags a [`Header`] is made of, tab-separated.
/// `rpm` prints `(none)` for a tag a package does not carry.
const QUERY_FORMAT: &str = "%{NAME}\\t%{EPOCH}\\t%{VERSION}\\t%{RELEASE}\\t%{ARCH}\\t%{VENDOR}\\t\
     %{SOURCERPM}\\t%{NOSOURCE}\\t%{NOPATCH}\\n";

/// What `rpm` prints, in C, when it exits non-zero for having nothing
/// to answer with: a package that is not installed, a file no package
/// owns. It prints the same when it could not open its database.
const ABSENT: &[&str] = &["is not installed", "is not owned by any package"];

/// One line of [`QUERY_FORMAT`] as a [`Header`]; `None` for anything
/// else `rpm` prints, such as `package zlib is not installed`.
fn parse_line(line: &str) -> Option<Header> {
    let stated = |tag: &str| {
        let tag = tag.trim();
        (!tag.is_empty() && tag != "(none)").then(|| tag.to_string())
    };
    let parts: Vec<&str> = line.split('\t').collect();
    let [
        name,
        epoch,
        version,
        release,
        arch,
        vendor,
        source,
        no_source,
        no_patch,
    ] = parts[..]
    else {
        return None;
    };
    // A binary package names the source RPM it came from; a source
    // package names none, and that is what tells it apart. One that
    // leaves out a source or a patch is `nosrc`, as `rpm` names its
    // file.
    let source = match stated(source) {
        Some(file) => Some(Nevra::parse(&file)?),
        None => None,
    };
    let arch = match (&source, stated(no_source).or(stated(no_patch))) {
        (Some(_), _) => stated(arch),
        (None, Some(_)) => Some("nosrc".to_string()),
        (None, None) => Some("src".to_string()),
    };
    Some(Header {
        build: Nevra {
            name: stated(name)?,
            epoch: stated(epoch),
            version: stated(version)?,
            release: stated(release)?,
            arch,
        },
        vendor: stated(vendor),
        source,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// An `rpm` that prints `out`, exits `code` and leaves its
    /// arguments, one per line, in the returned file.
    fn fake(dir: &Path, out: &str, code: i32) -> (Rpm, std::path::PathBuf) {
        let seen = dir.join("seen");
        let rpm = script(
            dir,
            &format!(
                "printf '%s\\n' \"$@\" > '{}'\nprintf '%s' '{out}'\nexit {code}\n",
                seen.display()
            ),
        );
        (rpm, seen)
    }

    /// An `rpm` that prints `error` as its error and exits 1.
    fn failing(dir: &Path, error: &str) -> Rpm {
        failing_after(dir, "", error)
    }

    /// An `rpm` that prints `said`, and `error` as its error, and exits
    /// 1.
    fn failing_after(dir: &Path, said: &str, error: &str) -> Rpm {
        script(
            dir,
            &format!("printf '%s\\n' '{said}'\nprintf '%s\\n' '{error}' >&2\nexit 1\n"),
        )
    }

    fn script(dir: &Path, body: &str) -> Rpm {
        let script = dir.join("rpm.sh");
        std::fs::write(&script, body).unwrap();
        Rpm::new(vec!["sh".to_string(), script.display().to_string()])
    }

    const PYTHON3: &str = "python3\t(none)\t3.12.9\t2.el10\tx86_64\tCentOS\t\
                           python3.12-3.12.9-2.el10.src.rpm\t(none)\t(none)\n";

    #[test]
    fn a_binary_package_s_line_names_its_source() {
        let header = parse_line(PYTHON3.trim_end()).unwrap();
        assert_eq!(header.build.to_string(), "python3-3.12.9-2.el10.x86_64");
        assert_eq!(header.vendor.as_deref(), Some("CentOS"));
        assert_eq!(header.source_name(), "python3.12");
        assert!(header.source.as_ref().unwrap().is_source());
        assert_eq!(header.build.dist_major(), Some(10));
    }

    #[test]
    fn a_source_package_is_told_by_naming_no_source_rpm() {
        // Its ARCH is the machine it was built on, not `src`.
        let header =
            parse_line("zlib-ng\t(none)\t2.2.3\t3.el10\tx86_64\tCentOS\t(none)\t(none)\t(none)")
                .unwrap();
        assert!(header.build.is_source());
        assert_eq!(header.build.arch.as_deref(), Some("src"));
        assert_eq!(header.source, None);
        assert_eq!(header.source_name(), "zlib-ng");
    }

    #[test]
    fn a_source_package_that_leaves_a_source_or_a_patch_out_is_nosrc() {
        // NOSOURCE and NOPATCH list what the package leaves out.
        for left_out in ["0\t(none)", "(none)\t1", "0\t1"] {
            let line = format!("kmod-x\t(none)\t1\t1.el10\tx86_64\tCentOS\t(none)\t{left_out}");
            let header = parse_line(&line).unwrap();
            assert_eq!(header.build.to_string(), "kmod-x-1-1.el10.nosrc");
            assert!(header.build.is_source());
        }
        // A binary package keeps its architecture, whatever its source
        // package left out.
        let line =
            "kmod-x\t(none)\t1\t1.el10\tx86_64\tCentOS\tkmod-x-1-1.el10.nosrc.rpm\t0\t(none)";
        let header = parse_line(line).unwrap();
        assert_eq!(header.build.arch.as_deref(), Some("x86_64"));
        assert!(header.source.unwrap().is_source());
    }

    #[test]
    fn a_header_is_made_from_its_build() {
        let build = Nevra::parse("zlib-devel-1.2.11-40.el9.x86_64").unwrap();
        let mut header = Header::new(build.clone());
        assert_eq!((&header.vendor, &header.source), (&None, &None));
        assert_eq!(header.source_name(), "zlib-devel");
        header.vendor = Some("CentOS".to_string());
        header.source = Nevra::parse("zlib-1.2.11-40.el9.src");
        assert_eq!(header.build, build);
        assert_eq!(header.source_name(), "zlib");
    }

    #[test]
    fn an_epoch_and_a_missing_vendor_are_read_as_they_are() {
        let header = parse_line(
            "bind\t32\t9.18.33\t3.el10\tx86_64\t(none)\tbind-9.18.33-3.el10.src.rpm\t(none)\t(none)",
        )
        .unwrap();
        assert_eq!(header.build.epoch.as_deref(), Some("32"));
        assert_eq!(header.build.to_string(), "bind-32:9.18.33-3.el10.x86_64");
        assert_eq!(header.vendor, None);
    }

    #[test]
    fn what_is_not_a_header_line_is_not_read_as_one() {
        for line in [
            "",
            "package zlib is not installed",
            "file /tmp/x is not owned by any package",
            "a\tb\tc",
            "(none)\t(none)\t1\t1\tx86_64\tCentOS\t(none)\t(none)\t(none)",
            // A source RPM whose name does not read as a build's.
            "foo\t(none)\t1\t1.el10\tx86_64\tCentOS\tnodashes.src.rpm\t(none)\t(none)",
        ] {
            assert_eq!(parse_line(line), None, "{line}");
        }
    }

    #[test]
    fn a_file_s_owner_is_asked_of_rpm_by_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, seen) = fake(dir.path(), PYTHON3, 0);
        let owned = dir.path().join("python3");
        std::fs::write(&owned, "").unwrap();
        let path = owned.display().to_string();
        let header = rpm.of_owner(&path).unwrap().unwrap();
        assert_eq!(header.source_name(), "python3.12");
        let args = std::fs::read_to_string(&seen).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args[..2], ["-qf", "--qf"]);
        assert_eq!(args[args.len() - 2..], ["--", path.as_str()]);
        // The command line a caller can show is the one that ran.
        assert_eq!(rpm.command_line("-qf", &path)[2..4], ["-qf", "--qf"]);
    }

    #[test]
    fn a_file_that_is_not_here_is_not_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, seen) = fake(dir.path(), PYTHON3, 0);
        let gone = dir.path().join("gone").display().to_string();
        assert_eq!(rpm.of_owner(&gone).unwrap(), None);
        assert_eq!(rpm.of_file(&gone).unwrap(), None);
        // A directory is no RPM file either.
        assert_eq!(
            rpm.of_file(&dir.path().display().to_string()).unwrap(),
            None
        );
        assert!(!seen.exists(), "rpm was run");
    }

    /// A `-devel` package's `.so` is a link to a library that another
    /// package ships, and that may not be installed.
    #[test]
    fn a_link_to_nothing_is_still_a_file_a_package_can_own() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, seen) = fake(dir.path(), PYTHON3, 0);
        let link = dir.path().join("libz.so");
        std::os::unix::fs::symlink(dir.path().join("libz.so.1"), &link).unwrap();
        assert!(!link.exists(), "the link's target is not there");
        let path = link.display().to_string();
        assert!(rpm.of_owner(&path).unwrap().is_some());
        assert!(std::fs::read_to_string(&seen).unwrap().starts_with("-qf\n"));
    }

    #[test]
    fn an_rpm_file_s_header_is_read_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let line = "systemd\t(none)\t258\t1.hs.el10\tx86_64\tCentOS Hyperscale SIG\t\
                    systemd-258-1.hs.el10.src.rpm\t(none)\t(none)\n";
        let (rpm, seen) = fake(dir.path(), line, 0);
        let file = dir.path().join("systemd-258-1.hs.el10.x86_64.rpm");
        std::fs::write(&file, "").unwrap();
        let path = file.display().to_string();
        let header = rpm.of_file(&path).unwrap().unwrap();
        assert_eq!(header.vendor.as_deref(), Some("CentOS Hyperscale SIG"));
        // As a package and nothing else: not as a list of packages.
        let args = std::fs::read_to_string(&seen).unwrap();
        assert!(args.starts_with("-qp\n--nomanifest\n--qf\n"), "{args}");
        assert_eq!(
            rpm.command_line("-qp", &path)[2..5],
            ["-qp", "--nomanifest", "--qf"]
        );
    }

    /// With `--nomanifest`, `rpm` exits 1 and prints nothing for a file
    /// that does not start as a package does: a text file, an empty
    /// one.
    #[test]
    fn a_file_that_is_no_package_is_said_to_be_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes-1-1.el9.x86_64.rpm");
        std::fs::write(&file, "/somewhere/zlib-1.2.11-40.el9.x86_64.rpm\n").unwrap();
        let path = file.display().to_string();
        let e = failing(dir.path(), "").of_file(&path).unwrap_err();
        assert!(matches!(&e, Error::NotAPackage(p) if p == &path), "{e:?}");
        assert_eq!(e.to_string(), format!("{path} is not an RPM package"));
        // A package it cannot read all of gets `rpm`'s own words.
        let cut_short = failing(
            dir.path(),
            &format!("error: {path}: signature hdr blob(4388): BAD, read returned 0"),
        );
        assert_eq!(
            cut_short.of_file(&path).unwrap_err().to_string(),
            format!(
                "rpm could not answer for {path}: signature hdr blob(4388): BAD, read returned 0"
            )
        );
    }

    /// An `rpm` that succeeds has found a package, so an answer that
    /// does not read as one is not "no such package".
    #[test]
    fn a_success_that_reads_as_no_header_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        let (rpm, _) = fake(dir.path(), "\nzlib-1-1.el9.x86_64\nmore\n", 0);
        let e = rpm.of_installed(&build).unwrap_err();
        assert!(
            matches!(&e, Error::Unread { what, stdout }
                if what == "zlib-1-1.el9" && stdout == "zlib-1-1.el9.x86_64\nmore"),
            "{e:?}"
        );
        assert_eq!(
            e.to_string(),
            "rpm answered for zlib-1-1.el9 with nothing that reads as a package: \
             zlib-1-1.el9.x86_64"
        );
        // Nothing at all.
        let (rpm, _) = fake(dir.path(), "", 0);
        let e = rpm.of_installed(&build).unwrap_err();
        assert_eq!(e.to_string(), "rpm answered for zlib-1-1.el9 with nothing");
        // A line that reads as a header answers, whatever is around it.
        let (rpm, _) = fake(dir.path(), &format!("a note\n{PYTHON3}"), 0);
        assert!(rpm.of_installed(&build).unwrap().is_some());
    }

    #[test]
    fn an_installed_build_is_asked_for_as_rpm_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, seen) = fake(dir.path(), PYTHON3, 0);
        let build = Nevra::parse("bind-32:9.18.33-3.el10.x86_64").unwrap();
        assert!(rpm.of_installed(&build).unwrap().is_some());
        let args = std::fs::read_to_string(&seen).unwrap();
        assert!(args.starts_with("-q\n"), "{args}");
        assert!(
            args.ends_with("--\nbind-32:9.18.33-3.el10.x86_64\n"),
            "{args}"
        );
    }

    #[test]
    fn a_source_build_is_never_installed_and_is_not_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, seen) = fake(dir.path(), PYTHON3, 0);
        for source in ["zlib-1.2.11-40.el9.src", "kmod-x-1-1.el10.nosrc"] {
            let build = Nevra::parse(source).unwrap();
            assert_eq!(rpm.of_installed(&build).unwrap(), None, "{source}");
        }
        assert!(!seen.exists(), "rpm was run");
    }

    #[test]
    fn a_package_rpm_does_not_have_is_an_answer_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (rpm, _) = fake(dir.path(), "package zlib-1-1.el9 is not installed\n", 1);
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        assert_eq!(rpm.of_installed(&build).unwrap(), None);
        // Nor is a file no package owns.
        let unowned = dir.path().join("unowned");
        std::fs::write(&unowned, "").unwrap();
        let path = unowned.display().to_string();
        let said = format!("file {path} is not owned by any package\n");
        let (rpm, _) = fake(dir.path(), &said, 1);
        assert_eq!(rpm.of_owner(&path).unwrap(), None);
    }

    /// `rpm` exits non-zero for these as it does for a package it does
    /// not have, and they are not that.
    #[test]
    fn an_rpm_that_fails_at_anything_else_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        // A database it cannot open: it says so, and then that the
        // package is not installed, as it does of one it does not have.
        let broken = failing_after(
            dir.path(),
            "package zlib-1-1.el9 is not installed",
            "error: cannot open Packages index using sqlite - No such file or directory (2)\n\
             error: cannot open Packages database in /var/lib/rpm",
        );
        let e = broken.of_installed(&build).unwrap_err();
        assert!(
            matches!(&e, Error::Failed { what, status, .. } if what == "zlib-1-1.el9" && !status.success()),
            "{e:?}"
        );
        assert_eq!(
            e.to_string(),
            "rpm could not answer for zlib-1-1.el9: cannot open Packages database in /var/lib/rpm"
        );
        // The same of a file's owner.
        let file = dir.path().join("zlib-1-1.el9.x86_64.rpm");
        std::fs::write(&file, "").unwrap();
        let path = file.display().to_string();
        let broken = failing_after(
            dir.path(),
            &format!("file {path} is not owned by any package"),
            "error: cannot open Packages database in /var/lib/rpm",
        );
        assert!(broken.of_owner(&path).is_err());
        // A file it cannot open: the error names the file, which the
        // message says once.
        let unreadable = failing(
            dir.path(),
            &format!("error: {path}: open failed: Permission denied"),
        );
        let e = unreadable.of_file(&path).unwrap_err().to_string();
        assert_eq!(
            e,
            format!("rpm could not answer for {path}: open failed: Permission denied")
        );
        // One that says nothing is told by how it exited.
        let silent = failing(dir.path(), "");
        let e = silent.of_owner(&path).unwrap_err().to_string();
        assert_eq!(
            e,
            format!("rpm could not answer for {path}: it exited with status 1")
        );
    }

    /// A warning beside the line is no error: the answer stands.
    #[test]
    fn a_warning_does_not_make_an_absence_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        let warned = failing_after(
            dir.path(),
            "package zlib-1-1.el9 is not installed",
            "warning: Found bdb_ro Packages database while attempting sqlite backend",
        );
        assert_eq!(warned.of_installed(&build).unwrap(), None);
    }

    #[test]
    fn an_rpm_that_is_not_installed_is_said_to_be() {
        use std::error::Error as _;
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        let missing = Rpm::new(vec!["nonexistent-rpm-xyz-123".to_string()]);
        let e = missing.of_installed(&build).unwrap_err();
        assert!(matches!(&e, Error::NotInstalled(p) if p == "nonexistent-rpm-xyz-123"));
        assert_eq!(e.to_string(), "nonexistent-rpm-xyz-123 is not installed");
        assert!(e.source().is_none());
        let e = Rpm::new(Vec::new()).of_installed(&build).unwrap_err();
        assert!(matches!(e, Error::NoProgram), "{e:?}");
        assert_eq!(e.to_string(), "no rpm program was given");
        assert_eq!(Rpm::default(), Rpm::new(vec!["rpm".to_string()]));
    }

    /// A program that is there and cannot be started: a directory.
    #[test]
    fn an_rpm_that_cannot_be_started_is_an_error_with_why() {
        use std::error::Error as _;
        let dir = tempfile::tempdir().unwrap();
        let build = Nevra::parse("zlib-1-1.el9").unwrap();
        let program = dir.path().display().to_string();
        let e = Rpm::new(vec![program.clone()])
            .of_installed(&build)
            .unwrap_err();
        assert!(
            matches!(&e, Error::Spawn { program: p, .. } if *p == program),
            "{e:?}"
        );
        assert!(
            e.to_string()
                .starts_with(&format!("cannot run {program}: "))
        );
        assert!(e.source().is_some());
    }
}
