// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the tools' tests share, behind the `test-support` feature: a
//! tool lists `sandogasa-config` again under `[dev-dependencies]` with
//! `features = ["test-support"]`.

/// Sets (or unsets) environment variables for its lifetime, restoring
/// what was there when dropped. Callers serialize the tests that use
/// it with `#[serial_test::serial]`, as the environment is the
/// process's.
///
/// A guard that moves the user's config or data (`XDG_CONFIG_HOME`,
/// `XDG_DATA_HOME` or `HOME`) moves the system layer beneath it too,
/// unless the variable relocating that layer is among those given: it
/// points `SANDOGASA_ETC` (for `/etc/<tool>/`) or `SANDOGASA_DATADIR`
/// (for `/usr/share/<tool>/`) at a directory that does not exist
/// beneath the new home, so a test reads nothing the machine running
/// it has installed (#119, #127). Given `HOME` without a layer's XDG
/// variable, it also unsets that variable, which would otherwise keep
/// the user's files where a developer exported them.
pub struct EnvGuard {
    originals: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    pub fn new(vars: &[(&str, &str)]) -> Self {
        let mut guard = Self {
            originals: Vec::with_capacity(vars.len()),
        };
        for (k, v) in vars {
            guard.remember(k);
            // SAFETY: callers serialize with #[serial_test::serial], so
            // no other thread reads these variables meanwhile.
            unsafe { std::env::set_var(k, v) };
        }
        let has = |name: &str| vars.iter().any(|(k, _)| *k == name);
        for layer in LAYERS {
            if has("HOME") && !has(layer.user) {
                guard.remember(layer.user);
                // SAFETY: as above.
                unsafe { std::env::remove_var(layer.user) };
            }
            if let Some(dir) = isolated(vars, layer) {
                guard.remember(layer.system);
                // SAFETY: as above.
                unsafe { std::env::set_var(layer.system, dir) };
            }
        }
        guard
    }

    /// Also unset `vars` for the guard's lifetime: for credentials a
    /// developer may have exported (`GITLAB_TOKEN`), which must not
    /// reach a test.
    pub fn unset(mut self, vars: &[&str]) -> Self {
        for k in vars {
            self.remember(k);
            // SAFETY: as in `new`.
            unsafe { std::env::remove_var(k) };
        }
        self
    }

    fn remember(&mut self, k: &str) {
        if !self.originals.iter().any(|(n, _)| n == k) {
            self.originals.push((k.to_string(), std::env::var(k).ok()));
        }
    }
}

/// Answers for the prompts [`crate::ask`],
/// [`crate::read_line_from_terminal`] and
/// [`crate::read_text_line_from_terminal`] put, given in order, for this
/// thread while the guard lives: a test drives a tool's `config` with
/// them instead of a terminal. A prompt past the last answer is an
/// error, so a run asking more than the test expects fails rather than
/// waiting for input. A `#[tokio::test]` runs on the test's thread, so
/// an async `config` reads them too.
pub struct Answers {
    _private: (),
}

thread_local! {
    /// The answers left, and the prompts put so far.
    static SCRIPT: std::cell::RefCell<Option<(std::collections::VecDeque<String>, Vec<String>)>> =
        const { std::cell::RefCell::new(None) };
}

impl Answers {
    pub fn new(answers: &[&str]) -> Self {
        SCRIPT.with(|s| {
            *s.borrow_mut() = Some((answers.iter().map(|a| a.to_string()).collect(), Vec::new()));
        });
        Self { _private: () }
    }

    /// The prompts put so far, in order.
    pub fn asked(&self) -> Vec<String> {
        SCRIPT.with(|s| {
            s.borrow()
                .as_ref()
                .map(|(_, p)| p.clone())
                .unwrap_or_default()
        })
    }

    /// How many answers are left unread.
    pub fn left(&self) -> usize {
        SCRIPT.with(|s| s.borrow().as_ref().map_or(0, |(a, _)| a.len()))
    }
}

