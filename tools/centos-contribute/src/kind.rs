// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The kinds of contribution the tool knows, and which flags belong to
//! each.
//!
//! A kind decides what is asked and what the issue's summary looks
//! like. A security fix also asks whether the issue is public yet,
//! which decides where the request goes: an issue in Red Hat's Jira for
//! CVEs anyone can look up, or a mail to Red Hat Product Security for
//! an issue that is embargoed. The kinds are a closed list, so adding
//! one is adding a variant here and following the compiler.

/// What kind of contribution this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    /// A fix for a security issue: public CVEs, or one not public yet
    Security,
    /// A fix for one bug
    Bugfix,
    /// One improvement, such as enabling a build option
    Enhancement,
}

impl Kind {
    /// Every kind, in the order the question lists them.
    pub const ALL: [Kind; 3] = [Kind::Security, Kind::Bugfix, Kind::Enhancement];

    /// The kind's name, as `--type` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Security => "security",
            Kind::Bugfix => "bugfix",
            Kind::Enhancement => "enhancement",
        }
    }

    /// What the kind is for, as the question says it.
    pub fn describe(self) -> &'static str {
        match self {
            Kind::Security => {
                "a fix for a security issue: one or more public CVEs, or an issue \
                 that is not public yet, which is reported to Red Hat by mail instead"
            }
            Kind::Bugfix => "a fix for one bug",
            Kind::Enhancement => "one improvement, such as enabling a build option",
        }
    }
}

/// The flags that belong to some kinds only, as given on the command
/// line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    /// `--arch`.
    pub arch: bool,
    /// `--cve`.
    pub cve: bool,
    /// `--embargoed`.
    pub embargoed: bool,
    /// One of the security report's own flags (`--exploit`, …), by
    /// name.
    pub report: Option<&'static str>,
    /// `--encrypt` or `--no-encrypt`, by name.
    pub encrypt: Option<&'static str>,
    /// A flag about the Jira issue (`--issue`, `--file`, …), by name.
    pub issue: Option<&'static str>,
    /// `--fork`.
    pub fork: bool,
}

impl Given {
    /// The flag that says the security issue is not public, when one
    /// does: `--embargoed`, or one of the report's own, which only such
    /// an issue has.
    pub fn embargo(&self) -> Option<&'static str> {
        self.embargoed
            .then_some("--embargoed")
            .or(self.report)
            .or(self.encrypt)
    }

    /// The flag that makes the contribution a security fix, when one
    /// does: what a run without `--type` takes its kind from.
    pub fn security(&self) -> Option<&'static str> {
        self.embargo().or(self.cve.then_some("--cve"))
    }
}

/// An error when a flag was given that `kind` has no use for, naming
/// the flag and the kind it belongs to. Checked before anything is
/// asked or looked up: a flag silently ignored would look like it had
/// been honored.
pub fn check_flags(kind: Kind, given: &Given) -> Result<(), String> {
    if kind != Kind::Security {
        return match given.security() {
            Some(flag) => Err(format!(
                "{flag} belongs to --type security, not --type {}",
                kind.name()
            )),
            None => Ok(()),
        };
    }
    match given.embargo() {
        Some(flag) => check_embargoed(given, flag),
        None => Ok(()),
    }
}

