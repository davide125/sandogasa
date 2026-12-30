// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Narration and command execution for a tool whose steps are commands
//! a person could run by hand (`git`, `gbp`, `centpkg`, `koji`, …), so
//! that someone following along learns the workflow, or checks the
//! tool, and could do it without it.
//!
//! `--explain` runs each command after narrating it and showing it
//! exactly as it would be typed, pausing for Enter first; `--dry-run`
//! narrates without running anything; the two together are a tutorial.
//! A plain run just does the work. Output goes through `anstream`,
//! which strips color when the stream isn't a terminal or `NO_COLOR`
//! is set, so piped output stays clean.
//!
//! Extracted from dbranch, whose `--explain` the workspace rule names
//! as the model; see `tools/dbranch/CLAUDE.md` for the contract.

use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anstyle::{AnsiColor, Style};

/// A stage command exited non-zero. Carries the exit code so the
/// process can propagate the real status instead of a generic `1`.
#[derive(Debug)]
#[non_exhaustive]
pub struct StageFailure {
    pub command: String,
    pub code: i32,
    /// Why, in the command's own words, where they are known: a line, or
    /// several.
    pub reason: Option<String>,
}

impl StageFailure {
    /// `command` exited with `code`, for no known reason.
    pub fn new(command: impl Into<String>, code: i32) -> Self {
        Self {
            command: command.into(),
            code,
            reason: None,
        }
    }

    /// The same failure, with the reason.
    pub fn with_reason(mut self, reason: Option<String>) -> Self {
        self.reason = reason;
        self
    }
}

impl std::fmt::Display for StageFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} exited with status {}", self.command, self.code)?;
        match self.reason.as_deref() {
            None => Ok(()),
            Some(reason) if !reason.contains('\n') => write!(f, ": {reason}"),
            Some(reason) => {
                write!(f, ":")?;
                reason.lines().try_for_each(|line| write!(f, "\n  {line}"))
            }
        }
    }
}

impl std::error::Error for StageFailure {}

/// Whether [`hold_output`] was called.
static HELD: AtomicBool = AtomicBool::new(false);

/// Controls how steps are narrated and whether they execute.
pub struct Ui {
    /// Narrate each step and run it (follow-along / sanity-check).
    pub explain: bool,
    /// Narrate without running anything.
    pub dry_run: bool,
    /// Suppress shelled-out tool output, surfacing it only on failure.
    pub quiet: bool,
}

impl Ui {
    /// Whether steps are narrated (either teaching mode is on).
    fn narrating(&self) -> bool {
        self.explain || self.dry_run
    }

    /// Print a step heading (only when narrating).
    pub fn step(&self, describe: &str) {
        if !self.narrating() {
            return;
        }
        let s = Style::new().bold();
        anstream::println!("\n{}» {describe}{}", s.render(), s.render_reset());
    }

    /// Print a command exactly as it would be typed (only when
    /// narrating), so it can be copy-pasted.
    pub fn show_command(&self, argv: &[String]) {
        if !self.narrating() {
            return;
        }
        print_command(argv);
    }

    /// In `--explain`, pause for Enter before proceeding; a no-op
    /// otherwise. For steps that aren't a single `run_*` call (e.g.
    /// the `glab ci list` poll loop) the caller invokes this after
    /// `show_command` to keep the step-through walkthrough contract.
    pub fn pause_if_explain(&self) {
        if self.explain {
            self.pause();
        }
    }

    /// In `--explain` (real runs only), show `git diff` for the paths
    /// dbranch just edited by hand — resolving the changelog conflict,
    /// normalizing the entry, the gbp.conf / salsa-ci.yml tweaks — and
    /// pause, so the user sees the change before it's committed. `git
    /// diff` is itself a real command they can run to see the same
    /// thing. No-op outside `--explain` and under `--dry-run` (nothing
    /// was edited).
    pub fn explain_diff(&self, repo: &Path, paths: &[&str]) {
        self.explain_diff_with(repo, paths, false);
    }

    /// Like [`explain_diff`](Self::explain_diff) but shows *staged*
    /// changes (`git diff --cached`) — for a freshly created file, which
    /// must be `git add`ed first and so isn't visible in the unstaged
    /// diff.
    pub fn explain_diff_cached(&self, repo: &Path, paths: &[&str]) {
        self.explain_diff_with(repo, paths, true);
    }

    /// Shared core of [`explain_diff`](Self::explain_diff) /
    /// [`explain_diff_cached`](Self::explain_diff_cached): run
    /// `git diff [--cached] -- <paths>` and pause.
    fn explain_diff_with(&self, repo: &Path, paths: &[&str], cached: bool) {
        if !self.explain || self.dry_run {
            return;
        }
        let mut cmd = Command::new("git");
        cmd.args(["--no-pager", "diff"]);
        if cached {
            cmd.arg("--cached");
        }
        let _ = cmd.arg("--").args(paths).current_dir(repo).status();
        self.pause_with("[Enter to continue]");
    }

    /// Ask a yes/no question (default **yes**) and return the answer.
    /// Empty input / EOF → yes; only `n`/`no` is a no. The caller is
    /// responsible for only prompting when interactive.
    pub fn confirm(&self, question: &str) -> bool {
        crate::confirm(question, true).unwrap_or(true)
    }

