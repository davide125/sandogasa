// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `config`: the Jira login `contribute` files issues with, then the
//! GitLab token `propose-update` files its request with.
//!
//! `--token <host>` asks for that service's token alone, so someone who
//! only proposes updates sets up GitLab's without being asked for a
//! Jira login, which a plain `config` requires.

use crate::{gitlab, jira};

/// Ask for what each part wants, a part `--token` does not name being
/// left as it is. A host `--token` names that neither service is at is
/// an error, before anything is asked.
pub fn run(args: &sandogasa_cli::ConfigArgs) -> Result<(), Box<dyn std::error::Error>> {
    let (jira_host, gitlab_host) = (jira::host(), gitlab::host());
    args.token
        .check([jira_host.as_str(), gitlab_host.as_str()])?;
    let wanted = |host: &str| !args.tokens_only() || args.token.again(host);
    if wanted(&jira_host) {
        jira::configure(args)?;
    }
    if wanted(&gitlab_host) {
        gitlab::configure(args)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_config::test_support::{Answers, EnvGuard};

    /// Nothing listens at either: no check can be made, and the two
    /// services are at hosts `--token` can tell apart.
    const JIRA: &str = "http://127.0.0.1:1";
    const GITLAB: &str = "http://localhost:1";

    fn env(home: &std::path::Path) -> EnvGuard {
        let home = home.display().to_string();
        jira::tests::forget_tokens(JIRA);
        gitlab::tests::forget_token(GITLAB);
        EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &home),
            ("CENTOS_CONTRIBUTE_JIRA_BASE", JIRA),
            ("CENTOS_CONTRIBUTE_GITLAB_BASE", GITLAB),
        ])
        .unset(&["JIRA_EMAIL", "JIRA_TOKEN", "GITLAB_TOKEN"])
    }

    fn token_for(host: &str) -> sandogasa_cli::ConfigArgs {
        let mut args = sandogasa_cli::ConfigArgs::default();
        args.token.hosts.push(host.to_string());
        args
    }

    #[test]
    #[serial_test::serial]
    fn config_asks_for_the_jira_login_then_the_gitlab_token() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path());
        let answers = Answers::new(&["me@example.com", "jira-1", "glpat-1"]);
        run(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            jira::credentials(),
            (Some("me@example.com".into()), Some("jira-1".into()))
        );
        assert_eq!(gitlab::token().as_deref(), Some("glpat-1"));

        // `--token` for Jira's host asks for that token alone.
        let answers = Answers::new(&["jira-2"]);
        run(&token_for(&jira::host())).unwrap();
        assert_eq!(answers.asked().len(), 1, "{:?}", answers.asked());
        assert_eq!(jira::credentials().1.as_deref(), Some("jira-2"));
        assert_eq!(gitlab::token().as_deref(), Some("glpat-1"));
        jira::tests::forget_tokens(JIRA);
        gitlab::tests::forget_token(GITLAB);
    }

    /// Someone who only proposes updates has no Jira login to give.
    #[test]
    #[serial_test::serial]
    fn the_gitlab_token_alone_is_set_up_without_a_jira_login() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path());
        let answers = Answers::new(&["glpat-2"]);
        run(&token_for(&gitlab::host())).unwrap();
        assert_eq!(answers.asked().len(), 1, "{:?}", answers.asked());
        assert_eq!(gitlab::token().as_deref(), Some("glpat-2"));
        assert_eq!(jira::credentials(), (None, None));
        gitlab::tests::forget_token(GITLAB);
    }

    #[test]
    #[serial_test::serial]
    fn a_host_neither_service_is_at_is_refused_before_anything_is_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path());
        let answers = Answers::new(&[]);
        let err = run(&token_for("nowhere.example")).unwrap_err().to_string();
        assert!(
            err.contains("no secret is kept for nowhere.example"),
            "{err}"
        );
        assert!(
            err.contains(&jira::host()) && err.contains(&gitlab::host()),
            "{err}"
        );
        assert!(answers.asked().is_empty());
    }
}
