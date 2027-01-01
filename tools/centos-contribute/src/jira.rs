// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Red Hat's Jira, for this tool: where it is, the login an issue is
//! filed with, and the part of the `config` command that sets the login
//! up ([`crate::config`] runs it).
//!
//! The login is the one the sandogasa tools share: the Atlassian email
//! in the shared identity file, and the API token in the keyring entry
//! for that account, so one set up by `cpu-sig-tracker config` serves
//! here, and the other way around. Without a keyring the token is kept
//! in this tool's own config file.

use sandogasa_config::identity;
use sandogasa_config::jira_login::{self, FileToken, FromEnv, Login};
use sandogasa_config::secret::{self, ConfigSecret, SecretRef};
use sandogasa_jira::JiraClient;
use serde::Deserialize;

/// The tool's name: its config directory, and how messages name it.
pub const TOOL: &str = "centos-contribute";

/// The command that sets up the Jira login, as notes name it.
pub const SET_UP: &str = "centos-contribute config";

sandogasa_config::keyring_fn!();

/// The keyring label of the Jira token, shared with the other tools.
const TOKEN_LABEL: &str = "sandogasa: Jira API token";

/// The tool's config file, as far as the tool reads it.
#[derive(Debug, Default, Deserialize)]
pub struct Config {
    pub jira: Option<JiraConfig>,
}

/// The `[jira]` table: an email kept apart from the shared one, and
/// the token where there is no keyring to keep it in.
#[derive(Debug, Default, Deserialize)]
pub struct JiraConfig {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub access_token: String,
}

/// Red Hat's Jira: [`sandogasa_cbs::rhel_jira::SITE`], or
/// `CENTOS_CONTRIBUTE_JIRA_BASE` (a test's local server).
pub fn site() -> String {
    std::env::var("CENTOS_CONTRIBUTE_JIRA_BASE")
        .unwrap_or_else(|_| sandogasa_cbs::rhel_jira::SITE.to_string())
}

/// The Jira's host, as `config --token` names it.
pub fn host() -> String {
    identity::host_of(&site())
}

pub fn config_file() -> sandogasa_config::ConfigFile {
    sandogasa_config::ConfigFile::for_tool(TOOL)
}

/// The login for [`site`], and the tokens found that it leaves unused.
/// The email is `JIRA_EMAIL`, else the tool's own, else the one the
/// sandogasa tools share; the token is `JIRA_TOKEN`, else the keyring's
/// for that email, else the config file's. An empty variable counts as
/// unset.
///
/// On an Atlassian Cloud site, as Red Hat's Jira is, a token is used
/// only with the email of the account it belongs to, which is
/// [`jira_login::cloud`]'s rule: `JIRA_TOKEN` counts only beside
/// `JIRA_EMAIL`, the config file's token only for the email saved with
/// it, and with no email there is no token. What that leaves out is in
/// [`Login::unused`], for the run to warn about.
///
/// The keyring is asked only for an account's token. Asked for the
/// site's alone, it answers with whichever account's another tool kept
/// there.
pub fn login() -> Login {
    let site = site();
    let own = config_file().load::<Config>().ok().and_then(|c| c.jira);
    let env = FromEnv::read();
    let saved = saved_email(&site, own.as_ref());
    if jira_login::on_cloud(&site) {
        let in_file = FileToken::read(&config_file(), &site);
        return jira_login::cloud(keyring(), &site, &env, saved.as_deref(), in_file.as_ref());
    }
    // A self-hosted Jira takes a personal access token alone.
    let email = env.email().map(str::to_string).or(saved);
    let store: &dyn secret::SecretStore = match email {
        Some(_) => keyring(),
        None => &secret::NoKeyring,
    };
    let token = secret::resolve(
        store,
        Some("JIRA_TOKEN"),
        &token_entry(&site, email.as_deref()),
        own.as_ref().map(|j| j.access_token.as_str()),
    );
    Login::new(email, token)
}

/// The email and token of [`login`], as [`client`] takes them.
pub fn credentials() -> (Option<String>, Option<String>) {
    let login = login();
    (login.email, login.token)
}

