// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Config file (`~/.config/cbspkg/config.toml`), the GitLab instance
//! the SIGs' repos are on, and the Jira login the RHEL comments of
//! `promote` post with.

use sandogasa_config::secret::{ConfigSecret, SecretError, SecretRef, SecretStore};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    pub gitlab: Option<GitlabConfig>,
    /// Per package: what `build`, `promote` and `add-pkg` do without
    /// `--variant` or `--rhel` (`[packages.perf]`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub packages: std::collections::BTreeMap<String, PackageConfig>,
    /// Per SIG, by its CBS name: overrides of the SIG's conventions
    /// (`[sigs.hyperscale]`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sigs: std::collections::BTreeMap<String, SigConfig>,
}

/// A package's Hyperscale variants, as `--variant` and `--rhel` give
/// them: perf's `variants = ["main"]`, `rhel = ["facebook"]`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rhel: Vec<String>,
}

/// A SIG's conventions where its own choice differs from cbspkg's
/// default: `merge_method = "rebase_merge"`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigConfig {
    /// How merge requests into the SIG's repos land: `ff`, `merge` or
    /// `rebase_merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_method: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GitlabConfig {
    /// Empty when the token is in the keyring (#79).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access_token: String,
}

pub fn config_file() -> sandogasa_config::ConfigFile {
    sandogasa_config::ConfigFile::for_tool("cbspkg")
}

pub fn load() -> Result<Config, Box<dyn std::error::Error>> {
    config_file().load()
}

/// The config, or the defaults when there is no config file; a file
/// that does not parse is an error.
pub fn load_or_default() -> Result<Config, Box<dyn std::error::Error>> {
    match config_file().read_merged()? {
        Some(table) => Ok(toml::Value::Table(table).try_into()?),
        None => Ok(Config::default()),
    }
}

pub fn config_path() -> std::path::PathBuf {
    config_file().path().to_path_buf()
}

/// The merge method `sig`'s repos should have: the config's
/// `[sigs.<name>] merge_method`, else the SIG's own
/// ([`sandogasa_cbs::Sig::wanted_merge_method`]); `None` leaves a repo's
/// as it is. A value GitLab does not know is an error naming the
/// choices and the files it can come from.
pub fn merge_method(config: &Config, sig: sandogasa_cbs::Sig) -> Result<Option<String>, String> {
    let configured = config
        .sigs
        .get(sig.name())
        .and_then(|s| s.merge_method.as_deref());
    sig.wanted_merge_method(configured)
        .map_err(|e| format!("{e} (in {})", config_file().describe_sources()))
}

/// The GitLab instance: gitlab.com, or `CBSPKG_GITLAB_BASE` (for
/// testing against a local server).
pub fn gitlab_base() -> String {
    std::env::var("CBSPKG_GITLAB_BASE").unwrap_or_else(|_| "https://gitlab.com".to_string())
}

/// The CBS hub: the `cbs` koji profile's `server`, or
/// `CBSPKG_CBS_HUB` (for testing against a local server); `None` when
/// neither is set.
pub fn cbs_hub() -> Option<String> {
    std::env::var("CBSPKG_CBS_HUB")
        .ok()
        .or_else(|| sandogasa_kojihub::config::hub_url("cbs"))
}

sandogasa_config::keyring_fn!();

/// The GitLab token's keyring entry, for the GitLab instance in use:
/// the same one every sandogasa tool reads for that host.
pub fn gitlab_secret() -> SecretRef {
    SecretRef::for_url(&gitlab_base(), "sandogasa: GitLab token")
}

/// The GitLab token as the config file keeps it, for `config`: in the
/// keyring when there is one, else as `[gitlab] access_token`.
pub fn gitlab_token_secret() -> ConfigSecret<'static> {
    ConfigSecret::new(
        "cbspkg",
        "gitlab",
        "access_token",
        "GitLab token",
        gitlab_secret(),
    )
}

/// The GitLab token: `GITLAB_TOKEN`, else the keyring's, else the
/// config file's.
pub fn gitlab_token() -> Option<String> {
    let file = load().ok().and_then(|c| c.gitlab.map(|g| g.access_token));
    sandogasa_config::secret::resolve(
        keyring(),
        Some("GITLAB_TOKEN"),
        &gitlab_secret(),
        file.as_deref(),
    )
}

