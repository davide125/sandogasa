// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::path::Path;
use std::process::Command;

/// Kerberos ticket status.
#[derive(Debug, PartialEq)]
pub enum TicketStatus {
    /// Valid ticket exists.
    Valid,
    /// Ticket is expired but renewable.
    ExpiredRenewable,
    /// No valid ticket (expired and not renewable, or no ticket at all).
    None,
}

/// Read the Fedora UPN (User Principal Name) from ~/.fedora.upn.
pub fn read_fedora_upn() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    fedora_upn_in(Path::new(&home))
}

/// Check the current Kerberos ticket status.
pub fn ticket_status() -> TicketStatus {
    let output = tool("klist").arg("-s").output();

    match output {
        Ok(o) if o.status.success() => TicketStatus::Valid,
        _ => {
            // klist -s failed — check if there's a renewable ticket
            let output = tool("klist").output();
            match output {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    if stdout.contains("renew until") {
                        TicketStatus::ExpiredRenewable
                    } else {
                        TicketStatus::None
                    }
                }
                Err(_) => TicketStatus::None,
            }
        }
    }
}

/// Attempt to renew an expired Kerberos ticket.
///
/// Returns `Ok(())` if renewal succeeded, `Err` with a message otherwise.
pub fn renew_ticket() -> Result<(), String> {
    let output = tool("kinit")
        .arg("-R")
        .status()
        .map_err(|e| format!("failed to run kinit: {e}"))?;

    if output.success() {
        Ok(())
    } else {
        Err("kinit -R failed — ticket may no longer be renewable".to_string())
    }
}

/// The command that gets a new ticket for the FAS user `user`:
/// `fkinit -u <user>` when fedora-packager-kerberos is installed
/// (`fkinit`), `kinit <user>@FEDORAPROJECT.ORG` otherwise. For an
/// account with a one-time password, plain kinit asks only "Enter OTP
/// Token Value", which wants the password and the code typed together,
/// and fails preauthentication when given the code alone. fkinit asks
/// for each separately, gets an anonymous armor ticket, and passes the
/// two joined through it.
fn new_ticket_command(user: &str, fkinit: bool) -> (&'static str, Vec<String>) {
    if fkinit {
        ("fkinit", vec!["-u".to_string(), user.to_string()])
    } else {
        ("kinit", vec![format!("{user}@FEDORAPROJECT.ORG")])
    }
}

/// Make sure there is a valid ticket: renew one that has expired but is
/// still renewable or, at a terminal, get a new one for the user in
/// `~/.fedora.upn` (see [`new_ticket_command`]), which asks for the
/// password. Otherwise the error is `remedy`, which says what to do
/// instead (e.g. "run `fkinit -u <you>`").
pub fn ensure_ticket(remedy: &str) -> Result<(), String> {
    let interactive = std::io::IsTerminal::is_terminal(&std::io::stdin());
    ensure_ticket_for(read_fedora_upn(), interactive, remedy)
}

/// Acquire a new Kerberos ticket for the given principal.
///
/// This runs `kinit` interactively, prompting the user for their password.
pub fn acquire_ticket(principal: &str) -> Result<(), String> {
    let output = tool("kinit")
        .arg(principal)
        .status()
        .map_err(|e| format!("failed to run kinit: {e}"))?;

    if output.success() {
        Ok(())
    } else {
        Err("kinit failed — check your password".to_string())
    }
}

/// The trimmed contents of `~/.fedora.upn` under `home`.
fn fedora_upn_in(home: &Path) -> Option<String> {
    std::fs::read_to_string(home.join(".fedora.upn"))
        .ok()
        .map(|s| s.trim().to_string())
}