/// The account `JIRA_EMAIL` names and the one a login is saved for,
/// when they are two. [`configure`] then cannot give the run a login:
/// it saves one for the saved account, and the variable goes on naming
/// the other.
pub fn other_account() -> Option<(String, String)> {
    let named = FromEnv::read().email()?.to_string();
    let own = config_file().load::<Config>().ok().and_then(|c| c.jira);
    let saved = saved_email(&site(), own.as_ref())?.trim().to_string();
    (!named.eq_ignore_ascii_case(&saved)).then_some((named, saved))
}

/// Why a run has no login, and what gives it one, for a run that
/// [`login`] found no token for.
pub fn no_login() -> String {
    match other_account() {
        Some((named, saved)) => format!(
            "no Jira token is found for {named}, the account JIRA_EMAIL names, and the saved \
             login is for {saved}: set JIRA_TOKEN to {named}'s token, or unset JIRA_EMAIL"
        ),
        None => {
            format!("no Jira login is set up: run `{SET_UP}`, or set JIRA_EMAIL and JIRA_TOKEN")
        }
    }
}

/// A client for [`site`], logged in with `credentials` when they hold
/// a token and anonymous otherwise, which reads public issues.
pub fn client(credentials: &(Option<String>, Option<String>)) -> Result<JiraClient, String> {
    let (email, token) = credentials.clone();
    sandogasa_cli::block_on(JiraClient::for_site(&site(), email, token)).and_then(|c| c)
}

/// The page that files an issue by hand in the RHEL project for the
/// release `major`: Jira's create form, with the project, the Bug type
/// and the release's affected version chosen. Each is named by the id
/// the site gives it, which its REST API lists
/// (`/rest/api/2/project/RHEL`); a release with no id here gets the
/// form without a version.
pub fn create_link(major: u32) -> String {
    let base = format!(
        "{}/secure/CreateIssueDetails!init.jspa?pid=10390&issuetype=10016",
        sandogasa_cbs::rhel_jira::SITE
    );
    match major {
        9 => format!("{base}&versions=27130"),
        10 => format!("{base}&versions=27178"),
        11 => format!("{base}&versions=27093"),
        _ => base,
    }
}

/// `config`'s Jira part: ask for the Atlassian email and API token,
/// check them with Jira, and save them where the sandogasa tools share
/// them. `--all` asks about both again, and `--token <host>` for the
/// token alone.
pub fn configure(args: &sandogasa_cli::ConfigArgs) -> Result<(), Box<dyn std::error::Error>> {
    let site = site();
    let host = host();
    let cf = config_file();
    let own = cf
        .load_user::<Config>()
        .ok()
        .and_then(|c| c.jira)
        .and_then(|j| j.email)
        .unwrap_or_default();
    let hint = format!(
        "  Red Hat's Jira at {site} is an Atlassian Cloud site: issues are filed with\n  \
         your Atlassian account's email and an API token.\n{}",
        sandogasa_config::credentials::token_help(TOKEN_LABEL, TOOL, &site).trim_end()
    );
    let email = if args.tokens_only() {
        identity::resolve(&identity::JIRA_EMAIL, &host, &own).ok_or(
            "no Atlassian email is saved to enter a token for; run `config` without --token",
        )?
    } else {
        identity::prompt(
            &identity::JIRA_EMAIL,
            &host,
            TOOL,
            &own,
            &sandogasa_config::Setting::new("Atlassian account", "email")
                .hint(&hint)
                .validated(&sandogasa_config::validate_email),
            args.all,
        )?
    };

    let token = token_secret(token_entry(&site, Some(&email)));
    let review = args.review_secret(&host);
    let (saved, before) = token.saved(&cf, keyring(), review, &args.reenable())?;
    let entered = sandogasa_config::ask(
        &sandogasa_config::Setting::new("Jira", "API token").sensitive(),
        &saved,
        review,
    )?;
    let checked =
        sandogasa_cli::credential::validated_key_blocking("Jira", "API token", entered, |t| {
            verdict(&site, &email, t)
        });

    // The tool's own file first, then the shared one: nothing moves
    // there unless this save worked.
    cf.save(&own_email_table(&email))?;
    token.save(&cf, keyring(), checked.key, &before)?;
    identity::settle(
        &identity::JIRA_EMAIL,
        &host,
        TOOL,
        &identity::Answer::new(&own, &email, args.all),
        &args.ask_to_share(),
    )?;
    if cf.path().exists() {
        eprintln!("{}", sandogasa_config::saved_line(cf.path()));
    }
    Ok(())
}