/// [`gitlab_token`], checked with GitLab before a run that comments on a
/// tracking issue spends time building, so a token GitLab rejects
/// (expired or revoked) is found then rather than once the build is
/// done. At a terminal a rejected token can be replaced: the new one is
/// saved as `config` saves it, unless the token came from
/// `GITLAB_TOKEN`, which would still win next time, so then it is used
/// for this run only. A rejected token that is kept, and one GitLab
/// could not be asked about, are returned as they are, with a warning.
pub fn checked_gitlab_token() -> Option<String> {
    let base = gitlab_base();
    let from_env = std::env::var("GITLAB_TOKEN").is_ok_and(|v| !v.is_empty());
    let (token, save) = checked_token_with(gitlab_token(), &|token| {
        sandogasa_cli::credential::validated_key_blocking("GitLab", "token", token, |t| {
            sandogasa_gitlab::token_verdict(&base, t)
        })
    });
    if save && let Some(new) = &token {
        if from_env {
            eprintln!(
                "Using the new GitLab token for this run; GITLAB_TOKEN still holds the rejected one."
            );
        } else if let Err(e) = save_gitlab_token(new) {
            eprintln!("warning: could not save the new GitLab token ({e}); using it for this run");
        }
    }
    token
}

/// The RHEL Jira site: `sandogasa_cbs::rhel_jira::SITE`, or
/// `CBSPKG_JIRA_BASE` (for testing against a local server).
pub fn jira_site() -> String {
    std::env::var("CBSPKG_JIRA_BASE").unwrap_or_else(|_| sandogasa_cbs::rhel_jira::SITE.to_string())
}

/// What sets up the Jira login cbspkg posts with: the one the sandogasa
/// tools share, which `cpu-sig-tracker config` asks for.
pub const JIRA_SET_UP: &str = "cpu-sig-tracker config";

/// The Jira email and token to post with, from [`jira_login`]. A token
/// it found and left unused is warned about.
pub fn jira_credentials() -> (Option<String>, Option<String>) {
    let login = jira_login();
    let site = jira_site();
    if !login.unused.is_empty() {
        for warning in login.warnings(&site, jira_set_up(keyring(), &site)) {
            eprintln!("warning: {warning}");
        }
    }
    (login.email, login.token)
}

/// [`JIRA_SET_UP`], where it gives cbspkg a login: without a keyring it
/// saves the token in `cpu-sig-tracker`'s own file, which cbspkg does
/// not read.
pub fn jira_set_up(store: &dyn SecretStore, site: &str) -> Option<&'static str> {
    let entry = sandogasa_config::jira_login::token_entry(site, None);
    let none = matches!(store.lookup(&entry), Err(SecretError::Unavailable(_)));
    (!none).then_some(JIRA_SET_UP)
}

/// The Jira login. The email is `JIRA_EMAIL`, else the one the
/// sandogasa tools share for the site (#259). The token is `JIRA_TOKEN`,
/// else the keyring's for that email. cbspkg keeps neither in a file of
/// its own: a token `cpu-sig-tracker` keeps in its file, without a
/// keyring, is given through `JIRA_TOKEN`, with its account's email in
/// `JIRA_EMAIL`.
///
/// Red Hat's Jira, on Atlassian Cloud, takes a token only with the
/// email of its account, so there `JIRA_TOKEN` counts only beside
/// `JIRA_EMAIL`, and without an email there is no token
/// ([`sandogasa_config::jira_login::cloud`], #478); a token left unused
/// is in the login's `unused`. A self-hosted Jira takes a personal
/// access token alone: `JIRA_TOKEN`, or with no email the keyring's
/// entry for no account.
fn jira_login() -> sandogasa_config::jira_login::Login {
    use sandogasa_config::jira_login::{FromEnv, Login, cloud, on_cloud};
    let site = jira_site();
    let env = FromEnv::read();
    let shared = sandogasa_config::identity::lookup(
        &sandogasa_config::identity::JIRA_EMAIL,
        &sandogasa_config::identity::host_of(&site),
    );
    if on_cloud(&site) {
        return cloud(keyring(), &site, &env, shared.as_deref(), None);
    }
    let email = env.email().map(str::to_string).or(shared);
    let mut entry = SecretRef::for_url(&site, "sandogasa: Jira API token");
    if let Some(e) = &email {
        entry = entry.account(e);
    }
    let token = sandogasa_config::secret::resolve(keyring(), Some("JIRA_TOKEN"), &entry, None);
    Login::new(email, token)
}

