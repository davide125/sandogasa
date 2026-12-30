// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A security issue that is not public yet: a report by mail to Red
//! Hat Product Security, as <https://access.redhat.com/security/team/contact>
//! asks, instead of anything public.
//!
//! This path is handed no Jira, CVE or GitLab client: nothing about
//! the report is looked up, filed or cached, and the only request made
//! is for Product Security's public key, to encrypt to. The tool sends
//! no mail itself: it opens a draft in the person's mail client, or
//! prints the mail to send by hand.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the report goes.
pub const TO: &str = "secalert@redhat.com";

/// The mail's subject. It travels unencrypted whatever the body does,
/// so it says nothing about the issue.
pub const SUBJECT: &str = "Security vulnerability report";

/// The fingerprint of Red Hat Product Security's OpenPGP key, as the
/// contact page gives it. A key that is not exactly this one is never
/// encrypted to.
pub const FINGERPRINT: &str = "77E79ABE93673533ED09EBE2DCE3823597F5EAC4";

/// Where Red Hat publishes that key.
const KEY_URL: &str = "https://security.access.redhat.com/data/97f5eac4.txt";

/// The key's file name in the tool's cache directory.
const KEY_FILE: &str = "secalert-97f5eac4.asc";

/// The report's own flags: what the contact page asks for when known,
/// and whether to encrypt.
#[derive(clap::Args, Debug, Default, Clone)]
pub struct ReportArgs {
    /// Version of the package affected, if known
    #[arg(long, value_name = "TEXT")]
    pub affected_version: Option<String>,

    /// Whether it is public anywhere, or when it will be
    #[arg(long, value_name = "TEXT")]
    pub disclosure: Option<String>,

    /// Encrypt to Red Hat Product Security's key, or send nothing
    #[arg(long, conflicts_with = "no_encrypt")]
    pub encrypt: bool,

    /// Environment it was found in (architecture, configuration)
    #[arg(long, value_name = "TEXT")]
    pub environment: Option<String>,

    /// How it can be exploited
    #[arg(long, value_name = "TEXT")]
    pub exploit: Option<String>,

    /// What exploiting it gains an attacker
    #[arg(long, value_name = "TEXT")]
    pub impact: Option<String>,

    /// Do not encrypt the report
    #[arg(long)]
    pub no_encrypt: bool,

    /// Steps that reproduce it
    #[arg(long, value_name = "TEXT")]
    pub reproducer: Option<String>,
}

/// The report, as answered.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub package: String,
    pub release: Option<String>,
    /// The CVE ids the issue has, when the person named them: for a
    /// fix first given as public, whose CVEs turned out not to be.
    pub cves: Vec<String>,
    pub description: String,
    pub affected_version: Option<String>,
    pub environment: Option<String>,
    pub reproducer: Option<String>,
    pub exploit: Option<String>,
    pub disclosure: Option<String>,
    pub impact: Option<String>,
}

/// The mail to send, and how it was handed over.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub encrypted: bool,
    /// The body as it is to be sent: the armored message when
    /// encrypted.
    pub body: String,
    /// Whether a draft was opened in the mail client.
    pub opened: bool,
}

/// What the run was told, beyond the report's own flags.
#[derive(Debug, Clone, Copy)]
pub struct Mode {
    pub interactive: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub json: bool,
    pub verbose: bool,
}

/// The programs and places the path uses, which a test replaces.
#[derive(Debug, Clone)]
pub struct Tools {
    /// `gpg`, as the words its command starts with; `None` when it is
    /// not installed.
    pub gpg: Option<Vec<String>>,
    /// `xdg-email`, the same way.
    pub xdg_email: Option<Vec<String>>,
    /// Where the key is downloaded from.
    pub key_url: String,
    /// The tool's cache directory, where the key is kept; `None` when
    /// no cache directory can be found.
    pub cache_dir: Option<PathBuf>,
    /// Whether there is a desktop session to open a mail client in.
    pub desktop: bool,
}

impl ReportArgs {
    /// The first of the report's flags given, by name, for a kind that
    /// has no use for them.
    pub fn given(&self) -> Option<&'static str> {
        [
            ("--affected-version", &self.affected_version),
            ("--disclosure", &self.disclosure),
            ("--environment", &self.environment),
            ("--exploit", &self.exploit),
            ("--impact", &self.impact),
            ("--reproducer", &self.reproducer),
        ]
        .into_iter()
        .find_map(|(flag, value)| value.is_some().then_some(flag))
    }

    /// `--encrypt` or `--no-encrypt`, when one was given.
    pub fn encrypt_given(&self) -> Option<&'static str> {
        match (self.encrypt, self.no_encrypt) {
            (true, _) => Some("--encrypt"),
            (_, true) => Some("--no-encrypt"),
            _ => None,
        }
    }
}

impl Report {
    /// The mail's text: the package, the description, then each item
    /// that was answered, in the order the contact page lists them.
    pub fn body(&self) -> String {
        let mut out = String::from(
            "Hello,\n\nI would like to report a security vulnerability that is not public.\n\n",
        );
        let product = match self.release.as_deref() {
            Some(release) => format!("CentOS Stream ({release})"),
            None => "CentOS Stream".to_string(),
        };
        // A path names a file, and nothing is looked up for a report:
        // which package ships it is left for its reader to tell.
        let named = match self.package.starts_with('/') {
            true => "File",
            false => "Package",
        };
        out.push_str(&format!("Product: {product}\n{named}: {}\n", self.package));
        if let Some(version) = &self.affected_version {
            out.push_str(&format!("Affected version: {version}\n"));
        }
        match self.cves.as_slice() {
            [] => {}
            [one] => out.push_str(&format!("CVE: {one}\n")),
            several => out.push_str(&format!("CVEs: {}\n", several.join(", "))),
        }
        out.push_str(&format!(
            "\nDescription:\n{}\n",
            crate::ask::unpadded(&self.description)
        ));
        for (title, item) in [
            ("Environment", &self.environment),
            ("Steps to reproduce", &self.reproducer),
            ("How it is exploited", &self.exploit),
            ("Disclosure", &self.disclosure),
            ("Impact", &self.impact),
        ] {
            if let Some(text) = item {
                out.push_str(&format!("\n{title}:\n{}\n", crate::ask::unpadded(text)));
            }
        }
        out
    }
}