/// The email a login is saved for: the tool's `own`, else the one the
/// sandogasa tools share for `site`.
fn saved_email(site: &str, own: Option<&JiraConfig>) -> Option<String> {
    identity::resolve(
        &identity::JIRA_EMAIL,
        &identity::host_of(site),
        own.and_then(|j| j.email.as_deref()).unwrap_or(""),
    )
}

/// The Jira token's keyring entry: the site's, for the Atlassian
/// account `email` when there is one.
fn token_entry(site: &str, email: Option<&str>) -> SecretRef {
    let entry = SecretRef::for_url(site, TOKEN_LABEL);
    match email {
        Some(e) => entry.account(e),
        None => entry,
    }
}

/// The token as `config` keeps it: in the keyring `entry` when there
/// is a keyring, else as `[jira] access_token`.
fn token_secret(entry: SecretRef) -> ConfigSecret<'static> {
    ConfigSecret::new(TOOL, "jira", "access_token", "Jira API token", entry)
}

/// `[jira] email = <email>`, for the tool's own file.
fn own_email_table(email: &str) -> toml::Table {
    let mut jira = toml::Table::new();
    jira.insert("email".to_string(), toml::Value::String(email.to_string()));
    let mut file = toml::Table::new();
    file.insert("jira".to_string(), toml::Value::Table(jira));
    file
}