/// [`checked_gitlab_token`]'s check of `token` through `validate`
/// ([`sandogasa_cli::credential::validated_key_blocking`] in a real
/// run, which offers at a terminal to replace a refused one): the token
/// to use, and whether to save it, which is only for a replacement
/// GitLab took. A replacement refused too is not kept over the stored
/// token.
fn checked_token_with(
    token: Option<String>,
    validate: &dyn Fn(String) -> sandogasa_cli::credential::Checked,
) -> (Option<String>, bool) {
    let Some(token) = token else {
        return (None, false);
    };
    let checked = validate(token.clone());
    match (checked.key == token, checked.accepted) {
        (false, true) => (Some(checked.key), true),
        (false, false) => {
            eprintln!("warning: the new GitLab token was refused too; not saving it.");
            (Some(token), false)
        }
        (true, _) => (Some(token), false),
    }
}

/// Save a replaced GitLab token where `config` would: the keyring, or
/// the config file without one.
fn save_gitlab_token(token: &str) -> Result<(), Box<dyn std::error::Error>> {
    let secret = gitlab_token_secret();
    let cf = config_file();
    let (_, before) = secret.saved(&cf, keyring(), false, &sandogasa_config::secret::never)?;
    secret.save(&cf, keyring(), token.to_string(), &before)?;
    eprintln!("{}", sandogasa_config::saved_line(cf.path()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::EnvGuard;

    /// The env pointing the config and GitLab at a temp dir and `base`.
    fn env(dir: &std::path::Path, base: &str) -> EnvGuard {
        let config = dir.display().to_string();
        EnvGuard::new(&[("XDG_CONFIG_HOME", &config), ("CBSPKG_GITLAB_BASE", base)])
            .unset(&["GITLAB_TOKEN"])
    }

    #[test]
    #[serial_test::serial]
    fn the_config_is_saved_read_and_trimmed_in_the_users_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        assert_eq!(config_path(), tmp.path().join("cbspkg/config.toml"));
        // No file yet: an error saying how to make one.
        let err = config_file().load_user::<Config>().unwrap_err().to_string();
        assert!(err.contains("Run 'config'"), "{err}");
        config_file()
            .save(&Config {
                gitlab: Some(GitlabConfig {
                    access_token: "in-file".into(),
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(load().unwrap().gitlab.unwrap().access_token, "in-file");
        assert_eq!(gitlab_token().as_deref(), Some("in-file"));
        // Nothing left once the token goes: the file is removed.
        assert!(config_file().remove("gitlab", "access_token").unwrap());
        assert!(!config_path().exists());
    }

    #[test]
    #[serial_test::serial]
    fn the_jira_login_is_the_shared_one_or_the_envs() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().display().to_string();
        let _env = EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &config),
            ("CBSPKG_JIRA_BASE", "https://jira.example"),
        ])
        .unset(&["JIRA_TOKEN", "JIRA_EMAIL"]);
        assert_eq!(jira_site(), "https://jira.example");
        assert_eq!(jira_credentials(), (None, None));
        // The email the sandogasa tools share for the site, with the
        // keyring's token for that account.
        std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
        std::fs::write(
            tmp.path().join("sandogasa/config.toml"),
            "[jira.\"jira.example\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        let entry = SecretRef::for_url("https://jira.example", "sandogasa: Jira API token")
            .account("me@example.com");
        keyring().store(&entry, "in-keyring").unwrap();
        assert_eq!(
            jira_credentials(),
            (Some("me@example.com".into()), Some("in-keyring".into()))
        );
        // Each of the environment's on its own: a token alone keeps the
        // shared email, and an empty one counts as none.
        {
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "in-env")]);
            assert_eq!(
                jira_credentials(),
                (Some("me@example.com".into()), Some("in-env".into()))
            );
        }
        {
            let _empty = EnvGuard::new(&[("JIRA_TOKEN", "")]);
            assert_eq!(jira_credentials().1.as_deref(), Some("in-keyring"));
        }
        let _both = EnvGuard::new(&[("JIRA_TOKEN", "in-env"), ("JIRA_EMAIL", "ci@example.com")]);
        assert_eq!(
            jira_credentials(),
            (Some("ci@example.com".into()), Some("in-env".into()))
        );
        keyring().clear(&entry).unwrap();
        // No email at all: the keyring's entry for no account.
        drop(_both);
        std::fs::remove_file(tmp.path().join("sandogasa/config.toml")).unwrap();
        let bare = SecretRef::for_url("https://jira.example", "sandogasa: Jira API token");
        keyring().store(&bare, "pat").unwrap();
        assert_eq!(jira_credentials(), (None, Some("pat".into())));
        keyring().clear(&bare).unwrap();
    }

    /// `cpu-sig-tracker config` is suggested where cbspkg can read what
    /// it saves: a keyring (#487).
    #[test]
    fn the_command_that_saves_a_login_is_named_where_there_is_a_keyring() {
        use sandogasa_config::secret::{MemoryStore, NoKeyring};
        let site = sandogasa_cbs::rhel_jira::SITE;
        assert_eq!(
            jira_set_up(&MemoryStore::default(), site),
            Some(JIRA_SET_UP)
        );
        assert_eq!(jira_set_up(&NoKeyring, site), None);
    }

    /// Red Hat's Jira takes a token only with the email of its account,
    /// so `JIRA_TOKEN` alone, which may be another Jira's, is not sent
    /// under the email the tools share (#478).
    #[test]
    #[serial_test::serial]
    fn on_red_hats_jira_a_token_alone_is_left_unused() {
        use sandogasa_config::jira_login::{Unused, token_entry};
        let cloud = sandogasa_cbs::rhel_jira::SITE;
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().display().to_string();
        let _env = EnvGuard::new(&[("XDG_CONFIG_HOME", &config)]).unset(&[
            "CBSPKG_JIRA_BASE",
            "JIRA_TOKEN",
            "JIRA_EMAIL",
        ]);
        assert_eq!(jira_site(), cloud);
        let entry = token_entry(cloud, Some("me@example.com"));
        keyring().clear(&token_entry(cloud, None)).unwrap();
        {
            // With no email anywhere there is no login at all.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "elsewhere")]);
            assert_eq!(jira_credentials(), (None, None));
            assert_eq!(jira_login().unused, [Unused::EnvToken]);
        }
        std::fs::create_dir_all(tmp.path().join("sandogasa")).unwrap();
        std::fs::write(
            tmp.path().join("sandogasa/config.toml"),
            "[jira.\"redhat.atlassian.net\"]\nemail = \"me@example.com\"\n",
        )
        .unwrap();
        keyring().store(&entry, "in-keyring").unwrap();
        let shared = (
            Some("me@example.com".to_string()),
            Some("in-keyring".to_string()),
        );
        assert_eq!(jira_credentials(), shared);
        {
            // The shared login is used, not the token of unknown origin.
            let _token = EnvGuard::new(&[("JIRA_TOKEN", "elsewhere")]);
            assert_eq!(jira_credentials(), shared);
            assert_eq!(jira_login().unused, [Unused::EnvToken]);
            // Beside JIRA_EMAIL it is that account's, and used.
            let _email = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
            assert_eq!(
                jira_credentials(),
                (Some("ci@example.com".into()), Some("elsewhere".into()))
            );
            assert!(jira_login().unused.is_empty());
        }
        {
            // JIRA_EMAIL alone: only that account's own entry counts.
            let _email = EnvGuard::new(&[("JIRA_EMAIL", "ci@example.com")]);
            assert_eq!(jira_credentials(), (Some("ci@example.com".into()), None));
        }
        // With no email the keyring is not asked: for the site alone it
        // would answer with the account's token, sent as a bearer.
        std::fs::remove_file(tmp.path().join("sandogasa/config.toml")).unwrap();
        assert_eq!(jira_credentials(), (None, None));
        keyring().clear(&entry).unwrap();
    }

    #[test]
    fn only_a_replacement_gitlab_took_is_saved() {
        use sandogasa_cli::credential::Checked;
        let unasked = |_: String| -> Checked { panic!("no token to check") };
        assert_eq!(checked_token_with(None, &unasked), (None, false));
        // Taken, or refused and kept, or not judged: used as it is.
        for accepted in [true, false] {
            let kept = move |key: String| Checked { key, accepted };
            assert_eq!(
                checked_token_with(Some("old".into()), &kept),
                (Some("old".into()), false)
            );
        }
        // Replaced with one GitLab took: used, and saved.
        let replaced = |_: String| Checked {
            key: "new".into(),
            accepted: true,
        };
        assert_eq!(
            checked_token_with(Some("old".into()), &replaced),
            (Some("new".into()), true)
        );
        // Replaced with one refused too: the stored token stays.
        let mistyped = |_: String| Checked {
            key: "typo".into(),
            accepted: false,
        };
        assert_eq!(
            checked_token_with(Some("old".into()), &mistyped),
            (Some("old".into()), false)
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_replaced_token_is_saved_where_config_saves_it() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:3");
        save_gitlab_token("glpat-new").unwrap();
        assert_eq!(gitlab_token().as_deref(), Some("glpat-new"));
        keyring().clear(&gitlab_secret()).ok();
    }

    #[test]
    #[serial_test::serial]
    fn the_gitlab_token_comes_from_the_env_then_the_keyring_then_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:2");
        assert_eq!(gitlab_base(), "http://127.0.0.1:2");
        assert_eq!(gitlab_secret().service(), "127.0.0.1:2");
        assert_eq!(gitlab_token(), None);
        config_file()
            .save(&Config {
                gitlab: Some(GitlabConfig {
                    access_token: "in-file".into(),
                }),
                ..Default::default()
            })
            .unwrap();
        keyring().store(&gitlab_secret(), "in-keyring").unwrap();
        assert_eq!(gitlab_token().as_deref(), Some("in-keyring"));
        let _token = EnvGuard::new(&[("GITLAB_TOKEN", "in-env")]);
        assert_eq!(gitlab_token().as_deref(), Some("in-env"));
        keyring().clear(&gitlab_secret()).unwrap();
    }

    #[test]
    fn a_sigs_merge_method_is_its_own_unless_the_config_sets_one() {
        use sandogasa_cbs::Sig;
        let mut config: Config =
            toml::from_str("[sigs.proposed_updates]\nmerge_method = \"rebase_merge\"\n").unwrap();
        assert_eq!(
            merge_method(&config, Sig::Hyperscale).unwrap().as_deref(),
            Some("ff")
        );
        assert_eq!(
            merge_method(&config, Sig::ProposedUpdates)
                .unwrap()
                .as_deref(),
            Some("rebase_merge")
        );
        config.sigs.clear();
        assert_eq!(
            merge_method(&config, Sig::ProposedUpdates)
                .unwrap()
                .as_deref(),
            Some("ff")
        );
        config.sigs.insert(
            "hyperscale".into(),
            SigConfig {
                merge_method: Some("squash".into()),
            },
        );
        let err = merge_method(&config, Sig::Hyperscale).unwrap_err();
        assert!(
            err.contains("[sigs.hyperscale] merge_method = \"squash\""),
            "{err}"
        );
        assert!(err.contains("ff, merge, rebase_merge"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn gitlab_com_is_the_default_instance() {
        let _env = EnvGuard::new(&[]).unset(&["CBSPKG_GITLAB_BASE"]);
        assert_eq!(gitlab_base(), "https://gitlab.com");
    }

    /// perf's defaults, as the README gives them.
    #[test]
    fn a_package_table_sets_its_variants() {
        let c: Config =
            toml::from_str("[packages.perf]\nvariants = [\"main\"]\nrhel = [\"facebook\"]\n")
                .unwrap();
        assert_eq!(
            c.packages["perf"],
            PackageConfig {
                variants: vec!["main".into()],
                rhel: vec!["facebook".into()],
            }
        );
        let none: Config = toml::from_str("").unwrap();
        assert!(none.packages.is_empty());
        // A misspelt key is an error, not a table quietly ignored.
        assert!(toml::from_str::<Config>("[packages.perf]\nvariant = [\"main\"]\n").is_err());
    }
}