impl Tools {
    /// The installed programs, Red Hat's key URL (or
    /// `CENTOS_CONTRIBUTE_SECALERT_KEY_URL`, a test's local server),
    /// and the tool's cache directory.
    pub fn detect() -> Self {
        let installed =
            |name: &str| sandogasa_cli::tool_exists(name).then(|| vec![name.to_string()]);
        Self {
            gpg: installed("gpg"),
            xdg_email: installed("xdg-email"),
            key_url: std::env::var("CENTOS_CONTRIBUTE_SECALERT_KEY_URL")
                .unwrap_or_else(|_| KEY_URL.to_string()),
            cache_dir: dirs::cache_dir().map(|d| d.join(crate::jira::TOOL)),
            desktop: ["WAYLAND_DISPLAY", "DISPLAY"]
                .iter()
                .any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty())),
        }
    }
}

/// Whether `colons` (`gpg --with-colons --show-keys` of a key file)
/// shows exactly Red Hat Product Security's key, usable to encrypt to
/// at `now` (seconds since the epoch): one key, with the pinned
/// fingerprint, neither revoked nor expired, with an encryption key
/// that is neither. The error says what is wrong with it.
pub fn check_key(colons: &str, now: i64) -> Result<(), String> {
    let records: Vec<Vec<&str>> = colons.lines().map(|l| l.split(':').collect()).collect();
    let primaries: Vec<usize> = (0..records.len())
        .filter(|i| records[*i][0] == "pub")
        .collect();
    let [at] = primaries.as_slice() else {
        return Err(format!(
            "it holds {} keys, where exactly one is expected",
            primaries.len()
        ));
    };
    let fingerprint = records
        .get(at + 1)
        .filter(|r| r[0] == "fpr")
        .and_then(|r| r.get(9))
        .copied()
        .unwrap_or("");
    if fingerprint != FINGERPRINT {
        return Err(format!(
            "its fingerprint is {}, not {FINGERPRINT}",
            if fingerprint.is_empty() {
                "missing"
            } else {
                fingerprint
            }
        ));
    }
    usable(&records[*at], now).map_err(|why| format!("the key is {why}"))?;
    let encrypts = |r: &Vec<&str>| r.get(11).is_some_and(|caps| caps.contains('e'));
    let can_encrypt = encrypts(&records[*at])
        || records
            .iter()
            .any(|r| r[0] == "sub" && encrypts(r) && usable(r, now).is_ok());
    match can_encrypt {
        true => Ok(()),
        false => Err("it has no encryption key that is still valid".to_string()),
    }
}

/// Ask what the report needs, compose the mail, encrypt it when that
/// is wanted and possible, and hand it over. `description` is
/// `--description`'s text, `release` the branch when one is known, and
/// `cves` the ids the person gave for the issue, if any.
///
/// Whether to encrypt is settled, and the key fetched and checked,
/// before anything is asked: a report typed first would be typed for
/// nothing where it cannot be encrypted.
pub fn run(
    package: &str,
    release: Option<&str>,
    cves: &[String],
    description: Option<String>,
    args: &ReportArgs,
    mode: Mode,
    tools: &Tools,
) -> Result<Mail, String> {
    say(
        mode,
        &format!(
            "An issue that is not public is reported to Red Hat Product Security by \
             mail ({TO}), and nothing about it is looked up, filed or cached here. \
             This tool sends no mail: you send the one it puts together.\n"
        ),
    );
    // What nobody could be asked for is an error before the key is
    // fetched for it.
    match &description {
        Some(text) if crate::ask::unpadded(text).is_empty() => {
            return Err("a report needs a description of the issue".to_string());
        }
        Some(_) => {}
        None => needed_description(mode.interactive, || Ok(String::new())).map(|_| ())?,
    }
    let key = match wants_encryption(args, mode, tools)? {
        false => None,
        true if mode.dry_run => {
            let gpg = tools.gpg.clone().unwrap_or_default();
            say(
                mode,
                &format!(
                    "--dry-run: the report would be encrypted to the key at {}, checked \
                     to be {FINGERPRINT}, with:\n    {}\n",
                    tools.key_url,
                    sandogasa_cli::explain::command_line(&encrypt_argv(
                        &gpg,
                        Path::new("<key file>")
                    ))
                ),
            );
            None
        }
        true => match key_file(mode, tools) {
            Ok(key) => Some(key),
            Err(why) => {
                unencrypted_instead(args, mode, &why)?;
                None
            }
        },
    };
    let report = report(package, release, cves, description, args, mode)?;
    let clear = report.body();
    let (body, encrypted) = match &key {
        None => (clear, false),
        Some(key) => match encrypted_to(&clear, key, mode, tools) {
            Ok(armored) => (armored, true),
            Err(why) => {
                if let Err(e) = unencrypted_instead(args, mode, &why) {
                    // The key checked out and gpg still failed: what
                    // was typed for the report is not lost with the run.
                    if mode.interactive {
                        println!("The report as written, so that what you typed is kept:\n");
                        for line in clear.lines() {
                            println!("    {line}");
                        }
                        println!();
                    }
                    return Err(e);
                }
                (clear, false)
            }
        },
    };
    let mut mail = Mail {
        to: TO.to_string(),
        subject: SUBJECT.to_string(),
        encrypted,
        body,
        opened: false,
    };
    if mode.json {
        return Ok(mail);
    }
    mail.opened = hand_over(&mail, mode, tools)?;
    println!(
        "\n{}",
        sandogasa_cli::wrap_prefixed(
            "Until Red Hat Product Security answers (a person reads it, so allow some \
             days), keep it private: do not file an issue, push a branch, open a merge \
             request or discuss it in public. They coordinate the fix and its \
             disclosure with you.",
            "",
            78
        )
    );
    Ok(mail)
}