#[cfg(test)]
thread_local! {
    /// A directory of scripts run with `sh` in place of the Kerberos
    /// tools of the same name, for the tests on this thread.
    static STAND_INS: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// A command running `program`, or in a test, its stand-in script.
fn tool(program: &str) -> Command {
    #[cfg(test)]
    if let Some(dir) = STAND_INS.with(|s| s.borrow().clone()) {
        let mut cmd = Command::new("sh");
        cmd.arg(dir.join(program));
        return cmd;
    }
    Command::new(program)
}

/// Whether `fkinit` (fedora-packager-kerberos) is installed.
fn fkinit_installed() -> bool {
    #[cfg(test)]
    if let Some(dir) = STAND_INS.with(|s| s.borrow().clone()) {
        return dir.join("fkinit").exists();
    }
    sandogasa_cli::require_tools(&[("fkinit", "", None)]).is_ok()
}

/// [`ensure_ticket`] for the FAS user `upn`, asking for a password only
/// when `interactive`.
fn ensure_ticket_for(upn: Option<String>, interactive: bool, remedy: &str) -> Result<(), String> {
    let status = ticket_status();
    if status == TicketStatus::Valid
        || (status == TicketStatus::ExpiredRenewable && renew_ticket().is_ok())
    {
        return Ok(());
    }
    let upn = upn
        .filter(|u| !u.is_empty())
        .ok_or_else(|| remedy.to_string())?;
    if !interactive {
        return Err(remedy.to_string());
    }
    let (program, args) = new_ticket_command(&upn, fkinit_installed());
    eprintln!("no Kerberos ticket; running {program} {}", args.join(" "));
    let ran = tool(program)
        .args(&args)
        .status()
        .map_err(|e| format!("failed to run {program}: {e}; {remedy}"))?;
    if ran.success() {
        Ok(())
    } else {
        Err(format!("{program} failed; {remedy}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_ticket_comes_from_fkinit_where_it_is_installed() {
        assert_eq!(
            new_ticket_command("alice", true),
            ("fkinit", vec!["-u".to_string(), "alice".to_string()])
        );
        assert_eq!(
            new_ticket_command("alice", false),
            ("kinit", vec!["alice@FEDORAPROJECT.ORG".to_string()])
        );
    }

    /// Stand-ins for this thread's tests: each `(name, script)` written
    /// to a temporary directory, with `calls` there logging each run's
    /// name and arguments.
    fn stand_ins(scripts: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls");
        for (name, script) in scripts {
            let script = format!("echo \"{name} $*\" >> '{}'\n{script}\n", log.display());
            std::fs::write(dir.path().join(name), script).unwrap();
        }
        STAND_INS.with(|s| *s.borrow_mut() = Some(dir.path().to_path_buf()));
        dir
    }

    fn calls(dir: &tempfile::TempDir) -> Vec<String> {
        std::fs::read_to_string(dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    const KLIST_EXPIRED: &str = r#"[ "$1" = -s ] && exit 1
echo "Default principal: alice@FEDORAPROJECT.ORG"
echo "11/30/26 10:00  12/01/26 10:00  krbtgt/FEDORAPROJECT.ORG"
echo "	renew until 12/07/26 10:00""#;

    #[test]
    fn the_ticket_is_valid_renewable_or_missing_as_klist_says() {
        let _d = stand_ins(&[("klist", "exit 0")]);
        assert_eq!(ticket_status(), TicketStatus::Valid);
        let _d = stand_ins(&[("klist", KLIST_EXPIRED)]);
        assert_eq!(ticket_status(), TicketStatus::ExpiredRenewable);
        let d = stand_ins(&[("klist", "echo 'klist: No credentials cache found'; exit 1")]);
        assert_eq!(ticket_status(), TicketStatus::None);
        assert_eq!(calls(&d), ["klist -s", "klist "]);
    }

    #[test]
    fn renewing_and_acquiring_a_ticket_report_kinits_failure() {
        let d = stand_ins(&[("kinit", "exit 0")]);
        renew_ticket().unwrap();
        acquire_ticket("alice@FEDORAPROJECT.ORG").unwrap();
        assert_eq!(calls(&d), ["kinit -R", "kinit alice@FEDORAPROJECT.ORG"]);
        let _d = stand_ins(&[("kinit", "exit 1")]);
        assert!(
            renew_ticket()
                .unwrap_err()
                .contains("no longer be renewable")
        );
        assert!(
            acquire_ticket("x")
                .unwrap_err()
                .contains("check your password")
        );
    }

    #[test]
    fn a_valid_or_renewed_ticket_needs_no_password() {
        let d = stand_ins(&[("klist", "exit 0")]);
        ensure_ticket_for(None, false, "remedy").unwrap();
        ensure_ticket("remedy").unwrap();
        assert_eq!(calls(&d), ["klist -s", "klist -s"]);
        let d = stand_ins(&[("klist", KLIST_EXPIRED), ("kinit", "exit 0")]);
        ensure_ticket_for(None, false, "remedy").unwrap();
        assert_eq!(calls(&d), ["klist -s", "klist ", "kinit -R"]);
    }

    #[test]
    fn without_a_user_or_a_terminal_the_remedy_is_the_error() {
        // Renewable, but the renewal fails.
        let _d = stand_ins(&[("klist", KLIST_EXPIRED), ("kinit", "exit 1")]);
        assert_eq!(
            ensure_ticket_for(None, true, "remedy"),
            Err("remedy".into())
        );
        let d = stand_ins(&[("klist", "exit 1"), ("kinit", "exit 0")]);
        let none = || ensure_ticket_for(Some(String::new()), true, "remedy");
        assert_eq!(none(), Err("remedy".into()));
        let alice = Some("alice".to_string());
        assert_eq!(
            ensure_ticket_for(alice, false, "remedy"),
            Err("remedy".into())
        );
        assert!(!calls(&d).iter().any(|c| c.starts_with("kinit")));
    }

    #[test]
    fn at_a_terminal_a_new_ticket_is_asked_for() {
        let alice = || Some("alice".to_string());
        let d = stand_ins(&[("klist", "exit 1"), ("fkinit", "exit 0")]);
        ensure_ticket_for(alice(), true, "remedy").unwrap();
        assert_eq!(calls(&d).last().unwrap(), "fkinit -u alice");
        let d = stand_ins(&[("klist", "exit 1"), ("kinit", "exit 1")]);
        assert_eq!(
            ensure_ticket_for(alice(), true, "remedy"),
            Err("kinit failed; remedy".into())
        );
        assert_eq!(calls(&d).last().unwrap(), "kinit alice@FEDORAPROJECT.ORG");
    }

    #[test]
    fn the_fedora_user_is_read_trimmed_from_fedora_upn() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(fedora_upn_in(home.path()), None);
        std::fs::write(home.path().join(".fedora.upn"), "alice\n").unwrap();
        assert_eq!(fedora_upn_in(home.path()).as_deref(), Some("alice"));
    }
}