/// What Jira says to `email` and `token`: whose they are, that it
/// refuses them, or that it could not be asked.
fn verdict(site: &str, email: &str, token: &str) -> sandogasa_cli::credential::KeyVerdict {
    use sandogasa_cli::credential::KeyVerdict;
    let asked = sandogasa_cli::block_on(async {
        let client =
            JiraClient::for_site(site, Some(email.to_string()), Some(token.to_string())).await?;
        client.myself().await.map_err(|e| match e.status() {
            Some(s) if s.as_u16() == 401 => "401".to_string(),
            _ => e.to_string(),
        })
    })
    .and_then(|r| r);
    match asked {
        Ok(me) => KeyVerdict::Accepted(format!("valid ({}).", me.display_name)),
        Err(e) if e == "401" => KeyVerdict::Refused(
            "Jira rejected them (401): the token, or the account it belongs to, is not \
             one Jira has; a scoped token needs read:jira-user."
                .to_string(),
        ),
        Err(e) => KeyVerdict::Unknown(format!("could not be checked ({e}); kept as entered.")),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use sandogasa_config::jira_login::Unused;
    use sandogasa_config::test_support::{Answers, EnvGuard};

    /// Forget every token the tests' keyring holds for the Jira at
    /// `site`. The keyring is one for the whole test binary and an
    /// entry is named by host and port, so a local server given a port
    /// an earlier test's server had would find the token that test
    /// saved, and a test of a run with no login would have one.
    pub fn forget_tokens(site: &str) {
        keyring().clear(&token_entry(site, None)).unwrap();
    }

    /// The environment for a test: config under `home`, Jira at `base`,
    /// and no login leaking in from the developer's own.
    fn env(home: &std::path::Path, base: &str) -> EnvGuard {
        let home = home.display().to_string();
        EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &home),
            ("CENTOS_CONTRIBUTE_JIRA_BASE", base),
        ])
        .unset(&["JIRA_EMAIL", "JIRA_TOKEN"])
    }

    #[test]
    #[serial_test::serial]
    fn the_login_is_the_envs_the_tools_own_or_the_shared_one() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "https://jira.example");
        assert_eq!(site(), "https://jira.example");
        assert_eq!(credentials(), (None, None));
        // The email the sandogasa tools share, with the keyring's token
        // for that account.
        std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
        std::fs::write(
            tmp.path().join("sandogasa/config.toml"),
            "[jira.\"jira.example\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        let entry = token_entry("https://jira.example", Some("me@example.com"));
        keyring().store(&entry, "in-keyring").unwrap();
        assert_eq!(
            credentials(),
            (Some("me@example.com".into()), Some("in-keyring".into()))
        );
        // The tool's own email wins over the shared one, and its file's
        // token serves where the keyring has none for that account.
        std::fs::create_dir_all(tmp.path().join(TOOL)).unwrap();
        std::fs::write(
            tmp.path().join(TOOL).join("config.toml"),
            "[jira]\nemail = \"other@example.com\"\naccess_token = \"in-file\"\n",
        )
        .unwrap();
        assert_eq!(
            credentials(),
            (Some("other@example.com".into()), Some("in-file".into()))
        );
        // The environment wins over both; an empty variable is unset.
        {
            let _vars = EnvGuard::new(&[("JIRA_EMAIL", "env@example.com"), ("JIRA_TOKEN", "t")]);
            assert_eq!(
                credentials(),
                (Some("env@example.com".into()), Some("t".into()))
            );
        }
        let _empty = EnvGuard::new(&[("JIRA_EMAIL", ""), ("JIRA_TOKEN", "")]);
        assert_eq!(credentials().0.as_deref(), Some("other@example.com"));
        keyring().clear(&entry).unwrap();
    }

    /// What `cpu-sig-tracker config` leaves when it keeps the email in
    /// its own file: a token in the keyring under an account this tool
    /// does not know of.
    #[test]
    #[serial_test::serial]
    fn the_keyring_is_asked_only_for_a_known_accounts_token() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "https://jira.example");
        let entry = token_entry("https://jira.example", Some("me@example.com"));
        keyring().store(&entry, "theirs").unwrap();
        // Asked for the site alone, the keyring would answer with it.
        let site_alone = token_entry("https://jira.example", None);
        assert_eq!(
            keyring().lookup(&site_alone).unwrap().as_deref(),
            Some("theirs")
        );
        // It is not asked: no email, no token.
        assert_eq!(credentials(), (None, None));
        // The token's account, once known, finds it.
        {
            let _email = EnvGuard::new(&[("JIRA_EMAIL", "me@example.com")]);
            assert_eq!(
                credentials(),
                (Some("me@example.com".into()), Some("theirs".into()))
            );
            // Another account does not.
            let _other = EnvGuard::new(&[("JIRA_EMAIL", "you@example.com")]);
            assert_eq!(credentials(), (Some("you@example.com".into()), None));
        }
        // A token given outright is still taken as given.
        let _token = EnvGuard::new(&[("JIRA_TOKEN", "given")]);
        assert_eq!(credentials(), (None, Some("given".into())));
        keyring().clear(&entry).unwrap();
    }

    /// `JIRA_TOKEN` exported for another Jira must not reach Red Hat's
    /// under the email this tool has saved.
    #[test]
    #[serial_test::serial]
    fn a_token_alone_is_not_one_an_atlassian_cloud_site_is_sent() {
        let cloud = sandogasa_cbs::rhel_jira::SITE;
        let tmp = tempfile::tempdir().unwrap();
        let entry = token_entry(cloud, Some("me@example.com"));
        {
            let _env = env(tmp.path(), cloud);
            assert!(login().unused.is_empty());
            // Alone, with no email anywhere: no login at all.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "elsewhere")]);
            assert_eq!(login().unused, [Unused::EnvToken]);
            assert_eq!(credentials(), (None, None));
            // With an email saved, the saved login is the one used.
            std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
            std::fs::write(
                tmp.path().join("sandogasa/config.toml"),
                "[jira.\"redhat.atlassian.net\"]\nemail = \"me@example.com\"\n",
            )
            .unwrap();
            assert_eq!(credentials(), (Some("me@example.com".into()), None));
            keyring().store(&entry, "saved").unwrap();
            assert_eq!(
                credentials(),
                (Some("me@example.com".into()), Some("saved".into()))
            );
            assert_eq!(login().unused, [Unused::EnvToken]);
            // Beside JIRA_EMAIL it is that account's, and used.
            let _both = EnvGuard::new(&[("JIRA_EMAIL", "env@example.com")]);
            assert!(login().unused.is_empty());
            assert_eq!(
                credentials(),
                (Some("env@example.com".into()), Some("elsewhere".into()))
            );
        }
        keyring().clear(&entry).unwrap();
        // A token the tool's own file holds, with no email to go with
        // it, is not sent either.
        let alone = tempfile::tempdir().unwrap();
        {
            let _env = env(alone.path(), cloud);
            std::fs::create_dir_all(alone.path().join(TOOL)).unwrap();
            std::fs::write(
                alone.path().join(TOOL).join("config.toml"),
                "[jira]\naccess_token = \"in-file\"\n",
            )
            .unwrap();
            assert_eq!(credentials(), (None, None));
            assert_eq!(login().unused, [Unused::FileTokenAlone]);
        }
        // A self-hosted Jira takes a personal access token alone.
        let _env = env(tmp.path(), "https://jira.example");
        let _token = EnvGuard::new(&[("JIRA_TOKEN", "pat")]);
        assert!(login().unused.is_empty());
        assert_eq!(credentials().1.as_deref(), Some("pat"));
    }

    /// Without a keyring the token is in the tool's own file, saved for
    /// one account: Red Hat's Jira must not be sent it under the email
    /// `JIRA_EMAIL` gives for another.
    #[test]
    #[serial_test::serial]
    fn the_files_token_is_not_sent_under_another_accounts_email() {
        let cloud = sandogasa_cbs::rhel_jira::SITE;
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), cloud);
        let own = tmp.path().join(TOOL).join("config.toml");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(
            &own,
            "[jira]\nemail = \"me@example.com\"\naccess_token = \"in-file\"\n",
        )
        .unwrap();
        let mine = (
            Some("me@example.com".to_string()),
            Some("in-file".to_string()),
        );
        assert_eq!(credentials(), mine);
        assert!(login().unused.is_empty());
        assert_eq!(other_account(), None);
        {
            let _other = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
            assert_eq!(
                other_account(),
                Some(("ci@example.com".into(), "me@example.com".into()))
            );
            let found = login();
            assert_eq!(found.email.as_deref(), Some("ci@example.com"));
            assert_eq!(found.token, None);
            assert_eq!(
                found.unused,
                [Unused::FileToken {
                    saved: "me@example.com".into(),
                    used: "ci@example.com".into(),
                    from_env: true,
                }]
            );
            let warnings = found.warnings(cloud, Some(SET_UP));
            assert!(
                warnings[0].contains("was saved for me@example.com")
                    && warnings[0].contains("redhat.atlassian.net"),
                "{warnings:?}"
            );
            // With that account's token beside it, the two are the login.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "given")]);
            assert_eq!(
                credentials(),
                (Some("ci@example.com".into()), Some("given".into()))
            );
            assert!(login().unused.is_empty());
        }
        // The same account named by the variable is no other one.
        {
            let _same = EnvGuard::new(&[("JIRA_EMAIL", "Me@Example.com")]);
            assert_eq!(credentials(), mine);
            assert_eq!(other_account(), None);
        }
        // Once the email is kept where the tools share it, that is the
        // one the file's token was saved with.
        std::fs::write(&own, "[jira]\naccess_token = \"in-file\"\n").unwrap();
        std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
        std::fs::write(
            tmp.path().join("sandogasa/config.toml"),
            "[jira.\"redhat.atlassian.net\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        assert_eq!(credentials(), mine);
        let _other = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
        assert_eq!(credentials(), (Some("ci@example.com".into()), None));
    }

    /// The tool keeps its email where the shared identity table says.
    #[test]
    #[serial_test::serial]
    fn the_config_reads_the_email_where_the_identity_table_says() {
        let fields: Vec<_> = identity::fields_of(TOOL).collect();
        assert_eq!(fields.len(), 1);
        let config: Config = toml::from_str(&fields[0].toml("me@example.com")).unwrap();
        assert_eq!(
            config.jira.unwrap().email.as_deref(),
            Some("me@example.com")
        );
        assert_eq!(
            toml::to_string(&own_email_table("me@example.com")).unwrap(),
            fields[0].toml("me@example.com")
        );
    }

    #[test]
    fn the_create_link_names_the_release_by_the_sites_id_for_it() {
        // The RHEL project and its Bug type, as the site numbers them.
        let form = "https://redhat.atlassian.net/secure/CreateIssueDetails!init.jspa\
                    ?pid=10390&issuetype=10016";
        assert_eq!(create_link(9), format!("{form}&versions=27130"));
        assert_eq!(create_link(10), format!("{form}&versions=27178"));
        assert_eq!(create_link(11), format!("{form}&versions=27093"));
        // A release with no id here: the form, and no version chosen.
        assert_eq!(create_link(12), form);
    }

    /// `config` asks for the email and the token, and saves the email
    /// for every tool and the token in the keyring; a Jira that cannot
    /// be asked leaves the token as entered.
    #[test]
    #[serial_test::serial]
    fn config_saves_the_email_for_every_tool_and_the_token_in_the_keyring() {
        let tmp = tempfile::tempdir().unwrap();
        // Nothing listens there: the check cannot be made.
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        let answers = Answers::new(&["me@example.com", "tok-1"]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.left(), 0);
        let shared = std::fs::read_to_string(tmp.path().join("sandogasa/config.toml")).unwrap();
        assert!(shared.contains("email = \"me@example.com\""), "{shared}");
        // Nothing is left for the tool's own file to hold.
        assert!(!config_file().path().exists());
        assert_eq!(
            credentials(),
            (Some("me@example.com".into()), Some("tok-1".into()))
        );
        // A second run keeps both, asking nothing.
        let again = Answers::new(&[]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert!(again.asked().is_empty(), "{:?}", again.asked());
        keyring()
            .clear(&token_entry(&site(), Some("me@example.com")))
            .unwrap();
    }

    /// Another email than the shared one is asked about: for every tool,
    /// or for this one alone, which a later plain run keeps unasked
    /// (#488).
    #[test]
    #[serial_test::serial]
    fn config_asks_before_replacing_the_shared_email() {
        let mut all = sandogasa_cli::ConfigArgs::default();
        all.all = true;
        let table = |email: &str| format!("[jira.\"127.0.0.1:1\"]\nemail = \"{email}\"\n");
        for (yes, shared) in [(true, "ci@example.com"), (false, "me@example.com")] {
            let tmp = tempfile::tempdir().unwrap();
            let _env = env(tmp.path(), "http://127.0.0.1:1");
            let file = tmp.path().join("sandogasa/config.toml");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, table("me@example.com")).unwrap();
            // Enter alone answers nothing: the question comes again.
            let answer = if yes { "y" } else { "n" };
            let answers = Answers::new(&["ci@example.com", "tok-1", "", answer]);
            configure(&all).unwrap();
            assert_eq!(answers.left(), 0, "{:?}", answers.asked());
            let asked = answers.asked().join("\n");
            assert!(asked.contains("replacing me@example.com?"), "{asked}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), table(shared));
            assert_eq!(config_file().path().exists(), !yes);
            let login = (Some("ci@example.com".into()), Some("tok-1".into()));
            assert_eq!(credentials(), login);
            // A plain run keeps both, asking nothing.
            let again = Answers::new(&[]);
            configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
            assert!(again.asked().is_empty(), "{:?}", again.asked());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), table(shared));
            assert_eq!(credentials(), login);
            keyring()
                .clear(&token_entry(&site(), Some("ci@example.com")))
                .unwrap();
        }
    }

    /// The variables are for the one run: using them writes nothing,
    /// and `config` saves what is typed, not what they hold.
    #[test]
    #[serial_test::serial]
    fn a_login_from_the_environment_is_never_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        let _given = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com"), ("JIRA_TOKEN", "given")]);
        let given = (Some("ci@example.com".into()), Some("given".into()));
        let kept = |who| keyring().lookup(&token_entry(&site(), Some(who))).unwrap();
        assert_eq!(credentials(), given);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        assert_eq!(kept("ci@example.com"), None);
        let answers = Answers::new(&["me@example.com", "typed"]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(kept("me@example.com").as_deref(), Some("typed"));
        assert_eq!(kept("ci@example.com"), None);
        let shared = std::fs::read_to_string(tmp.path().join("sandogasa/config.toml")).unwrap();
        assert!(!shared.contains("ci@example.com"), "{shared}");
        assert_eq!(credentials(), given);
        keyring()
            .clear(&token_entry(&site(), Some("me@example.com")))
            .unwrap();
    }

    /// `/etc`'s token is not sent with the email in the user's file.
    #[test]
    #[serial_test::serial]
    fn a_token_from_etc_goes_only_with_the_email_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), sandogasa_cbs::rhel_jira::SITE);
        let etc = tmp.path().join("etc");
        let _etc = EnvGuard::new(&[("SANDOGASA_ETC", &etc.display().to_string())]);
        let write = |root: &std::path::Path, text: &str| {
            std::fs::create_dir_all(root.join(TOOL)).unwrap();
            std::fs::write(root.join(TOOL).join("config.toml"), text).unwrap();
        };
        write(
            &etc,
            "[jira]\nemail = \"svc@example.com\"\naccess_token = \"theirs\"\n",
        );
        assert_eq!(
            credentials(),
            (Some("svc@example.com".into()), Some("theirs".into()))
        );
        write(tmp.path(), "[jira]\nemail = \"other@example.com\"\n");
        assert_eq!(credentials(), (Some("other@example.com".into()), None));
        assert_eq!(
            login().unused,
            [Unused::FileToken {
                saved: "svc@example.com".into(),
                used: "other@example.com".into(),
                from_env: false,
            }]
        );
        // The user's own token, saved before the email was kept beside
        // it, is of the shared account, and `/etc`'s email is not its.
        std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
        std::fs::write(
            tmp.path().join("sandogasa/config.toml"),
            "[jira.\"redhat.atlassian.net\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        write(tmp.path(), "[jira]\naccess_token = \"mine\"\n");
        assert_eq!(credentials(), (Some("svc@example.com".into()), None));
        let _me = EnvGuard::new(&[("JIRA_EMAIL", "me@example.com")]);
        assert_eq!(
            credentials(),
            (Some("me@example.com".into()), Some("mine".into()))
        );
    }

    /// What the warning about `/etc`'s token says to run gives the
    /// person's own login, not `/etc`'s.
    #[test]
    #[serial_test::serial]
    fn config_over_a_login_in_etc_is_the_one_used() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        let etc = tmp.path().join("etc");
        let _etc = EnvGuard::new(&[("SANDOGASA_ETC", &etc.display().to_string())]);
        std::fs::create_dir_all(etc.join(TOOL)).unwrap();
        std::fs::write(
            etc.join(TOOL).join("config.toml"),
            "[jira]\nemail = \"svc@example.com\"\naccess_token = \"theirs\"\n",
        )
        .unwrap();
        let answers = Answers::new(&["me@example.com", "typed"]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(
            credentials(),
            (Some("me@example.com".into()), Some("typed".into()))
        );
        keyring()
            .clear(&token_entry(&site(), Some("me@example.com")))
            .unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn config_that_gets_no_token_saves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        // The input ends where the token is asked for.
        let _answers = Answers::new(&["nobody@example.com"]);
        let err = configure(&sandogasa_cli::ConfigArgs::default()).unwrap_err();
        assert!(err.to_string().contains("Jira API token"), "{err}");
        assert!(!tmp.path().join("sandogasa/config.toml").exists());
        assert!(!config_file().path().exists());
        assert_eq!(credentials(), (None, None));
    }

    #[test]
    #[serial_test::serial]
    fn a_refused_login_and_one_jira_takes_are_told_apart() {
        use sandogasa_cli::credential::KeyVerdict;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let runtime = sandogasa_cli::runtime::runtime().unwrap();
        // A site that is not an Atlassian Cloud one cannot be asked.
        let server = runtime.block_on(MockServer::start());
        let said = verdict(&server.uri(), "me@example.com", "tok");
        assert!(
            matches!(&said, KeyVerdict::Unknown(why) if why.starts_with("could not be checked"))
        );
        // A token alone is a bearer against the site itself.
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path("/rest/api/2/myself"))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"displayName": "Me", "emailAddress": "me@example.com"}),
                ))
                .mount(&server)
                .await;
        });
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), &server.uri());
        let _token = EnvGuard::new(&[("JIRA_TOKEN", "bearer")]);
        let client = client(&credentials()).unwrap();
        let me = runtime.block_on(client.myself()).unwrap();
        assert_eq!(me.display_name, "Me");
    }
}