/// Print `text`, wrapped, unless the run prints JSON.
fn say(mode: Mode, text: &str) {
    if !mode.json {
        println!("{}", sandogasa_cli::wrap_prefixed(text.trim_end(), "", 78));
        if text.ends_with('\n') {
            println!();
        }
    }
}

/// The description no flag gave: `ask`'s answer at a terminal, and an
/// error naming the flags where nobody can be asked.
fn needed_description(
    interactive: bool,
    ask: impl FnOnce() -> std::io::Result<String>,
) -> Result<String, String> {
    crate::ask::flag_or_ask(
        None,
        "--description or --description-file",
        "what the issue is",
        interactive,
        ask,
    )
}

/// The report, from the flags and, at a terminal, the questions for
/// what no flag gave. Only the description is required. The steps that
/// reproduce the issue and how it is exploited are asked for as texts
/// of several lines, as the description is: a reproducer pasted into a
/// question that reads one line would answer the questions after it.
fn report(
    package: &str,
    release: Option<&str>,
    cves: &[String],
    description: Option<String>,
    args: &ReportArgs,
    mode: Mode,
) -> Result<Report, String> {
    let description = match description {
        Some(text) => text,
        None => needed_description(mode.interactive, || {
            crate::ask::text("Describe the issue: what is wrong, and where in the package.")
        })?,
    };
    let description = crate::ask::unpadded(&description);
    if description.is_empty() {
        return Err("a report needs a description of the issue".to_string());
    }
    let several = |given: &Option<String>, what: &str| -> Result<Option<String>, String> {
        let answer = match given {
            Some(text) => text.clone(),
            None if mode.interactive => crate::ask::text(&format!(
                "{what} (optional: a full stop on its own skips it)."
            ))
            .map_err(|e| e.to_string())?,
            None => String::new(),
        };
        Ok(Some(crate::ask::unpadded(&answer)).filter(|a| !a.is_empty()))
    };
    let optional = |given: &Option<String>, question: &str| -> Result<Option<String>, String> {
        let answer = match given {
            Some(text) => text.clone(),
            None if mode.interactive => crate::ask::line(&format!("{question} (Enter to skip): "))
                .map_err(|e| e.to_string())?,
            None => String::new(),
        };
        Ok(Some(answer.trim().to_string()).filter(|a| !a.is_empty()))
    };
    Ok(Report {
        package: package.to_string(),
        release: optional(
            &release.map(str::to_string),
            "CentOS Stream release affected, such as c10s",
        )?,
        cves: cves.to_vec(),
        description,
        affected_version: optional(&args.affected_version, "Version of the package affected")?,
        environment: optional(
            &args.environment,
            "Environment it was found in (architecture, configuration)",
        )?,
        reproducer: several(&args.reproducer, "Steps that reproduce it")?,
        exploit: several(&args.exploit, "How it can be exploited")?,
        disclosure: optional(
            &args.disclosure,
            "Is it public anywhere, or is a disclosure date planned",
        )?,
        impact: optional(&args.impact, "What exploiting it gains an attacker")?,
    })
}

/// Whether to encrypt: `--no-encrypt` says no, and `--encrypt` yes,
/// which needs `gpg`. Otherwise yes when `gpg` is installed, asked at
/// a terminal; without `gpg` the report goes unencrypted, and that is
/// said.
fn wants_encryption(args: &ReportArgs, mode: Mode, tools: &Tools) -> Result<bool, String> {
    if args.no_encrypt {
        return Ok(false);
    }
    if tools.gpg.is_none() {
        if args.encrypt {
            return Err(
                "--encrypt needs gpg, which is not installed: sudo dnf install gnupg2".to_string(),
            );
        }
        eprintln!(
            "note: gpg is not installed, so the report is not encrypted; Red Hat takes \
             unencrypted reports too. Install gnupg2 to encrypt."
        );
        return Ok(false);
    }
    if args.encrypt || !mode.interactive {
        return Ok(true);
    }
    crate::ask::yes_no(
        "Encrypt the report to Red Hat Product Security's OpenPGP key?",
        true,
    )
    .map_err(|e| e.to_string())
}

/// What becomes of a report that cannot be encrypted, for the reason
/// `why`: at a terminal the person may send it as it is, with Enter
/// answering no, unless `--encrypt` asked for that or nothing. An error
/// otherwise, naming `--no-encrypt`.
fn unencrypted_instead(args: &ReportArgs, mode: Mode, why: &str) -> Result<(), String> {
    let asked = !args.encrypt && mode.interactive;
    let unencrypted = asked && {
        eprintln!("Could not encrypt the report: {why}.");
        crate::ask::yes_no("Send it unencrypted instead?", false).map_err(|e| e.to_string())?
    };
    match unencrypted {
        true => Ok(()),
        false => Err(format!(
            "could not encrypt the report: {why}. Nothing was written or sent; pass \
             --no-encrypt to send it unencrypted"
        )),
    }
}