/// An error when a flag was given that a security issue that is not
/// public has no use for: everything about a Jira issue or a fork is
/// public, and nothing is looked up. `said` is what said the issue is
/// embargoed, a flag or the answer at the terminal, for the error to
/// name.
pub fn check_embargoed(given: &Given, said: &str) -> Result<(), String> {
    if given.cve {
        return Err(format!(
            "--cve does not go with {said}: it names CVEs that are public, and nothing \
             is looked up for an issue that is not; describe its CVE in the report \
             instead"
        ));
    }
    if let Some(flag) = given.issue {
        return Err(format!(
            "{flag} is about a Jira issue, and an embargoed report ({said}) files none: \
             an issue there is public"
        ));
    }
    if given.fork {
        return Err(format!(
            "--fork does not go with an embargoed report ({said}): a fork and its \
             branches are public"
        ));
    }
    if given.arch {
        return Err(format!(
            "--arch does not go with an embargoed report ({said}): it says whose packages \
             to look a name up among, and nothing is looked up for one; say where the \
             issue was found with --environment"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_named_as_its_flag_value() {
        use clap::ValueEnum;
        for kind in Kind::ALL {
            let value = kind.to_possible_value().unwrap();
            assert_eq!(value.get_name(), kind.name());
            assert!(!kind.describe().is_empty());
        }
        assert_eq!(Kind::value_variants(), Kind::ALL);
        // The security kind says that an issue may not be public, and
        // where that one goes.
        assert!(Kind::Security.describe().contains("not public yet"));
        assert!(Kind::Security.describe().contains("by mail"));
        // Each reads as one sentence, whatever its source is wrapped to.
        for kind in Kind::ALL {
            assert!(!kind.describe().contains("  "), "{}", kind.describe());
        }
    }

    #[test]
    fn a_security_flag_says_the_kind_and_whether_the_issue_is_public() {
        let none = Given::default();
        assert_eq!((none.security(), none.embargo()), (None, None));
        // --cve names public CVEs: a security fix, and not embargoed.
        let cve = Given { cve: true, ..none };
        assert_eq!((cve.security(), cve.embargo()), (Some("--cve"), None));
        // --embargoed says it, and so does a flag only the report has.
        let embargoed = Given {
            embargoed: true,
            report: Some("--exploit"),
            ..none
        };
        assert_eq!(embargoed.embargo(), Some("--embargoed"));
        assert_eq!(embargoed.security(), Some("--embargoed"));
        let report = Given {
            report: Some("--exploit"),
            ..none
        };
        assert_eq!(report.embargo(), Some("--exploit"));
        let encrypt = Given {
            encrypt: Some("--no-encrypt"),
            ..none
        };
        assert_eq!(encrypt.security(), Some("--no-encrypt"));
        // A flag about the issue or the fork says neither.
        let other = Given {
            issue: Some("--file"),
            fork: true,
            ..none
        };
        assert_eq!((other.security(), other.embargo()), (None, None));
    }

    #[test]
    fn a_flag_of_another_kind_is_refused_by_name() {
        let none = Given::default();
        for kind in Kind::ALL {
            assert_eq!(check_flags(kind, &none), Ok(()));
        }
        // The security fix's flags are its own.
        let cve = Given { cve: true, ..none };
        let embargoed = Given {
            embargoed: true,
            ..none
        };
        let report = Given {
            report: Some("--exploit"),
            ..none
        };
        let encrypt = Given {
            encrypt: Some("--no-encrypt"),
            ..none
        };
        for given in [&cve, &embargoed, &report, &encrypt] {
            assert_eq!(check_flags(Kind::Security, given), Ok(()));
        }
        assert_eq!(
            check_flags(Kind::Bugfix, &cve).unwrap_err(),
            "--cve belongs to --type security, not --type bugfix"
        );
        assert_eq!(
            check_flags(Kind::Enhancement, &embargoed).unwrap_err(),
            "--embargoed belongs to --type security, not --type enhancement"
        );
        assert_eq!(
            check_flags(Kind::Bugfix, &report).unwrap_err(),
            "--exploit belongs to --type security, not --type bugfix"
        );
        assert_eq!(
            check_flags(Kind::Enhancement, &encrypt).unwrap_err(),
            "--no-encrypt belongs to --type security, not --type enhancement"
        );
        // The flags about the issue and the fork go with a public fix
        // of any kind.
        let issue = Given {
            issue: Some("--file"),
            fork: true,
            ..none
        };
        for kind in Kind::ALL {
            assert_eq!(check_flags(kind, &issue), Ok(()));
        }
    }

    #[test]
    fn nothing_public_goes_with_an_embargoed_report() {
        let none = Given::default();
        // A CVE to look up, whichever flag said the issue is embargoed.
        let cve = Given {
            cve: true,
            embargoed: true,
            ..none
        };
        assert_eq!(
            check_flags(Kind::Security, &cve).unwrap_err(),
            "--cve does not go with --embargoed: it names CVEs that are public, and \
             nothing is looked up for an issue that is not; describe its CVE in the \
             report instead"
        );
        let cve = Given {
            cve: true,
            report: Some("--impact"),
            ..none
        };
        let err = check_flags(Kind::Security, &cve).unwrap_err();
        assert!(err.starts_with("--cve does not go with --impact"), "{err}");
        // A Jira issue, or a fork.
        let issue = Given {
            embargoed: true,
            issue: Some("--file"),
            ..none
        };
        assert_eq!(
            check_flags(Kind::Security, &issue).unwrap_err(),
            "--file is about a Jira issue, and an embargoed report (--embargoed) files \
             none: an issue there is public"
        );
        let fork = Given {
            encrypt: Some("--encrypt"),
            fork: true,
            ..none
        };
        assert_eq!(
            check_flags(Kind::Security, &fork).unwrap_err(),
            "--fork does not go with an embargoed report (--encrypt): a fork and its \
             branches are public"
        );
        // What only a lookup uses.
        let arch = Given {
            embargoed: true,
            arch: true,
            ..none
        };
        let err = check_flags(Kind::Security, &arch).unwrap_err();
        assert!(
            err.starts_with("--arch does not go with an embargoed report (--embargoed)"),
            "{err}"
        );
        assert!(err.ends_with("with --environment"), "{err}");
        // The same when the answer came at the terminal, not by a flag.
        let asked = Given {
            issue: Some("--summary"),
            ..none
        };
        assert_eq!(check_flags(Kind::Security, &asked), Ok(()));
        let err = check_embargoed(&asked, "as you answered").unwrap_err();
        assert!(
            err.starts_with("--summary is about a Jira issue, and an embargoed report (as you"),
            "{err}"
        );
        assert_eq!(check_embargoed(&none, "as you answered"), Ok(()));
    }
}
