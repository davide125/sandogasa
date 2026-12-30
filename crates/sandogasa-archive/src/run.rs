// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Running `bsdtar` within limits.

use std::ffi::OsString;
use std::fmt;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Why an archive could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// `bsdtar` is not installed.
    #[non_exhaustive]
    NoBsdtar,
    /// The file is no archive this crate reads; `format` is what
    /// `bsdtar` takes it for, when it takes it for something.
    #[non_exhaustive]
    NotAnArchive {
        path: PathBuf,
        format: Option<String>,
    },
    /// The archive has no regular file of this name.
    #[non_exhaustive]
    NoFile { name: PathBuf },
    /// Something is over a limit: what, in words.
    #[non_exhaustive]
    TooMuch { what: String },
    /// `bsdtar` failed on the archive, or the archive does what no
    /// package's does, such as writing outside its directory.
    #[non_exhaustive]
    Failed { path: PathBuf, why: String },
    /// Something on this machine failed: starting a program, writing a
    /// file.
    #[non_exhaustive]
    Io {
        doing: String,
        source: std::io::Error,
    },
}

impl Error {
    pub(crate) fn io(doing: impl Into<String>) -> impl FnOnce(std::io::Error) -> Error {
        let doing = doing.into();
        move |source| Error::Io { doing, source }
    }

    pub(crate) fn too_much(what: impl Into<String>) -> Error {
        Error::TooMuch { what: what.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoBsdtar => write!(f, "bsdtar is not installed (install: {})", crate::TOOL.1),
            Error::NotAnArchive { path, format } => {
                write!(f, "{} is not an RPM or a tarball", path.display())?;
                match format {
                    Some(format) => write!(f, " (bsdtar reads it as {format})"),
                    None => Ok(()),
                }
            }
            Error::NoFile { name } => {
                write!(f, "the archive has no file {}", name.display())
            }
            Error::TooMuch { what } => write!(f, "{what}"),
            Error::Failed { path, why } => {
                write!(f, "cannot unpack {}: {why}", path.display())
            }
            Error::Io { doing, source } => write!(f, "{doing}: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// What a run printed, and how it ended.
#[derive(Debug)]
pub(crate) struct Output {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// It was stopped for what it used: processor time, or the size of a
    /// file it wrote.
    pub stopped: bool,
    /// It printed more than it was allowed to, and was stopped.
    pub cut: bool,
}

/// The longest output read, in bytes.
pub(crate) const STDOUT_MAX: u64 = 256 << 20;

/// Run `argv` for at most `seconds` of processor time, writing no file
/// over `file_max` bytes, and read what it prints up to `stdout_max`.
///
/// It finds no program of its own: `bsdtar` reads the usual compressions
/// itself, and hands others to whatever is installed (`lrzip`, `lzop`),
/// which a file only has to start with the right bytes for. Names are
/// UTF-8 whatever the caller's locale, as `bsdtar` refuses others in C.
pub(crate) fn run(
    argv: &[OsString],
    seconds: u64,
    file_max: u64,
    stdout_max: u64,
) -> Result<Output, Error> {
    let program = argv.first().map(|a| a.to_string_lossy().into_owned());
    let program = program.unwrap_or_default();
    let mut child = Command::new("sh")
        .args([
            "-c",
            // A limit that cannot be set is one that is lower already.
            "limit() { ulimit \"$1\" \"$2\" 2>/dev/null || \
             [ \"$(ulimit -H \"$1\")\" != unlimited ]; }\n\
             limit -t \"$1\" && limit -f \"$2\" || exit 126\n\
             program=$(command -v \"$3\") || exit 127\n\
             shift 3; PATH=/nonexistent; export PATH; exec \"$program\" \"$@\"",
            "sh",
        ])
        .arg(seconds.to_string())
        // In the blocks of 512 bytes POSIX counts it in, and no more of
        // them than a shell can count: 4 PiB is no limit either.
        .arg((file_max.min(1 << 52) / 512 + 1).to_string())
        .args(argv)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::io(format!("running {program}")))?;
    // Read beside stdout, or a full pipe would stop the program.
    let mut stderr = child.stderr.take().expect("piped");
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.by_ref().take(64 << 10).read_to_end(&mut text);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&text).into_owned()
    });
    let mut stdout = Vec::new();
    let pipe = child.stdout.take().expect("piped");
    let mut pipe = pipe.take(stdout_max.saturating_add(1));
    let read = pipe.read_to_end(&mut stdout);
    let cut = stdout.len() as u64 > stdout_max;
    if cut {
        let _ = child.kill();
    }
    drop(pipe);
    let status = child
        .wait()
        .map_err(Error::io(format!("running {program}")))?;
    let stderr = errors.join().unwrap_or_default();
    read.map_err(Error::io(format!("reading {program}'s output")))?;
    match status.code() {
        Some(126) => return Err(Error::too_much("the limits cannot be set")),
        Some(127) => return Err(Error::NoBsdtar),
        _ => {}
    }
    Ok(Output {
        ok: status.success(),
        stdout,
        stderr,
        // Killed, by SIGXCPU, SIGXFSZ or the SIGKILL that follows.
        stopped: status.signal().is_some() && !cut,
        cut,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<OsString> {
        let script = format!("PATH=/usr/bin:/bin; {script}");
        ["sh", "-c", &script].map(OsString::from).to_vec()
    }

    #[test]
    fn output_is_read_up_to_its_limit() {
        let out = run(&sh("echo out; echo err >&2"), 10, 1 << 20, 100).unwrap();
        assert!(out.ok && !out.cut && !out.stopped);
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, "err\n");
        assert_eq!(
            run(&sh("echo out"), 10, u64::MAX, u64::MAX).unwrap().stdout,
            b"out\n"
        );
        let out = run(&sh("while :; do echo more; done"), 10, 1 << 20, 100).unwrap();
        assert!(out.cut && !out.stopped);
        let out = run(&sh("exit 3"), 10, 1 << 20, 100).unwrap();
        assert!(!out.ok && !out.stopped);
    }

    #[test]
    fn a_run_is_stopped_at_its_limits() {
        // One second of processor time, for a loop with no end.
        let out = run(&sh("while :; do :; done"), 1, 1 << 20, 100).unwrap();
        assert!(out.stopped, "{out:?}");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big");
        let script = format!("exec head -c 1000000 /dev/zero > '{}'", file.display());
        let out = run(&sh(&script), 10, 4096, 100).unwrap();
        assert!(!out.ok, "{out:?}");
        assert!(std::fs::metadata(&file).unwrap().len() < 100_000);
    }

    #[test]
    fn a_lower_limit_that_is_there_already_is_kept() {
        let script = "ulimit -t 5; ulimit -f 100; exec \"$0\" \"$@\"";
        let me = std::env::current_exe().unwrap();
        let out = Command::new("sh")
            .args(["-c", script])
            .arg(me)
            .args(["--exact", "run::tests::output_is_read_up_to_its_limit"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    #[test]
    fn a_missing_program_is_said_to_be_missing_and_none_other_is_found() {
        let e = run(&["no-such-bsdtar".into()], 10, 1, 1).unwrap_err();
        assert!(matches!(e, Error::NoBsdtar), "{e:?}");
        assert!(e.to_string().contains("sudo dnf install bsdtar"), "{e}");
        let argv = ["sh", "-c", "ls || exit 1"].map(OsString::from);
        assert!(!run(&argv, 10, 1, 1).unwrap().ok);
    }
}