/// `clear`, encrypted to the key in the file `key`, which [`key_file`]
/// checked, and armored; no keyring is touched.
///
/// The text is written to `gpg` from a thread of its own while its
/// output is read. `gpg` writes as it reads, so with one written before
/// the other is read, a report larger than a pipe holds leaves both
/// sides waiting for the other.
fn encrypted_to(clear: &str, key: &Path, mode: Mode, tools: &Tools) -> Result<String, String> {
    let gpg = tools.gpg.as_ref().ok_or("gpg is not installed")?;
    let argv = encrypt_argv(gpg, key);
    if mode.verbose {
        eprintln!(
            "[centos-contribute] {}",
            sandogasa_cli::explain::command_line(&argv)
        );
    }
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run gpg: {e}"))?;
    let stdin = child.stdin.take();
    let out = std::thread::scope(|scope| {
        scope.spawn(move || {
            if let Some(mut stdin) = stdin {
                // gpg may exit before reading it all: its status says why.
                let _ = stdin.write_all(clear.as_bytes());
            }
        });
        child.wait_with_output()
    })
    .map_err(|e| format!("cannot run gpg: {e}"))?;
    let armored = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() || !armored.contains("BEGIN PGP MESSAGE") {
        return Err(format!(
            "gpg did not encrypt it: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(armored)
}

/// `gpg`'s command to encrypt standard input to the key in `key`.
fn encrypt_argv(gpg: &[String], key: &Path) -> Vec<String> {
    gpg.iter()
        .cloned()
        .chain(
            ["--batch", "--armor", "--encrypt", "--recipient-file"]
                .iter()
                .map(|w| w.to_string()),
        )
        .chain([key.display().to_string()])
        .collect()
}

/// Red Hat Product Security's key, as a file: the cached copy when it
/// still checks out, else downloaded and checked before it replaces
/// it. A file that is not the pinned key is never left in the cache.
fn key_file(mode: Mode, tools: &Tools) -> Result<PathBuf, String> {
    let gpg = tools.gpg.as_ref().ok_or("gpg is not installed")?;
    let dir = tools.cache_dir.as_ref().ok_or(
        "no cache directory to keep Red Hat's key in: neither $XDG_CACHE_HOME nor $HOME is set",
    )?;
    let path = dir.join(KEY_FILE);
    if path.exists() && verified(gpg, &path).is_ok() {
        return Ok(path);
    }
    if mode.verbose {
        eprintln!("[centos-contribute] downloading {}", tools.key_url);
    } else if !mode.json {
        eprintln!("Downloading Red Hat Product Security's key...");
    }
    let url = tools.key_url.clone();
    let text = sandogasa_cli::block_on(async move {
        let http = sandogasa_cli::http::builder(crate::flow::USER_AGENT)
            .build()
            .map_err(|e| e.to_string())?;
        let resp = http.get(&url).send().await.map_err(|e| e.to_string())?;
        let resp = resp.error_for_status().map_err(|e| e.to_string())?;
        resp.text().await.map_err(|e| e.to_string())
    })
    .and_then(|r| r)
    .map_err(|e| format!("cannot download Red Hat's key from {}: {e}", tools.key_url))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let fresh = dir.join(format!("{KEY_FILE}.new"));
    std::fs::write(&fresh, text).map_err(|e| format!("cannot write {}: {e}", fresh.display()))?;
    if let Err(why) = verified(gpg, &fresh) {
        let _ = std::fs::remove_file(&fresh);
        return Err(format!(
            "the key at {} is not one to encrypt to: {why}",
            tools.key_url
        ));
    }
    std::fs::rename(&fresh, &path).map_err(|e| format!("cannot keep {}: {e}", path.display()))?;
    Ok(path)
}

/// Whether `gpg` shows the file at `key` to be the pinned key, usable
/// now.
fn verified(gpg: &[String], key: &Path) -> Result<(), String> {
    let out = Command::new(&gpg[0])
        .args(&gpg[1..])
        .args(["--batch", "--with-colons", "--show-keys"])
        .arg(key)
        .output()
        .map_err(|e| format!("cannot run gpg: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gpg cannot read it: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    check_key(&String::from_utf8_lossy(&out.stdout), now)
}

/// Why the key record `record` cannot be used at `now`, if it cannot.
fn usable(record: &[&str], now: i64) -> Result<(), &'static str> {
    match record.get(1).copied().unwrap_or("") {
        "r" => return Err("revoked"),
        "e" => return Err("expired"),
        "d" | "i" | "n" => return Err("not valid"),
        _ => {}
    }
    match record.get(6).and_then(|e| e.parse::<i64>().ok()) {
        Some(expiry) if expiry <= now => Err("expired"),
        _ => Ok(()),
    }
}

/// `xdg-email`'s command for a draft to [`TO`] with [`SUBJECT`], and
/// `body` when it may be put on a command line.
fn xdg_email_argv(xdg_email: &[String], body: Option<&str>) -> Vec<String> {
    let mut argv = xdg_email.to_vec();
    argv.extend(["--subject".to_string(), SUBJECT.to_string()]);
    if let Some(body) = body {
        argv.extend(["--body".to_string(), body.to_string()]);
    }
    argv.push(TO.to_string());
    argv
}

/// Hand `mail` over: a draft in the mail client where there is one and
/// the person says so, else printed to send by hand. Whether a draft
/// was opened.
///
/// An unencrypted report is never put on a command line, where other
/// users of the machine could read it while the command runs: the
/// draft is opened without it, and it is printed to paste in.
fn hand_over(mail: &Mail, mode: Mode, tools: &Tools) -> Result<bool, String> {
    let print = |heading: &str| {
        println!("{heading}");
        println!("    To: {}", mail.to);
        println!("    Subject: {}", mail.subject);
        println!();
        for line in mail.body.lines() {
            println!("    {line}");
        }
    };
    if mode.dry_run {
        print("--dry-run: nothing was opened. The mail to send:");
        return Ok(false);
    }
    let open = match &tools.xdg_email {
        Some(_) if tools.desktop && mode.interactive => {
            mode.yes
                // No answer is no: the mail is printed, and not lost.
                || crate::ask::yes_no("Open this mail in your mail client to send?", true)
                    .unwrap_or(false)
        }
        _ => false,
    };
    if open && let Some(xdg_email) = &tools.xdg_email {
        let argv = xdg_email_argv(xdg_email, mail.encrypted.then_some(mail.body.as_str()));
        let opened = Command::new(&argv[0])
            .args(&argv[1..])
            .status()
            .is_ok_and(|s| s.success());
        match (opened, mail.encrypted) {
            (true, true) => {
                println!(
                    "Opened the encrypted report as a draft to {}: send it from there.",
                    mail.to
                );
                return Ok(true);
            }
            (true, false) => {
                print(
                    "Opened a draft in your mail client. The report is not encrypted, so \
                     it was kept off the command line: paste it into the draft.",
                );
                return Ok(true);
            }
            (false, _) => {
                eprintln!("warning: xdg-email could not open the mail; here it is to send by hand");
            }
        }
    }
    print("Send this mail (this tool sends none):");
    Ok(false)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use sandogasa_config::test_support::Answers;

    /// What GnuPG 2.4 prints for Red Hat Product Security's key.
    const REAL: &str = "\
pub:-:4096:1:DCE3823597F5EAC4:1509480003:::-:::scESC::::::23::0:
fpr:::::::::77E79ABE93673533ED09EBE2DCE3823597F5EAC4:
uid:-::::1684245136::84AF7DAF9FAB53C9E9269803C3FF461956317B49::Red Hat, Inc. (Product Security) <secalert@redhat.com>::::::::::0:
sub:-:4096:1:B8914F503278E012:1509546930::::::e::::::23:
fpr:::::::::687DC529E3F2E45387B0A0E6B8914F503278E012:
";

    /// A day in 2026.
    const NOW: i64 = 1_796_000_000;

    pub const MODE: Mode = Mode {
        interactive: false,
        yes: false,
        dry_run: false,
        json: false,
        verbose: false,
    };

    /// A `gpg` that shows `colons` for any key file and "encrypts" by
    /// wrapping what it reads, or fails to when `encrypts` is false;
    /// and an `xdg-email` that logs its arguments to `mail.log`.
    pub fn fake_tools(root: &Path, colons: &str, encrypts: bool, key_url: &str) -> Tools {
        let gpg = root.join("gpg.sh");
        let encrypt = match encrypts {
            true => {
                "echo '-----BEGIN PGP MESSAGE-----'; tr a-z n-za-m; \
                     echo '-----END PGP MESSAGE-----'"
            }
            false => "echo 'gpg: no usable key' >&2; exit 2",
        };
        std::fs::write(
            &gpg,
            format!(
                "case \" $* \" in\n\
                 *' --show-keys '*) cat <<'EOF'\n{colons}EOF\n;;\n\
                 *' --encrypt '*) {encrypt} ;;\n\
                 esac\n"
            ),
        )
        .unwrap();
        let xdg = root.join("xdg-email.sh");
        std::fs::write(
            &xdg,
            format!(
                "printf '%s\\n' \"$@\" > '{}'\n",
                root.join("mail.log").display()
            ),
        )
        .unwrap();
        let sh = |script: &Path| Some(vec!["sh".to_string(), script.display().to_string()]);
        Tools {
            gpg: sh(&gpg),
            xdg_email: sh(&xdg),
            key_url: key_url.to_string(),
            cache_dir: Some(root.join("cache")),
            desktop: true,
        }
    }

    fn args() -> ReportArgs {
        ReportArgs {
            affected_version: Some("1.3.1-2.el10".to_string()),
            ..Default::default()
        }
    }

    /// A server whose `/key.txt` is a key file.
    fn key_server() -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        let runtime = sandogasa_cli::runtime::runtime().unwrap();
        let server = runtime.block_on(wiremock::MockServer::start());
        runtime.block_on(
            wiremock::Mock::given(method("GET"))
                .and(path("/key.txt"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("a key\n"))
                .mount(&server),
        );
        server
    }

    #[test]
    fn the_pinned_key_is_taken_and_any_other_refused() {
        assert_eq!(check_key(REAL, NOW), Ok(()));
        // Another key, however it names itself.
        let other = REAL.replace(FINGERPRINT, "0000000000000000000000000000000000000000");
        let err = check_key(&other, NOW).unwrap_err();
        assert!(err.starts_with("its fingerprint is 0000"), "{err}");
        // No key at all, and a file with a second key beside it.
        assert_eq!(
            check_key("", NOW).unwrap_err(),
            "it holds 0 keys, where exactly one is expected"
        );
        let two = format!("{REAL}{REAL}");
        assert!(
            check_key(&two, NOW)
                .unwrap_err()
                .starts_with("it holds 2 keys")
        );
        assert!(
            check_key("pub:-:4096:1:X:1:::-:::scESC:\nuid:-:\n", NOW)
                .unwrap_err()
                .starts_with("its fingerprint is missing")
        );
        // Revoked, or past its expiry.
        let revoked = REAL.replacen("pub:-:", "pub:r:", 1);
        assert_eq!(check_key(&revoked, NOW).unwrap_err(), "the key is revoked");
        let expired = REAL.replacen("1509480003:::", "1509480003:1600000000::", 1);
        assert_eq!(check_key(&expired, NOW).unwrap_err(), "the key is expired");
        assert_eq!(check_key(&expired, 1_500_000_000), Ok(()));
        let invalid = REAL.replacen("pub:-:", "pub:i:", 1);
        assert_eq!(
            check_key(&invalid, NOW).unwrap_err(),
            "the key is not valid"
        );
        // An encryption subkey that is gone leaves nothing to encrypt to.
        let no_sub = REAL.replacen("sub:-:", "sub:e:", 1);
        assert_eq!(
            check_key(&no_sub, NOW).unwrap_err(),
            "it has no encryption key that is still valid"
        );
    }

    #[test]
    fn the_body_lists_what_was_answered_in_the_contact_pages_order() {
        let report = Report {
            package: "zlib".to_string(),
            release: Some("c10s".to_string()),
            description: "inflate() reads past the window.\n".to_string(),
            affected_version: Some("1.3.1-2.el10".to_string()),
            reproducer: Some("Run the attached file through gunzip.".to_string()),
            impact: Some("A crash, possibly code execution.".to_string()),
            ..Default::default()
        };
        assert_eq!(
            report.body(),
            "Hello,\n\nI would like to report a security vulnerability that is not public.\n\n\
             Product: CentOS Stream (c10s)\nPackage: zlib\nAffected version: 1.3.1-2.el10\n\n\
             Description:\ninflate() reads past the window.\n\n\
             Steps to reproduce:\nRun the attached file through gunzip.\n\n\
             Impact:\nA crash, possibly code execution.\n"
        );
        let bare = Report {
            package: "zlib".to_string(),
            description: "Bad.".to_string(),
            ..Default::default()
        };
        assert!(
            bare.body()
                .contains("Product: CentOS Stream\nPackage: zlib\n\nDescription:\nBad.\n")
        );
        // A path names a file, not the package that ships it.
        let file = Report {
            package: "/usr/bin/gunzip".to_string(),
            ..bare
        };
        assert!(
            file.body()
                .contains("Product: CentOS Stream\nFile: /usr/bin/gunzip\n\nDescription:\n")
        );
        // The subject says nothing of the issue.
        assert!(!SUBJECT.contains("zlib"));
        // The CVEs the person named go with it, and text keeps the
        // indentation it was written with.
        let named = Report {
            package: "zlib".to_string(),
            cves: vec!["CVE-2026-0001".to_string()],
            description: "\n    crash()\n  here\n\n".to_string(),
            ..Default::default()
        };
        assert!(
            named.body().contains(
                "Package: zlib\nCVE: CVE-2026-0001\n\nDescription:\n    crash()\n  here\n"
            ),
            "{}",
            named.body()
        );
        let several = Report {
            cves: vec!["CVE-2026-0001".to_string(), "CVE-2026-0002".to_string()],
            ..named
        };
        assert!(
            several
                .body()
                .contains("CVEs: CVE-2026-0001, CVE-2026-0002\n")
        );
    }

    #[test]
    fn the_reports_flags_are_named_for_a_kind_that_has_none() {
        assert_eq!(ReportArgs::default().given(), None);
        assert_eq!(ReportArgs::default().encrypt_given(), None);
        assert_eq!(args().given(), Some("--affected-version"));
        let exploit = ReportArgs {
            exploit: Some("x".into()),
            encrypt: true,
            ..Default::default()
        };
        assert_eq!(exploit.given(), Some("--exploit"));
        assert_eq!(exploit.encrypt_given(), Some("--encrypt"));
        let clear = ReportArgs {
            no_encrypt: true,
            ..Default::default()
        };
        assert_eq!(clear.encrypt_given(), Some("--no-encrypt"));
    }

    #[test]
    fn a_report_is_encrypted_to_the_downloaded_key_once_it_checks_out() {
        let tmp = tempfile::tempdir().unwrap();
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let tools = fake_tools(tmp.path(), REAL, true, &url);
        let mode = Mode {
            verbose: true,
            ..MODE
        };
        let mail = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &args(),
            mode,
            &tools,
        )
        .unwrap();
        assert!(mail.encrypted && !mail.opened);
        assert_eq!((mail.to.as_str(), mail.subject.as_str()), (TO, SUBJECT));
        assert!(
            mail.body.starts_with("-----BEGIN PGP MESSAGE-----"),
            "{}",
            mail.body
        );
        assert!(!mail.body.contains("zlib"), "{}", mail.body);
        // The key is kept, and not downloaded again.
        assert!(tmp.path().join("cache").join(KEY_FILE).exists());
        run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &args(),
            MODE,
            &tools,
        )
        .unwrap();
        let runtime = sandogasa_cli::runtime::runtime().unwrap();
        let requests = runtime.block_on(server.received_requests()).unwrap();
        assert_eq!(requests.len(), 1);
    }

    /// `gpg` writes as it reads: a report larger than a pipe holds has
    /// to be written while its output is read, or both sides wait.
    #[test]
    fn a_report_larger_than_a_pipe_holds_is_encrypted() {
        let tmp = tempfile::tempdir().unwrap();
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let tools = fake_tools(tmp.path(), REAL, true, &url);
        let long = "the window is read past its end\n".repeat(20_000);
        assert!(long.len() > 600_000);
        let (done, waited) = std::sync::mpsc::channel();
        let text = long.clone();
        std::thread::spawn(move || {
            let cves = ["CVE-2026-0001".to_string()];
            let _ = done.send(run("zlib", None, &cves, Some(text), &args(), MODE, &tools));
        });
        let mail = waited
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("encrypting the report hung")
            .unwrap();
        assert!(mail.encrypted);
        // The stand-in turns each small letter, and nothing was lost.
        assert!(mail.body.len() > long.len(), "{}", mail.body.len());
        assert!(mail.body.contains("CVE: CVE-2026-0001\n"));
        assert!(mail.body.ends_with("-----END PGP MESSAGE-----\n"));
    }

    /// The key is fetched and checked before anything is asked: a
    /// report typed first would be typed for nothing.
    #[test]
    fn a_key_that_cannot_be_used_is_found_before_the_report_is_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let other = REAL.replace(FINGERPRINT, "0000000000000000000000000000000000000000");
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let tools = Tools {
            xdg_email: None,
            ..fake_tools(tmp.path(), &other, true, &url)
        };
        let mode = Mode {
            interactive: true,
            ..MODE
        };
        // Encrypt? Enter: yes. Unencrypted instead? Enter: no.
        let answers = Answers::new(&["", ""]);
        let err = run(
            "zlib",
            None,
            &[],
            None,
            &ReportArgs::default(),
            mode,
            &tools,
        )
        .unwrap_err();
        assert!(err.contains("its fingerprint is 0000"), "{err}");
        assert_eq!(
            answers.asked(),
            [
                "Encrypt the report to Red Hat Product Security's OpenPGP key? [Y/n]: ",
                "Send it unencrypted instead? [y/N]: ",
            ]
        );
        drop(answers);
        // Said yes to, the report is asked for and goes as it is.
        let answers = Answers::new(&["", "y", "Bad.", ".", "", "", "", ".", ".", "", ""]);
        let mail = run(
            "zlib",
            None,
            &[],
            None,
            &ReportArgs::default(),
            mode,
            &tools,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert!(!mail.encrypted);
        assert!(mail.body.contains("Description:\nBad.\n"), "{}", mail.body);
        // Where nobody can be asked, a report with no description is
        // refused before the key is fetched for it.
        let unreachable = Tools {
            key_url: "http://127.0.0.1:1/key.txt".to_string(),
            cache_dir: Some(tmp.path().join("empty")),
            ..tools
        };
        let err = run("zlib", None, &[], None, &args(), MODE, &unreachable).unwrap_err();
        assert!(
            err.starts_with("say what the issue is with --description"),
            "{err}"
        );
    }

    #[test]
    fn a_key_that_is_not_the_pinned_one_is_never_encrypted_to_or_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let other = REAL.replace(FINGERPRINT, "0000000000000000000000000000000000000000");
        let tools = fake_tools(tmp.path(), &other, true, &url);
        let wanted = ReportArgs {
            encrypt: true,
            ..args()
        };
        let err = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &wanted,
            MODE,
            &tools,
        )
        .unwrap_err();
        assert!(
            err.starts_with("could not encrypt the report: the key at"),
            "{err}"
        );
        assert!(err.contains("its fingerprint is 0000"), "{err}");
        assert!(
            err.ends_with("pass --no-encrypt to send it unencrypted"),
            "{err}"
        );
        let kept: Vec<_> = std::fs::read_dir(tmp.path().join("cache"))
            .unwrap()
            .collect();
        assert!(kept.is_empty(), "{kept:?}");
        // Without --encrypt and with nobody to ask, the same.
        let err = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &args(),
            MODE,
            &tools,
        )
        .unwrap_err();
        assert!(err.starts_with("could not encrypt the report"), "{err}");
    }

    #[test]
    fn a_failed_encryption_goes_unencrypted_only_when_the_person_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let tools = Tools {
            xdg_email: None,
            ..fake_tools(tmp.path(), REAL, false, &url)
        };
        let mode = Mode {
            interactive: true,
            ..MODE
        };
        let full = ReportArgs {
            affected_version: Some("1".into()),
            disclosure: Some("no".into()),
            environment: Some("x86_64".into()),
            exploit: Some("a crafted file".into()),
            impact: Some("a crash".into()),
            reproducer: Some("gunzip it".into()),
            ..Default::default()
        };
        // Encrypt? yes. The key checks out, and gpg still fails:
        // unencrypted instead? Enter: no.
        let answers = Answers::new(&["y", ""]);
        let err = run(
            "zlib",
            Some("c10s"),
            &[],
            Some("Bad.".into()),
            &full,
            mode,
            &tools,
        )
        .unwrap_err();
        assert!(
            err.contains("gpg did not encrypt it: gpg: no usable key"),
            "{err}"
        );
        assert_eq!(answers.left(), 0);
        // And yes: the clear text, to send by hand.
        let _answers = Answers::new(&["", "y"]);
        let mail = run(
            "zlib",
            Some("c10s"),
            &[],
            Some("Bad.".into()),
            &full,
            mode,
            &tools,
        )
        .unwrap();
        assert!(!mail.encrypted && !mail.opened);
        assert!(
            mail.body.contains("How it is exploited:\na crafted file\n"),
            "{}",
            mail.body
        );
    }

    #[test]
    fn what_no_flag_gave_is_asked_and_enter_skips_it() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = Tools {
            gpg: None,
            ..fake_tools(tmp.path(), REAL, true, "http://127.0.0.1:1/key.txt")
        };
        let mode = Mode {
            interactive: true,
            ..MODE
        };
        // The description, the release, the six items, then whether to
        // open the draft. The steps and the exploit take several lines,
        // and a full stop alone skips one.
        let answers = Answers::new(&[
            "It overflows.",
            ".",
            "c10s",
            "",
            "",
            "printf 'x' > file",
            "    gunzip file",
            ".",
            ".",
            "",
            "a crash",
            "y",
        ]);
        let mail = run(
            "zlib",
            None,
            &[],
            None,
            &ReportArgs::default(),
            mode,
            &tools,
        )
        .unwrap();
        assert_eq!(answers.left(), 0);
        assert!(mail.opened && !mail.encrypted);
        assert!(
            mail.body.contains("Product: CentOS Stream (c10s)\n"),
            "{}",
            mail.body
        );
        // A reproducer pasted in answers its own question, every line
        // of it, indented as it was typed.
        assert!(
            mail.body.contains(
                "Steps to reproduce:\nprintf 'x' > file\n    gunzip file\n\nImpact:\na crash\n"
            ),
            "{}",
            mail.body
        );
        assert!(!mail.body.contains("Environment:"), "{}", mail.body);
        assert!(!mail.body.contains("exploited"), "{}", mail.body);
        // The unencrypted report was kept off xdg-email's command line.
        let logged = std::fs::read_to_string(tmp.path().join("mail.log")).unwrap();
        assert_eq!(logged, format!("--subject\n{SUBJECT}\n{TO}\n"));
        // --encrypt without gpg is refused before anything is asked.
        let wanted = ReportArgs {
            encrypt: true,
            ..Default::default()
        };
        let err = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &wanted,
            MODE,
            &tools,
        )
        .unwrap_err();
        assert!(err.starts_with("--encrypt needs gpg"), "{err}");
    }

    #[test]
    fn an_encrypted_report_opens_as_a_draft_with_its_body() {
        let tmp = tempfile::tempdir().unwrap();
        let server = key_server();
        let url = format!("{}/key.txt", server.uri());
        let tools = fake_tools(tmp.path(), REAL, true, &url);
        let mode = Mode {
            interactive: true,
            yes: true,
            ..MODE
        };
        let wanted = ReportArgs {
            encrypt: true,
            ..Default::default()
        };
        // Only the items are asked: --encrypt and --yes answer the rest.
        let _answers = Answers::new(&["", "", "", ".", ".", "", ""]);
        let mail = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &wanted,
            mode,
            &tools,
        )
        .unwrap();
        assert!(mail.opened && mail.encrypted);
        let logged = std::fs::read_to_string(tmp.path().join("mail.log")).unwrap();
        assert!(
            logged.starts_with(&format!("--subject\n{SUBJECT}\n--body\n-----BEGIN PGP")),
            "{logged}"
        );
        assert!(logged.ends_with(&format!("\n{TO}\n")), "{logged}");
        // A mail client that cannot be opened: printed instead.
        let broken = Tools {
            xdg_email: Some(vec!["false".to_string()]),
            ..tools
        };
        let _answers = Answers::new(&["", "", "", ".", ".", "", ""]);
        let mail = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &wanted,
            mode,
            &broken,
        )
        .unwrap();
        assert!(!mail.opened);
    }

    #[test]
    fn a_dry_run_and_json_run_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        // Nothing listens there, and no gpg script would be reached.
        let tools = fake_tools(tmp.path(), REAL, true, "http://127.0.0.1:1/key.txt");
        let dry = Mode {
            dry_run: true,
            ..MODE
        };
        let mail = run("zlib", None, &[], Some("Bad.".into()), &args(), dry, &tools).unwrap();
        assert!(!mail.encrypted && !mail.opened);
        assert!(mail.body.contains("Description:\nBad.\n"));
        assert!(!tmp.path().join("cache").exists());
        assert!(!tmp.path().join("mail.log").exists());
        let json = Mode { json: true, ..MODE };
        let clear = ReportArgs {
            no_encrypt: true,
            ..args()
        };
        let mail = run("zlib", None, &[], Some("Bad.".into()), &clear, json, &tools).unwrap();
        assert!(!mail.encrypted && !mail.opened);
        assert!(!tmp.path().join("mail.log").exists());
        // Without a description, and nobody to ask: an error naming the flag.
        let err = run("zlib", None, &[], None, &args(), MODE, &tools).unwrap_err();
        assert!(
            err.starts_with("say what the issue is with --description"),
            "{err}"
        );
        let err = run("zlib", None, &[], Some("  ".into()), &args(), MODE, &tools).unwrap_err();
        assert_eq!(err, "a report needs a description of the issue");
        // No cache directory to keep the key in.
        let homeless = Tools {
            cache_dir: None,
            ..tools
        };
        let err = run(
            "zlib",
            None,
            &[],
            Some("Bad.".into()),
            &args(),
            MODE,
            &homeless,
        )
        .unwrap_err();
        assert!(
            err.contains("neither $XDG_CACHE_HOME nor $HOME is set"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn the_installed_tools_and_the_key_url_are_detected() {
        use sandogasa_config::test_support::EnvGuard;
        let _env = EnvGuard::new(&[
            ("CENTOS_CONTRIBUTE_SECALERT_KEY_URL", "http://127.0.0.1:1/k"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CACHE_HOME", "/tmp/centos-contribute-test-cache"),
        ]);
        let tools = Tools::detect();
        assert_eq!(tools.key_url, "http://127.0.0.1:1/k");
        assert!(tools.desktop);
        assert_eq!(
            tools.cache_dir.as_deref(),
            Some(Path::new(
                "/tmp/centos-contribute-test-cache/centos-contribute"
            ))
        );
        let _plain = EnvGuard::new(&[]).unset(&["CENTOS_CONTRIBUTE_SECALERT_KEY_URL"]);
        assert_eq!(Tools::detect().key_url, KEY_URL);
    }
}
