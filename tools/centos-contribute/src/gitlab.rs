// SPDX-License-Identifier: Apache-2.0 OR MIT

//! GitLab, for the one thing this tool writes there: a request in the
//! Proposed Updates SIG's tracker ([`crate::propose`]).
//!
//! Everything else is read anonymously, so the token is looked for only
//! by a run that files, and `config` asks for it without requiring it.
//! It is the one the sandogasa tools share: the keyring entry for the
//! GitLab instance, where `cpu-sig-tracker config` and `cbspkg config`
//! keep theirs. Without a keyring it is kept in this tool's own config
//! file, as `[gitlab] access_token`.

use sandogasa_config::identity;
use sandogasa_config::secret::{self, ConfigSecret, SecretRef};
use serde::Deserialize;

use crate::jira::{TOOL, config_file, keyring};
use crate::stream::gitlab_base;

/// The keyring label of the GitLab token, shared with the other tools.
const TOKEN_LABEL: &str = "sandogasa: GitLab token";

/// The environment variable that gives the token for one run.
const TOKEN_VAR: &str = "GITLAB_TOKEN";

/// The tool's config file, as far as the token is concerned.
#[derive(Debug, Default, Deserialize)]
struct Config {
    gitlab: Option<GitlabConfig>,
}

/// The `[gitlab]` table: the token, where there is no keyring to keep
/// it in.
#[derive(Debug, Default, Deserialize)]
struct GitlabConfig {
    #[serde(default)]
    access_token: String,
}

/// The GitLab instance's host, as `config --token` names it.
pub fn host() -> String {
    identity::host_of(&gitlab_base())
}

/// The command that sets the token up, as messages name it.
pub fn set_up() -> String {
    format!("{TOOL} config --token {}", host())
}

/// The token to file with: `GITLAB_TOKEN`, else the keyring's, else the
/// config file's.
pub fn token() -> Option<String> {
    let own = config_file()
        .load::<Config>()
        .ok()
        .and_then(|c| c.gitlab)
        .map(|g| g.access_token);
    secret::resolve(keyring(), Some(TOKEN_VAR), &entry(), own.as_deref())
}

/// The token [`token`] answers, as a message names it: by where it is
/// from, which is where it is replaced.
pub fn named() -> &'static str {
    match from_env() {
        true => "the GitLab token in GITLAB_TOKEN",
        false => "the saved GitLab token",
    }
}

/// What to do about a token GitLab does not take, as a sentence without
/// its period. `config` does not replace one from the environment,
/// which comes first.
pub fn replace() -> String {
    match from_env() {
        true => format!(
            "Set {TOKEN_VAR} to a token GitLab takes, or unset it to use the one `{}` keeps",
            set_up()
        ),
        false => format!("Replace it with `{}`", set_up()),
    }
}

/// `config`'s GitLab part: ask for the token, check it with GitLab, and
/// keep it where the sandogasa tools share it. Enter leaves it out, as
/// only `propose-update` needs one.
pub fn configure(args: &sandogasa_cli::ConfigArgs) -> Result<(), Box<dyn std::error::Error>> {
    let base = gitlab_base();
    let cf = config_file();
    let token =
        ConfigSecret::new(TOOL, "gitlab", "access_token", "GitLab token", entry()).optional();
    let review = args.review_secret(&host());
    let (saved, before) = token.saved(&cf, keyring(), review, &args.reenable())?;
    let hint = format!(
        "  propose-update files its request in the Proposed Updates SIG's tracker with\n  \
         a GitLab token. Nothing else here needs one: Enter leaves it out.\n{}",
        sandogasa_config::credentials::token_help(TOKEN_LABEL, TOOL, &base).trim_end()
    );
    let entered = sandogasa_config::ask(
        &sandogasa_config::Setting::new("GitLab", "token")
            .sensitive()
            .optional()
            .hint(&hint),
        &saved,
        review,
    )?;
    let checked =
        sandogasa_cli::credential::validated_key_blocking("GitLab", "token", entered, |t| {
            sandogasa_gitlab::token_verdict(&base, t)
        });
    token.save(&cf, keyring(), checked.key, &before)?;
    if cf.path().exists() {
        eprintln!("{}", sandogasa_config::saved_line(cf.path()));
    }
    Ok(())
}

/// Whether the token in use is the environment's: set and not empty,
/// as [`secret::resolve`] reads it.
fn from_env() -> bool {
    std::env::var(TOKEN_VAR).is_ok_and(|token| !token.is_empty())
}