    /// Ask a yes/no question defaulting to **no** (`[y/N]`) — for a
    /// safety prompt where the cautious choice is *not* to proceed (e.g.
    /// "the package isn't in this PPA — upload anyway?"). Only `y`/`yes`
    /// is a yes; empty input / EOF → no. The caller is responsible for
    /// only prompting when interactive.
    pub fn confirm_default_no(&self, question: &str) -> bool {
        crate::confirm(question, false).unwrap_or(false)
    }

    /// Offer a numbered choice on stderr and read the pick from stdin;
    /// `None` on EOF or a non-answer. The caller is responsible for
    /// only prompting when interactive.
    pub fn choose(&self, question: &str, options: &[String]) -> Option<usize> {
        choose_from(
            question,
            options,
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )
    }

    /// In `--explain`, wait for the user to press Enter before
    /// running the command just shown (a step-through walkthrough).
    /// A non-interactive stdin (EOF) continues without blocking.
    fn pause(&self) {
        self.pause_with("[Enter to run, Ctrl-C to abort]");
    }

    /// Print `prompt` to stderr and wait for a line on stdin (EOF
    /// continues without blocking).
    fn pause_with(&self, prompt: &str) {
        let mut err = std::io::stderr();
        let _ = write!(err, "    {prompt} ");
        let _ = err.flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }

    /// Run a command in `cwd`, narrating it first, and return its exit
    /// code (`0` on success). In `--dry-run` nothing runs and this
    /// returns `Ok(0)`; in `--explain` it pauses for Enter first. A
    /// signal-terminated child reports `1`. In `--quiet` the command's
    /// output is captured and replayed only if it fails, so a normal
    /// run shows just dbranch's own narration.
    pub fn run_status(&self, argv: &[String], cwd: &Path) -> std::io::Result<i32> {
        Ok(self.run_shown(argv, cwd, None)?.code)
    }