/// Write `script` to `path` as an executable stand-in for an external
/// CLI, which a test may run directly or put on `PATH` for the code
/// under test to run by name.
///
/// Every test that needs an executable file makes it here, never with
/// `std::fs::write` and a mode of its own (`scripts/check-stand-ins.sh`
/// fails on an executable mode written as a literal). A file this process wrote cannot be run while any
/// other test thread is starting a process: the forked child holds a
/// copy of the write handle until it execs, and running the file then
/// fails with "Text file busy" (#316). So the file is written by a
/// `/bin/sh` child instead, and this process never holds it open. The
/// child gets a `PATH` of its own, since a test may have pointed
/// `PATH` at its stand-ins alone.
pub fn install_stand_in(path: &std::path::Path, script: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("/bin/sh to write {}: {e}", path.display()));
    // Closed at the end of the statement, so `cat` sees the end.
    let written = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes());
    // Waited for even when the write failed: a shell that stopped
    // early (no `cat`, a directory that is not there) says why in its
    // status, where the write only sees a broken pipe.
    let status = child.wait().expect("waiting for /bin/sh");
    assert!(
        status.success() && written.is_ok(),
        "writing {} failed: {status}, {written:?}",
        path.display()
    );
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.originals {
            // SAFETY: as in `new`.
            unsafe {
                match v {
                    Some(prev) => std::env::set_var(k, prev),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        SCRIPT.with(|s| *s.borrow_mut() = None);
    }
}

/// Whether an [`Answers`] guard is live on this thread.
pub(crate) fn answering() -> bool {
    SCRIPT.with(|s| s.borrow().is_some())
}

/// The next answer for `prompt` when an [`Answers`] guard is live on
/// this thread; `None` when none is, and the terminal is read.
pub(crate) fn scripted(prompt: &str) -> Option<std::io::Result<String>> {
    SCRIPT.with(|s| {
        let mut s = s.borrow_mut();
        let (answers, asked) = s.as_mut()?;
        asked.push(prompt.to_string());
        Some(answers.pop_front().ok_or_else(|| {
            std::io::Error::other(format!("no answer left in the test for {prompt:?}"))
        }))
    })
}

/// A per-user directory and the system layer beneath it.
struct Layer {
    /// The XDG variable naming the user's directory.
    user: &'static str,
    /// The variable relocating the system layer.
    system: &'static str,
    /// Where a guard puts the system layer, beneath the user's home.
    missing: &'static str,
}

/// Config over `/etc`, as `ConfigFile`'s layered loads read it.
const CONFIG: Layer = Layer {
    user: "XDG_CONFIG_HOME",
    system: crate::SYSTEM_ROOT_VAR,
    missing: "no-system-config",
};

/// Data over `/usr/share`, as [`crate::system_data_root`] reads it.
const DATA: Layer = Layer {
    user: "XDG_DATA_HOME",
    system: crate::SYSTEM_DATA_ROOT_VAR,
    missing: "no-system-data",
};

/// The layers a guard isolates.
const LAYERS: &[Layer] = &[CONFIG, DATA];

/// Where a guard setting `vars` puts `layer`'s system side: nowhere
/// that exists, beneath the home it moves the user's side to, or
/// `None` when it moves neither or relocates the system side itself.
fn isolated(vars: &[(&str, &str)], layer: &Layer) -> Option<String> {
    if vars.iter().any(|(k, _)| *k == layer.system) {
        return None;
    }
    let home = [layer.user, "HOME"]
        .iter()
        .find_map(|name| vars.iter().find(|(k, _)| k == name))?;
    Some(format!("{}/{}", home.1, layer.missing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_in_turn_and_run_out_loudly() {
        let answers = Answers::new(&["one", ""]);
        assert_eq!(
            crate::read_line_from_terminal("first: ", false).unwrap(),
            "one"
        );
        assert_eq!(
            crate::read_line_from_terminal("second: ", true).unwrap(),
            ""
        );
        assert_eq!(answers.left(), 0);
        assert!(crate::read_line_from_terminal("third: ", false).is_err());
        assert_eq!(answers.asked(), ["first: ", "second: ", "third: "]);
        drop(answers);
        assert!(scripted("after").is_none());
    }

    #[test]
    fn a_scripted_line_of_a_text_is_kept_as_the_terminals_would_be() {
        let _answers = Answers::new(&["  indented  ", ""]);
        assert_eq!(
            crate::read_text_line_from_terminal("| ").unwrap(),
            "  indented"
        );
        assert_eq!(crate::read_text_line_from_terminal("| ").unwrap(), "");
        assert!(crate::read_text_line_from_terminal("| ").is_err());
    }

    fn etc(vars: &[(&str, &str)]) -> Option<String> {
        isolated(vars, &CONFIG)
    }

    fn data(vars: &[(&str, &str)]) -> Option<String> {
        isolated(vars, &DATA)
    }

    #[test]
    fn moving_a_home_moves_the_system_layer_beneath_it() {
        assert_eq!(
            etc(&[("XDG_CONFIG_HOME", "/tmp/x/config"), ("PATH", "/bin")]).as_deref(),
            Some("/tmp/x/config/no-system-config")
        );
        assert_eq!(
            etc(&[("HOME", "/tmp/x/home")]).as_deref(),
            Some("/tmp/x/home/no-system-config")
        );
        // The XDG variable is where the user's files are read from when
        // both are set.
        assert_eq!(
            etc(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "/c")]).as_deref(),
            Some("/c/no-system-config")
        );
        assert_eq!(
            data(&[("HOME", "/h"), ("XDG_DATA_HOME", "/d")]).as_deref(),
            Some("/d/no-system-data")
        );
        assert_eq!(
            data(&[("HOME", "/h")]).as_deref(),
            Some("/h/no-system-data")
        );
        // Moving the config home says nothing about data, and back.
        assert_eq!(data(&[("XDG_CONFIG_HOME", "/c")]), None);
        assert_eq!(etc(&[("XDG_DATA_HOME", "/d")]), None);
    }

    #[test]
    fn a_guard_that_sets_the_system_layer_or_no_home_is_left_alone() {
        assert_eq!(
            etc(&[
                ("XDG_CONFIG_HOME", "/c"),
                ("SANDOGASA_ETC", "/repo/configs")
            ]),
            None
        );
        assert_eq!(
            data(&[("HOME", "/h"), ("SANDOGASA_DATADIR", "/repo/data")]),
            None
        );
        assert_eq!(etc(&[("GITLAB_TOKEN", "t")]), None);
    }

    #[test]
    fn a_stand_in_runs_by_path_and_from_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("koji");
        install_stand_in(&path, "#!/bin/sh\necho \"koji $*\"\n");
        let out = std::process::Command::new(&path)
            .arg("hello")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "koji hello\n");
        // Found by name on a PATH holding nothing else.
        let out = std::process::Command::new("koji")
            .env("PATH", dir.path())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "koji \n");
    }

    /// Threads writing stand-ins and running them at once, the race
    /// that made a script written in-process "Text file busy".
    #[test]
    fn stand_ins_written_while_other_threads_run_theirs_are_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for t in 0..8 {
                let dir = dir.path();
                s.spawn(move || {
                    for i in 0..20 {
                        let path = dir.join(format!("tool-{t}-{i}"));
                        install_stand_in(&path, &format!("#!/bin/sh\necho {t}-{i}\n"));
                        let out = std::process::Command::new(&path).output().unwrap();
                        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{t}-{i}\n"));
                    }
                });
            }
        });
    }
}