/// The token's keyring entry, for the GitLab instance in use: the same
/// one every sandogasa tool reads for that host.
fn entry() -> SecretRef {
    SecretRef::for_url(&gitlab_base(), TOKEN_LABEL)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use sandogasa_config::test_support::{Answers, EnvGuard};

    /// Forget the token the tests' keyring holds for the GitLab at
    /// `base`: the keyring is one for the whole test binary, and an
    /// entry is named by host and port, which a later test's server may
    /// be given again.
    pub fn forget_token(base: &str) {
        keyring()
            .clear(&SecretRef::for_url(base, TOKEN_LABEL))
            .unwrap();
    }

    /// Config under `home`, GitLab at `base`, and no token leaking in
    /// from the developer's own environment.
    fn env(home: &std::path::Path, base: &str) -> EnvGuard {
        let home = home.display().to_string();
        forget_token(base);
        EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &home),
            ("CENTOS_CONTRIBUTE_GITLAB_BASE", base),
        ])
        .unset(&["GITLAB_TOKEN"])
    }

    #[test]
    #[serial_test::serial]
    fn a_token_gitlab_does_not_take_is_replaced_where_it_is_from() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "https://gitlab.example");
        let config = "`centos-contribute config --token gitlab.example`";
        assert_eq!(named(), "the saved GitLab token");
        assert_eq!(replace(), format!("Replace it with {config}"));
        // An empty variable gives no token, so the saved one is in use.
        let _empty = EnvGuard::new(&[("GITLAB_TOKEN", "")]);
        assert_eq!(named(), "the saved GitLab token");
        let _set = EnvGuard::new(&[("GITLAB_TOKEN", "glpat-1")]);
        assert_eq!(named(), "the GitLab token in GITLAB_TOKEN");
        assert_eq!(
            replace(),
            format!(
                "Set GITLAB_TOKEN to a token GitLab takes, or unset it to use the one {config} \
                 keeps"
            )
        );
    }

    #[test]
    #[serial_test::serial]
    fn the_token_is_the_envs_the_keyrings_or_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "https://gitlab.example");
        assert_eq!(host(), "gitlab.example");
        assert_eq!(set_up(), "centos-contribute config --token gitlab.example");
        assert_eq!(token(), None);
        // The file's, where there is no keyring entry.
        std::fs::create_dir_all(tmp.path().join(TOOL)).unwrap();
        std::fs::write(
            tmp.path().join(TOOL).join("config.toml"),
            "[gitlab]\naccess_token = \"in-file\"\n",
        )
        .unwrap();
        assert_eq!(token().as_deref(), Some("in-file"));
        // The keyring's entry, shared with the other tools, comes first.
        keyring().store(&entry(), "in-keyring").unwrap();
        assert_eq!(token().as_deref(), Some("in-keyring"));
        // The environment wins over both; an empty variable is unset.
        {
            let _var = EnvGuard::new(&[("GITLAB_TOKEN", "from-env")]);
            assert_eq!(token().as_deref(), Some("from-env"));
        }
        let _empty = EnvGuard::new(&[("GITLAB_TOKEN", "")]);
        assert_eq!(token().as_deref(), Some("in-keyring"));
        forget_token("https://gitlab.example");
    }

    /// `config` keeps the token in the keyring entry the tools share; a
    /// GitLab that cannot be asked leaves it as entered, and a second
    /// run asks nothing.
    #[test]
    #[serial_test::serial]
    fn config_keeps_the_token_in_the_shared_keyring_entry() {
        let tmp = tempfile::tempdir().unwrap();
        // Nothing listens there: the check cannot be made.
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        let answers = Answers::new(&["glpat-1"]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.left(), 0);
        assert_eq!(token().as_deref(), Some("glpat-1"));
        // Nothing is left for the tool's own file to hold.
        assert!(!config_file().path().exists());
        let again = Answers::new(&[]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert!(again.asked().is_empty(), "{:?}", again.asked());
        forget_token("http://127.0.0.1:1");
    }

    #[test]
    #[serial_test::serial]
    fn config_takes_enter_for_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path(), "http://127.0.0.1:1");
        let answers = Answers::new(&[""]);
        configure(&sandogasa_cli::ConfigArgs::default()).unwrap();
        assert_eq!(answers.asked().len(), 1);
        assert_eq!(token(), None);
        assert!(!config_file().path().exists());
    }
}