    /// [`Ui::run_status`], returning what the command wrote too: always
    /// when its output is captured anyway, and otherwise only for the `git`
    /// command given, which then writes to a pipe instead of the terminal.
    fn run_shown(&self, argv: &[String], cwd: &Path, git: Option<Git>) -> std::io::Result<Said> {
        self.show_command(argv);
        if self.dry_run {
            return Ok(Said::default());
        }
        if self.explain {
            self.pause();
        }
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).current_dir(cwd);
        if !self.quiet {
            if !HELD.load(Ordering::Relaxed) {
                let Some(git) = git else {
                    return Ok(Said {
                        code: cmd.status()?.code().unwrap_or(1),
                        ..Said::default()
                    });
                };
                // git shows progress only on a terminal, unless told to.
                let argv = match std::io::stderr().is_terminal() {
                    true => git.with_progress(argv),
                    false => argv.to_vec(),
                };
                let mut cmd = Command::new(&argv[0]);
                cmd.args(&argv[1..]).current_dir(cwd);
                return run_keeping(cmd, git.keeps_stdout(&argv), None);
            }
            // As `status` has it; `output` would give /dev/null.
            cmd.stdin(Stdio::inherit());
        }
        // Quiet: swallow the tool's chatter, but replay it on failure
        // so a problem is still diagnosable.
        let out = cmd.output()?;
        let code = out.status.code().unwrap_or(1);
        if code != 0 || !self.quiet {
            replay(&out);
        }
        Ok(Said {
            code,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    /// Whether the command exited successfully.
    pub fn run(&self, argv: &[String], cwd: &Path) -> std::io::Result<bool> {
        Ok(self.run_status(argv, cwd)? == 0)
    }

    /// Like [`Ui::run_status`], but captures the command's combined
    /// stdout+stderr alongside the exit code. Used where the tool is
    /// quiet on success (e.g. lintian) and we want to echo + summarize
    /// its output. In `--dry-run` returns `(0, "")` without running.
    pub fn run_capture(&self, argv: &[String], cwd: &Path) -> std::io::Result<(i32, String)> {
        self.show_command(argv);
        if self.dry_run {
            return Ok((0, String::new()));
        }
        if self.explain {
            self.pause();
        }
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(cwd)
            .output()?;
        let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
        combined.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok((out.status.code().unwrap_or(1), combined))
    }

    /// Run a query command with stdin on `/dev/null` and capture its
    /// stdout and stderr separately, returning the exit code too. The
    /// null stdin keeps an interactive tool from blocking on a prompt
    /// (glab's `ci status` action menu only appears with a TTY on
    /// stdin). Unlike [`Ui::run_status`] this neither narrates nor
    /// pauses — it's a silent probe meant to be called repeatedly in a
    /// poll loop. The caller is responsible for the `--dry-run` guard.
    pub fn run_query(&self, argv: &[String], cwd: &Path) -> std::io::Result<(i32, String, String)> {
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()?;
        Ok((
            out.status.code().unwrap_or(1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    /// Like [`Ui::run_required`], but feeding `input` to the command's
    /// stdin. Narrated as `echo '<input>' | <command>` so the printed
    /// line still reproduces the step by hand (for a tool that reads
    /// its data from stdin, like `debusine workflow start --data -`).
    pub fn run_required_with_input(
        &self,
        input: &str,
        argv: &[String],
        cwd: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut shown = vec![
            "echo".to_string(),
            input.trim_end().to_string(),
            "|".to_string(),
        ];
        shown.extend(argv.iter().cloned());
        self.show_command_raw(&shown, 2);
        if self.dry_run {
            return Ok(());
        }
        if self.explain {
            self.pause();
        }
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).current_dir(cwd);
        if let Some(git) = Git::of(argv) {
            let said = run_keeping(cmd, git.keeps_stdout(argv), Some(input))?;
            return said.required(shown.join(" "), true);
        }
        let mut child = cmd.stdin(Stdio::piped()).spawn()?;
        feed(&mut child, input)?;
        let said = Said {
            code: child.wait()?.code().unwrap_or(1),
            ..Said::default()
        };
        said.required(shown.join(" "), false)
    }

    /// Like [`Ui::run_status`], but writing the command's stdout to
    /// `file` (relative to `cwd`, replaced if it exists), byte for byte:
    /// for output that need not be UTF-8, such as a diff. Narrated as
    /// `<command> > <file>`. A child killed by a signal, whose output is
    /// cut short, reports 128 plus the signal, as a shell does.
    pub fn run_to_file(&self, argv: &[String], file: &Path, cwd: &Path) -> std::io::Result<i32> {
        let mut shown = argv.to_vec();
        shown.push(">".to_string());
        shown.push(file.display().to_string());
        self.show_command_raw(&shown, argv.len());
        if self.dry_run {
            return Ok(0);
        }
        if self.explain {
            self.pause();
        }
        let status = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(cwd)
            .stdout(std::fs::File::create(cwd.join(file))?)
            .status()?;
        let signal = || std::os::unix::process::ExitStatusExt::signal(&status);
        let code = status.code().or_else(|| Some(128 + signal()?));
        Ok(code.unwrap_or(1))
    }

    /// [`Ui::show_command`] with the argument at `raw_at` printed as
    /// is (a shell operator such as `|`, which must not be quoted).
    fn show_command_raw(&self, argv: &[String], raw_at: usize) {
        if !self.narrating() {
            return;
        }
        let line = argv
            .iter()
            .enumerate()
            .map(|(i, a)| {
                if i == raw_at {
                    a.clone()
                } else {
                    shell_quote(a)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        anstream::println!("{}", styled_line(&line));
    }

    /// Run a command that must succeed; otherwise return a
    /// [`StageFailure`] carrying its exit code so the process can exit
    /// with the same status. For `git`, whose code is 128 for most
    /// errors, it has git's own message too.
    pub fn run_required(
        &self,
        argv: &[String],
        cwd: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let git = Git::of(argv);
        self.run_shown(argv, cwd, git)?
            .required(argv.join(" "), git.is_some())
    }
}

/// A command as a person would type it, each argument quoted for the
/// shell where it needs to be: what `--explain` shows, for a tool that
/// also prints a command outside the narration (in a confirmation, or
/// as the next step to run).
pub fn command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `argv` as [`Ui::show_command`] prints it while narrating: indented,
/// after a dim `$`, in bold green, so a command the tool tells the user
/// to run, or asks before running, stands out the same way.
fn styled_command(argv: &[String]) -> String {
    styled_line(&command_line(argv))
}

/// A command line already quoted, styled as [`styled_command`] says.
fn styled_line(line: &str) -> String {
    let prompt = Style::new().fg_color(Some(AnsiColor::BrightBlack.into()));
    let cmd = Style::new().fg_color(Some(AnsiColor::Green.into())).bold();
    format!(
        "    {}${} {}{line}{}",
        prompt.render(),
        prompt.render_reset(),
        cmd.render(),
        cmd.render_reset()
    )
}

/// Print `argv` to stdout as `--explain` shows a command, whether or
/// not the run is narrating: for a command in a confirmation, or one
/// the user is told to run next. The color is stripped where stdout is
/// not a terminal.
pub fn print_command(argv: &[String]) {
    anstream::println!("{}", styled_command(argv));
}

/// [`print_command`] to stderr, for a command in a note or a warning.
pub fn eprint_command(argv: &[String]) {
    anstream::eprintln!("{}", styled_command(argv));
}

/// How a command ended, and what it wrote where that was kept.
#[derive(Debug, Default)]
struct Said {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Said {
    /// An error unless `command` succeeded, with the reason if it is git.
    fn required(self, command: String, is_git: bool) -> Result<(), Box<dyn std::error::Error>> {
        if self.code == 0 {
            return Ok(());
        }
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let reason = is_git.then(|| git_reason(&text(&self.stderr), &text(&self.stdout)));
        Err(Box::new(
            StageFailure::new(command, self.code).with_reason(reason.flatten()),
        ))
    }
}

/// Where a command line has git's subcommand.
#[derive(Debug, Clone, Copy)]
struct Git(usize);

impl Git {
    /// `None` for another command. `env NAME=value git …` is one of git.
    fn of(argv: &[String]) -> Option<Self> {
        let env = argv.first().is_some_and(|word| word == "env");
        let set = argv.iter().skip(1).take_while(|word| word.contains('='));
        let at = if env { 1 + set.count() } else { 0 };
        (argv.get(at)? == "git").then_some(Git(at + 1))
    }

    fn subcommand(self, argv: &[String]) -> &str {
        argv.get(self.0).map_or("", String::as_str)
    }

    /// `argv` with `--progress`, for a command that shows it by itself on
    /// a terminal.
    fn with_progress(self, argv: &[String]) -> Vec<String> {
        let mut with = argv.to_vec();
        if let "checkout" | "clone" | "fetch" | "merge" | "push" = self.subcommand(argv) {
            with.insert(self.0 + 1, "--progress".to_string());
        }
        with
    }

    /// Whether to keep stdout too, where `git commit` and `git merge` say
    /// what stopped them. Not when they may open an editor, which needs it
    /// to be the terminal.
    fn keeps_stdout(self, argv: &[String]) -> bool {
        let has = |words: &[&str]| argv.iter().any(|word| words.contains(&word.as_str()));
        matches!(self.subcommand(argv), "commit" | "merge")
            && has(&["--no-edit", "-F", "-m"])
            && !has(&["--edit", "-e"])
    }
}

/// How long to wait for the rest of a command's output once it exited.
const OUTPUT_GRACE: Duration = Duration::from_millis(500);

/// Run `cmd`, passing on what it writes as it comes, and keep its stderr
/// and, if asked, its stdout. `input` is for its stdin.
///
/// The output need not end with the command: an SSH connection that is
/// kept open for the next one (`ControlPersist`) holds on to stderr. So
/// this waits only shortly for the end, and never for such a process.
fn run_keeping(mut cmd: Command, stdout: bool, input: Option<&str>) -> std::io::Result<Said> {
    cmd.stderr(Stdio::piped());
    if stdout {
        cmd.stdout(Stdio::piped());
    }
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    let stderr = child
        .stderr
        .take()
        .map(|from| Kept::of(from, std::io::stderr()));
    let stdout = child
        .stdout
        .take()
        .map(|from| Kept::of(from, std::io::stdout()));
    if let Some(input) = input {
        feed(&mut child, input)?;
    }
    let code = child.wait()?.code().unwrap_or(1);
    Ok(Said {
        code,
        stdout: stdout.map(Kept::finish).unwrap_or_default(),
        stderr: stderr.map(Kept::finish).unwrap_or_default(),
    })
}

/// Write `input` to a command's stdin and close it.
///
/// A command can exit without reading all of its input, which closes the
/// pipe under the write: its exit status says how it went, not the broken
/// pipe.
fn feed(child: &mut std::process::Child, input: &str) -> std::io::Result<()> {
    let Some(mut stdin) = child.stdin.take() else {
        return Ok(());
    };
    match stdin.write_all(input.as_bytes()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e),
        _ => Ok(()),
    }
}

/// One stream of a command, copied by a thread of its own.
struct Kept {
    bytes: Arc<Mutex<Vec<u8>>>,
    end: mpsc::Receiver<()>,
}

impl Kept {
    fn of(mut from: impl Read + Send + 'static, mut to: impl Write + Send + 'static) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (ended, end) = mpsc::channel();
        let kept = Arc::clone(&bytes);
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            loop {
                let n = match from.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let _ = to.write_all(&chunk[..n]).and_then(|()| to.flush());
                if let Ok(mut kept) = kept.lock() {
                    kept.extend_from_slice(&chunk[..n]);
                }
            }
            let _ = ended.send(());
        });
        Self { bytes, end }
    }

    /// What there is of the stream, once the command exited.
    fn finish(self) -> Vec<u8> {
        let _ = self.end.recv_timeout(OUTPUT_GRACE);
        (self.bytes.lock())
            .map(|bytes| bytes.clone())
            .unwrap_or_default()
    }
}

/// Why git failed, from what it wrote: the errors in its stderr, or what
/// stopped a merge or commit, which is in its stdout, or else the last
/// lines it wrote, such as a hook's or those of a translated git.
/// `None` when it gave no reason.
fn git_reason(stderr: &str, stdout: &str) -> Option<String> {
    const LAST: usize = 5;
    let (lines, said) = (plain_lines(stderr), plain_lines(stdout));
    let mut told = marked_errors(&lines);
    if told.is_empty() {
        let stops = |line: &&String| {
            [
                "Automatic merge failed",
                "CONFLICT ",
                "no changes added to commit",
                "nothing added to commit",
                "nothing to commit",
            ]
            .iter()
            .any(|start| line.starts_with(start))
        };
        told = said.iter().filter(stops).cloned().collect();
    }
    for lines in [lines, said] {
        if told.is_empty() {
            told = lines.into_iter().filter(|line| !line.is_empty()).collect();
            told.drain(..told.len().saturating_sub(LAST));
        }
    }
    (!told.is_empty()).then(|| told.join("\n").trim().to_string())
}

/// The lines git wrote, without progress, hints, or what would drive a
/// terminal; an empty one stays, as it separates.
fn plain_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_end)
        // Progress is written over itself, up to its `done`, or to an error
        // that ends it.
        .map(|line| line.rsplit('\r').next().unwrap_or_default())
        .filter(|line| !line.contains("% (") && !line.ends_with(", done."))
        .filter(|line| !line.starts_with("hint:"))
        .map(|line| {
            line.replace("\u{1b}[K", "")
                .replace('\t', "    ")
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        })
        .collect()
}

/// The lines git marks as errors, and those that belong to them: what is
/// listed under one, what follows one that ends in a colon (gpg's words),
/// what a server says, and what is right before a `fatal:` (ssh's) or a
/// push that failed before the server answered (a `pre-push` hook's).
fn marked_errors(lines: &[String]) -> Vec<String> {
    const BEFORE: usize = 3;
    let marked = |line: &str| {
        ["error: ", "fatal: ", " ! ["]
            .iter()
            .any(|mark| line.starts_with(mark))
    };
    if !lines.iter().any(|line| marked(line)) {
        return Vec::new();
    }
    let answered = lines.iter().any(|line| line.starts_with(" ! ["));
    let follows = |line: &str| {
        line.starts_with("fatal: ")
            || (!answered && line.starts_with("error: failed to push some refs"))
    };
    let mut keep = vec![false; lines.len()];
    let (mut in_error, mut quoting) = (false, false);
    for (at, line) in lines.iter().enumerate() {
        if marked(line) {
            if follows(line) {
                let before = (0..at).rev().take(BEFORE);
                for near in before.take_while(|&near| !lines[near].is_empty()) {
                    keep[near] = true;
                }
            }
            (in_error, quoting) = (true, line.ends_with(':'));
        } else if line.is_empty() {
            (in_error, quoting) = (false, false);
        } else {
            in_error &= quoting || line.starts_with("    ");
        }
        let server = line
            .strip_prefix("remote:")
            .is_some_and(|said| !said.trim().is_empty());
        keep[at] |= in_error || server;
    }
    let kept = lines.iter().zip(keep).filter(|(_, keep)| *keep);
    kept.map(|(line, _)| line.clone()).collect()
}

/// Print the output a command left. For a test that called
/// [`hold_output`], it goes through the print macros. Otherwise it is
/// written as it is, whatever its encoding, and a closed pipe is ignored,
/// so the command's status is still reported.
fn replay(out: &Output) {
    if HELD.load(Ordering::Relaxed) {
        print!("{}", String::from_utf8_lossy(&out.stdout));
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
    } else {
        let _ = std::io::stdout().write_all(&out.stdout);
        let _ = std::io::stderr().write_all(&out.stderr);
    }
}

/// Have [`Ui::run_status`] print a command's output through the print
/// macros once the command ends, for the rest of the process. `cargo test`
/// then shows it only for a test that fails; what a command writes to the
/// terminal itself is shown for every test.
///
/// A test's fixture calls this. It is a switch rather than a part of the
/// `test-support` feature, because `cargo test` builds the tool's own
/// binary with that feature too, and there a person has to see output and
/// prompts as they come.
#[cfg(any(test, feature = "test-support"))]
pub fn hold_output() {
    HELD.store(true, Ordering::Relaxed);
}

/// Quote an argument for display so the printed line is copy-paste
/// safe. Leaves shell-safe tokens (including Debian version chars
/// `~+:`) unquoted; single-quotes anything else.
pub fn shell_quote(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    let safe = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/=~+:,".contains(c));
    if safe {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// [`Ui::choose`], listing the options on `out` and reading the pick
/// from `input`.
fn choose_from(
    question: &str,
    options: &[String],
    input: &mut dyn std::io::BufRead,
    out: &mut dyn std::io::Write,
) -> Option<usize> {
    for (i, option) in options.iter().enumerate() {
        let _ = writeln!(out, "  {}) {option}", i + 1);
    }
    let _ = write!(out, "{question} [1-{}]: ", options.len());
    let _ = out.flush();
    let mut line = String::new();
    input.read_line(&mut line).ok()?;
    let n: usize = line.trim().parse().ok()?;
    (1..=options.len()).contains(&n).then(|| n - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_leaves_simple_and_version_tokens_bare() {
        assert_eq!(shell_quote("git"), "git");
        assert_eq!(
            shell_quote("../damo_3.2.8-1~questing+1.dsc"),
            "../damo_3.2.8-1~questing+1.dsc"
        );
        assert_eq!(shell_quote("3.2.8-1~questing+1"), "3.2.8-1~questing+1");
    }

    #[test]
    fn input_is_fed_to_the_command_and_narrated_as_a_pipe() {
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        let sh = |script: &str| ["sh", "-c", script].map(String::from).to_vec();
        ui.run_required_with_input(
            "hello\n",
            &sh("read x; test \"$x\" = hello"),
            Path::new("."),
        )
        .unwrap();
        let err = ui
            .run_required_with_input("hello\n", &sh("exit 3"), Path::new("."))
            .unwrap_err();
        let failure = err.downcast_ref::<StageFailure>().unwrap();
        assert_eq!(failure.code, 3);
        assert_eq!(failure.command, "echo hello | sh -c exit 3");
        // More input than a pipe holds, to a command that reads none of
        // it: still its exit status, not a broken pipe.
        let big = "x".repeat(1 << 20);
        let err = ui
            .run_required_with_input(&big, &sh("exit 4"), Path::new("."))
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<StageFailure>().map(|f| f.code),
            Some(4),
            "{err}"
        );
        // A dry run narrates the pipe and runs nothing.
        let dry = Ui {
            dry_run: true,
            ..ui
        };
        dry.run_required_with_input("hello\n", &sh("exit 3"), Path::new("."))
            .unwrap();
    }

    #[test]
    fn output_goes_to_the_file_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        let argv = ["sh", "-c", "printf '\\351\\n'; exit 1"].map(String::from);
        let file = Path::new("out");
        assert_eq!(ui.run_to_file(&argv, file, dir.path()).unwrap(), 1);
        let path = dir.path().join(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"\xe9\n");
        // Killed partway is no ordinary failure.
        let killed = ["sh", "-c", "kill -9 $$"].map(String::from);
        assert_eq!(ui.run_to_file(&killed, file, dir.path()).unwrap(), 137);
        // A dry run leaves the file alone.
        let dry = Ui {
            dry_run: true,
            ..ui
        };
        let other = Path::new("other");
        assert_eq!(dry.run_to_file(&argv, other, dir.path()).unwrap(), 0);
        assert!(!dir.path().join(other).exists());
    }

    #[test]
    fn a_diff_is_shown_only_while_explaining_a_real_run() {
        // Neither runs git here: one is not explaining, the other a dry
        // run, where nothing was edited.
        let plain = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        plain.explain_diff(Path::new("/nonexistent"), &["x"]);
        let dry = Ui {
            explain: true,
            dry_run: true,
            quiet: false,
        };
        dry.explain_diff_cached(Path::new("/nonexistent"), &["x"]);
    }

    #[test]
    fn a_command_is_printed_to_either_stream() {
        let argv = ["cbspkg", "upload-sources"].map(String::from);
        print_command(&argv);
        eprint_command(&argv);
    }

    #[test]
    fn a_choice_is_listed_and_read_by_number() {
        let options = ["keep", "replace"].map(String::from);
        let pick = |answer: &str| {
            let mut out = Vec::new();
            let n = choose_from("which?", &options, &mut answer.as_bytes(), &mut out);
            (n, String::from_utf8(out).unwrap())
        };
        let (n, shown) = pick("2\n");
        assert_eq!(n, Some(1));
        assert_eq!(shown, "  1) keep\n  2) replace\nwhich? [1-2]: ");
        // Out of range, not a number, or no answer at all: no choice.
        for answer in ["3\n", "0\n", "two\n", ""] {
            assert_eq!(pick(answer).0, None, "{answer:?}");
        }
    }

    #[test]
    fn a_stage_failure_names_the_command_and_its_status() {
        let failure = || StageFailure::new("git push", 2);
        assert_eq!(failure().to_string(), "git push exited with status 2");
        for (reason, shown) in [
            ("fatal: no", "git push exited with status 2: fatal: no"),
            ("a\nb", "git push exited with status 2:\n  a\n  b"),
        ] {
            let failure = failure().with_reason(Some(reason.into()));
            assert_eq!(failure.to_string(), shown);
        }
    }

    #[test]
    fn a_failed_git_step_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let git = |words: &[&str]| -> Vec<String> {
            std::iter::once("git")
                .chain(words.iter().copied())
                .map(String::from)
                .collect()
        };
        for quiet in [false, true] {
            let ui = Ui {
                explain: false,
                dry_run: false,
                quiet,
            };
            ui.run_required(&git(&["init", "-q"]), dir.path()).unwrap();
            let argv = git(&["merge", "nowhere"]);
            let err = ui.run_required(&argv, dir.path()).unwrap_err();
            let failure = err.downcast_ref::<StageFailure>().unwrap();
            assert_ne!(failure.code, 0);
            let reason = failure.reason.as_deref().expect("git's message");
            assert!(reason.contains("nowhere"), "{reason}");
            // Another command's exit code and output are its own.
            let sh = ["sh", "-c", "echo no >&2; exit 3"].map(String::from);
            let err = ui.run_required(&sh, dir.path()).unwrap_err();
            assert_eq!(
                err.to_string(),
                "sh -c echo no >&2; exit 3 exited with status 3"
            );
        }
    }

    #[test]
    fn a_failed_commit_or_merge_says_why_from_its_stdout() {
        let dir = tempfile::tempdir().unwrap();
        let git = |words: &str| -> Vec<String> {
            let as_someone = "env LC_ALL=C GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=T \
                              GIT_AUTHOR_EMAIL=t@x GIT_COMMITTER_NAME=T \
                              GIT_COMMITTER_EMAIL=t@x git";
            (as_someone.split_whitespace().chain(words.split(' ')))
                .map(String::from)
                .collect()
        };
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        let ok = |words: &str| ui.run_required(&git(words), dir.path()).unwrap();
        let reason = |words: &str| {
            let err = ui.run_required(&git(words), dir.path()).unwrap_err();
            let failure = err.downcast_ref::<StageFailure>().unwrap();
            failure.reason.clone().unwrap_or_default()
        };
        let write = |text: &str| std::fs::write(dir.path().join("a"), text).unwrap();
        ok("init -q -b main");
        write("1\n");
        ok("add a");
        ok("commit -q -m 1");
        assert!(reason("commit -m 2").starts_with("nothing to commit"));
        ok("checkout -q -b other");
        write("2\n");
        ok("commit -q -a -m 2");
        ok("checkout -q main");
        write("3\n");
        ok("commit -q -a -m 3");
        let conflict = reason("merge --no-edit other");
        assert!(
            conflict.starts_with("CONFLICT (content): ") && conflict.contains("conflict in a"),
            "{conflict}"
        );
        // Also for one that reads its message from stdin.
        let argv = git("commit --file=/nowhere -F -");
        let err = ui
            .run_required_with_input("x\n", &argv, dir.path())
            .unwrap_err();
        let failure = err.downcast_ref::<StageFailure>().unwrap();
        assert!(failure.command.starts_with("echo x | env "));
        assert!(failure.reason.is_some(), "{err}");
    }

    #[test]
    fn output_is_kept_without_waiting_for_who_holds_it() {
        let run = |script: &str, stdout: bool| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            let said = run_keeping(cmd, stdout, Some("in\n")).unwrap();
            let text = |bytes| String::from_utf8(bytes).unwrap();
            (said.code, text(said.stdout), text(said.stderr))
        };
        let script = "read x; echo $x; echo a >&2; exit 4";
        assert_eq!(run(script, true), (4, "in\n".into(), "a\n".into()));
        assert_eq!(run(script, false), (4, String::new(), "a\n".into()));
        let start = std::time::Instant::now();
        let (code, _, pid) = run("sleep 30 & echo $! >&2; exit 5", false);
        assert!(start.elapsed() < Duration::from_secs(15));
        assert_eq!(code, 5);
        let _ = Command::new("kill").arg(pid.trim()).status();
    }

    #[test]
    fn a_git_command_is_told_by_its_words() {
        let words = |line: &str| -> Vec<String> { line.split(' ').map(String::from).collect() };
        for (line, shown) in [
            ("git push origin", "git push --progress origin"),
            (
                "env A=b C=d git fetch x",
                "env A=b C=d git fetch --progress x",
            ),
            ("git commit -m x", "git commit -m x"),
            ("git", "git"),
        ] {
            let argv = words(line);
            let git = Git::of(&argv).expect(line);
            assert_eq!(git.with_progress(&argv).join(" "), shown);
        }
        for line in ["gbp push", "env A=b gbp tag", "env", "echo git"] {
            assert!(Git::of(&words(line)).is_none(), "{line}");
        }
        for (line, kept) in [
            ("git commit -m x", true),
            ("git merge --no-edit x", true),
            ("git commit -m x -e", false),
            ("git commit", false),
            ("git push -m", false),
        ] {
            let argv = words(line);
            assert_eq!(Git::of(&argv).unwrap().keeps_stdout(&argv), kept, "{line}");
        }
    }

    #[test]
    fn gits_reason_is_picked_from_its_output() {
        for (stderr, reason) in [
            (
                "Author identity unknown\n\n*** Please tell me who you are.\n\n\
                 fatal: empty ident name (for <>) not allowed\n",
                Some("fatal: empty ident name (for <>) not allowed"),
            ),
            (
                "Counting objects: 33% (1/3)\rCounting objects: 100% (3/3)\nTo x\n ! [rejected]  main -> main (fetch first)\n\
                 error: failed to push some refs to 'x'\nhint: Updates were rejected\n",
                Some(
                    "! [rejected]  main -> main (fetch first)\n\
                     error: failed to push some refs to 'x'",
                ),
            ),
            (
                "error: these would be overwritten:\n\ta.c\n\tb.c\n\nAborting\n",
                Some("error: these would be overwritten:\n    a.c\n    b.c"),
            ),
            (
                "error: gpg failed to sign the data:\ngpg: signing failed: No secret key\n\n\
                 fatal: failed to write commit object\n",
                Some(
                    "error: gpg failed to sign the data:\n\
                     gpg: signing failed: No secret key\n\
                     fatal: failed to write commit object",
                ),
            ),
            (
                "Warning: added x.\n\nt@x: Permission denied (publickey).\n\
                 fatal: Could not read from remote repository.\n\nPlease make sure\n",
                Some(
                    "t@x: Permission denied (publickey).\n\
                     fatal: Could not read from remote repository.",
                ),
            ),
            (
                "remote: \nremote: You are not allowed to push\nTo x\n\
                  \x20! [remote rejected] a -> a (pre-receive hook declined)\n",
                Some(
                    "remote: You are not allowed to push\n\
                     \x20! [remote rejected] a -> a (pre-receive hook declined)",
                ),
            ),
            (
                "spec does not match\nerror: failed to push some refs to 'x'\n",
                Some("spec does not match\nerror: failed to push some refs to 'x'"),
            ),
            (
                "Receiving objects: 45% (9/20)\rerror: RPC failed\u{1b}[K\nfatal: early EOF\n",
                Some("error: RPC failed\nfatal: early EOF"),
            ),
            // A hook's own words, and what would drive a terminal.
            ("1\n2\n3\n4\n5\n6 \u{1b}[2J\n", Some("2\n3\n4\n5\n6 [2J")),
            (
                "Updating files: 50% (4/9)\rUpdating files: 100% (9/9), done.\n",
                None,
            ),
            ("\n", None),
            ("", None),
        ] {
            assert_eq!(git_reason(stderr, "").as_deref(), reason, "{stderr:?}");
        }
        let stdout = "Auto-merging a\nCONFLICT (content): Merge conflict in a\n";
        assert_eq!(
            git_reason("Updating files: 100% (9/9), done.\n", stdout).as_deref(),
            Some("CONFLICT (content): Merge conflict in a")
        );
        // In German.
        let stdout = "KONFLIKT (Inhalt): Merge-Konflikt in a\n";
        assert_eq!(git_reason("", stdout).as_deref(), Some(stdout.trim()));
    }

    #[test]
    fn run_required_propagates_exit_code() {
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        let err = ui
            .run_required(
                &["sh".to_string(), "-c".to_string(), "exit 7".to_string()],
                Path::new("."),
            )
            .unwrap_err();
        let failure = err
            .downcast_ref::<StageFailure>()
            .expect("a StageFailure with the child's code");
        assert_eq!(failure.code, 7);
    }

    #[test]
    fn run_query_captures_stdout_with_null_stdin() {
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: false,
        };
        // Reads stdin; null stdin means it gets EOF and prints nothing
        // extra, proving the probe can't hang on input.
        let (code, out, _err) = ui
            .run_query(
                &[
                    "sh".to_string(),
                    "-c".to_string(),
                    "echo 'Pipeline state: success'; cat".to_string(),
                ],
                Path::new("."),
            )
            .unwrap();
        assert_eq!(code, 0);
        assert!(out.contains("Pipeline state: success"));
    }

    #[test]
    fn quiet_run_status_still_reports_exit_code() {
        // Quiet swallows output but the exit code is unaffected, so a
        // failing command still propagates through run_required.
        let ui = Ui {
            explain: false,
            dry_run: false,
            quiet: true,
        };
        assert_eq!(
            ui.run_status(
                &[
                    "sh".to_string(),
                    "-c".to_string(),
                    "echo hi; exit 3".to_string()
                ],
                Path::new("."),
            )
            .unwrap(),
            3
        );
        assert!(ui.run(&["true".to_string()], Path::new(".")).unwrap());
    }

    /// Not a test of its own: the next one runs it in a process of its
    /// own, since the switch stays on.
    #[test]
    #[ignore = "run by held_output_is_shown_only_for_a_failing_test"]
    fn runs_a_command_with_output_held() {
        hold_output();
        for quiet in [false, true] {
            let ui = Ui {
                explain: false,
                dry_run: false,
                quiet,
            };
            let script = format!("echo out-{quiet}; echo err-{quiet} >&2; exit 3");
            let argv = ["sh", "-c", &script].map(String::from);
            assert_eq!(ui.run_status(&argv, Path::new(".")).unwrap(), 3);
        }
        assert!(std::env::var_os("SANDOGASA_TEST_FAIL").is_none());
    }

    #[test]
    fn held_output_is_shown_only_for_a_failing_test() {
        let run = |fail: bool| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args(["--ignored", "runs_a_command_with_output_held"]);
            if fail {
                cmd.env("SANDOGASA_TEST_FAIL", "1");
            }
            let out = cmd.output().unwrap();
            let text = [out.stdout, out.stderr].concat();
            (out.status.success(), String::from_utf8(text).unwrap())
        };
        let (passed, text) = run(false);
        assert!(passed && text.contains("1 passed"), "{text}");
        let (failed, shown) = run(true);
        assert!(!failed, "{shown}");
        for line in ["out-false", "err-false", "out-true", "err-true"] {
            assert!(!text.contains(line), "{text}");
            assert!(shown.contains(line), "{shown}");
        }
    }

    #[test]
    fn a_command_line_quotes_only_what_needs_it() {
        let argv: Vec<String> = ["cbs", "build", "t", "git+https://x/y.git#abc"]
            .map(String::from)
            .to_vec();
        assert_eq!(command_line(&argv), "cbs build t 'git+https://x/y.git#abc'");
        // As --explain shows it: after a `$`, the same quoting, in color.
        let styled = styled_command(&argv);
        assert!(styled.starts_with("    "), "{styled:?}");
        assert!(styled.contains("$\u{1b}"), "{styled:?}");
        assert!(styled.contains(&command_line(&argv)), "{styled:?}");
        assert!(
            styled.contains("\u{1b}[32m") || styled.contains("\u{1b}[1m"),
            "{styled:?}"
        );
    }

    #[test]
    fn shell_quote_quotes_spaces_and_specials() {
        assert_eq!(
            shell_quote("Update changelog for 3.2.8-1~questing+1 release"),
            "'Update changelog for 3.2.8-1~questing+1 release'"
        );
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote(""), "''");
    }
}
