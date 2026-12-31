// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The login a tool sends to a Jira on Atlassian Cloud, as Red Hat's
//! is: which email and API token, of those it finds.
//!
//! Such a site takes a token only with the email of the account it
//! belongs to. Paired with another account's email the login is refused
//! (401), which reads as a token that has expired, and a token made for
//! another Jira would be sent to this one. So [`cloud`] counts a token
//! only where its account is known:
//!
//! - `JIRA_TOKEN` only beside `JIRA_EMAIL`;
//! - the keyring's only from the entry of the email in use
//!   ([`token_entry`]);
//! - the config file's only for the email saved with it
//!   ([`FileToken`]).
//!
//! A token found and not used is in [`Login::unused`], for the tool to
//! warn about ([`Login::warnings`]): the run goes on with the login
//! that is left, or anonymously. Nothing here writes: `JIRA_EMAIL` and
//! `JIRA_TOKEN` are for the one run, and only a tool's `config` saves a
//! login.
//!
//! A self-hosted Jira takes a personal access token alone, so the rule
//! is for Cloud sites ([`on_cloud`]), and each tool keeps its own way
//! of reading a login for any other.

use crate::secret::{OFF, SecretRef, SecretStore};
use crate::{ConfigFile, identity};

/// The keyring label of a Jira token, the same for every tool
/// ([`crate::secret::USERS`]).
const TOKEN_LABEL: &str = "sandogasa: Jira API token";

/// `JIRA_EMAIL` and `JIRA_TOKEN`, each when it is set to something.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FromEnv {
    email: Option<String>,
    token: Option<String>,
}

/// The token in a tool's config file, `[jira] access_token`, with the
/// email of its account: the `[jira] email` in the same file, else the
/// one the sandogasa tools share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileToken {
    email: Option<String>,
    token: String,
}

/// The login to use, and the tokens found that are not part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Login {
    /// The account's email.
    pub email: Option<String>,
    /// Its token. `None` is no login: the site is read anonymously.
    pub token: Option<String>,
    /// The tokens left unused, in the order they were looked at.
    pub unused: Vec<Unused>,
}

/// A token that was found and is not sent, as its account is not known
/// to be the one logging in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unused {
    /// `JIRA_TOKEN`, set without `JIRA_EMAIL`.
    EnvToken,
    /// The config file's token, saved with the email `saved`, while the
    /// login is for `used`: the account `JIRA_EMAIL` names when
    /// `from_env`, else the one the tool has saved.
    FileToken {
        saved: String,
        used: String,
        from_env: bool,
    },
    /// The config file's token, with no email saved to go with it.
    FileTokenAlone,
}

impl FromEnv {
    /// What the environment holds.
    pub fn read() -> Self {
        let variable = |name: &str| std::env::var(name).ok();
        Self::new(variable("JIRA_EMAIL"), variable("JIRA_TOKEN"))
    }

    /// As if `JIRA_EMAIL` and `JIRA_TOKEN` held these. An empty one
    /// counts as unset, and so does an email of only spaces.
    pub fn new(email: Option<String>, token: Option<String>) -> Self {
        Self {
            email: trimmed(email.as_deref()).map(str::to_string),
            token: token.filter(|t| !t.is_empty()),
        }
    }

    /// `JIRA_EMAIL`, without the spaces around it.
    pub fn email(&self) -> Option<&str> {
        self.email.as_deref()
    }

    /// `JIRA_TOKEN`.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }
}

impl FileToken {
    /// `token`, saved with `email` when there is one.
    pub fn new(email: Option<&str>, token: &str) -> Self {
        Self {
            email: trimmed(email).map(str::to_string),
            token: token.to_string(),
        }
    }

    /// The token `file` holds for the Jira at `site`: the user's file's,
    /// else `/etc`'s. The email is the one in that same file, never the
    /// other's, which can be another account's: a tool's settings are
    /// the two files merged ([`ConfigFile::load`]). A file with a token
    /// alone is one `config` moved the email out of, to the shared file,
    /// so there it is the shared one. `None` when neither has a token, or
    /// one cannot be read.
    pub fn read(file: &ConfigFile, site: &str) -> Option<Self> {
        let shared = || identity::lookup(&identity::JIRA_EMAIL, &identity::host_of(site));
        let found = file
            .layers()
            .ok()?
            .iter()
            .filter_map(|layer| layer.get("jira")?.as_table())
            .find_map(|jira| {
                let text = |key: &str| jira.get(key).and_then(|v| v.as_str());
                Some(Self::new(text("email"), text("access_token")?))
            })?;
        Some(Self {
            email: found.email.or_else(shared),
            token: found.token,
        })
    }
}

impl Login {
    /// A login with nothing left unused: what a tool found for a Jira
    /// that is not on Atlassian Cloud.
    pub fn new(email: Option<String>, token: Option<String>) -> Self {
        Self {
            email,
            token,
            unused: Vec::new(),
        }
    }

    /// One warning for each token left unused, for the Jira at `site`:
    /// which one, why, and what makes it count. `set_up` is the command
    /// that saves a login the tool would use, when there is one.
    pub fn warnings(&self, site: &str, set_up: Option<&str>) -> Vec<String> {
        let host = identity::host_of(site);
        let rule = format!("{host} takes a token only with its account's email");
        self.unused
            .iter()
            .map(|unused| match unused {
                Unused::EnvToken => format!(
                    "JIRA_TOKEN is set without JIRA_EMAIL, so it is left unused: {rule}, and \
                     this one may be another Jira's. {}",
                    self.instead_of_the_variable(set_up)
                ),
                Unused::FileToken {
                    saved,
                    used,
                    from_env: true,
                } => format!(
                    "The config file's Jira token was saved for {saved}, and JIRA_EMAIL names \
                     {used}, so it is left unused: {rule}. Set JIRA_TOKEN to that account's \
                     token too, or unset JIRA_EMAIL."
                ),
                Unused::FileToken { saved, used, .. } => format!(
                    "The config file's Jira token was saved for {saved}, and the email saved \
                     for this login is {used}, so it is left unused: {rule}.{}",
                    set_up
                        .map(|c| format!(" Run `{c}` to save a token for {used}."))
                        .unwrap_or_default()
                ),
                Unused::FileTokenAlone => format!(
                    "The config file's Jira token has no email saved with it, so it is left \
                     unused: {rule}.{}",
                    set_up
                        .map(|c| format!(" Run `{c}` to save both."))
                        .unwrap_or_default()
                ),
            })
            .collect()
    }

    /// What is used instead of a `JIRA_TOKEN` left unused, and what to
    /// do about it: `set_up` changes nothing for a run that has a login.
    fn instead_of_the_variable(&self, set_up: Option<&str>) -> String {
        match (&self.email, &self.token, set_up) {
            (Some(email), Some(_), _) => format!(
                "The saved login for {email} is used. Set JIRA_EMAIL too to use JIRA_TOKEN, \
                 or unset it."
            ),
            (_, _, Some(set_up)) => format!("Set JIRA_EMAIL too, or run `{set_up}`."),
            (_, _, None) => "Set JIRA_EMAIL too.".to_string(),
        }
    }
}

/// Whether `site` is on Atlassian Cloud, as Red Hat's Jira is.
pub fn on_cloud(site: &str) -> bool {
    identity::host_of(site).ends_with(".atlassian.net")
}

/// The keyring entry of the token for the Jira at `site`: the one of
/// the Atlassian account `email`, or without one the site's alone,
/// where a self-hosted Jira's personal access token is kept.
pub fn token_entry(site: &str, email: Option<&str>) -> SecretRef {
    let entry = SecretRef::for_url(site, TOKEN_LABEL);
    match email {
        Some(email) => entry.account(email),
        None => entry,
    }
}

/// The login for the Atlassian Cloud Jira at `site`, where a token is
/// sent only with the email of its account:
///
/// - the email is `JIRA_EMAIL`, else `saved_email`: the one the tool
///   has saved, its own or the one the sandogasa tools share;
/// - `JIRA_TOKEN` counts only beside `JIRA_EMAIL`. Alone it may be
///   another Jira's, and a saved email does not make it this one's;
/// - the keyring (`store`) is asked only for that email's entry. Asked
///   for the site's alone, it answers with any account's;
/// - `file_token`, the config file's, counts only for the email it was
///   saved with ([`FileToken::read`]);
/// - with no email there is no token. Sent alone it would go out as a
///   bearer token, which such a site answers with 403.
///
/// An email is read without the spaces around it. `JIRA_EMAIL` naming
/// the saved email in another case is that account, and the saved
/// spelling is the one used: the keyring's entry is under it. A
/// `file_token` of [`OFF`] turns the keyring off for the tool, as it
/// does for [`crate::secret::resolve`].
pub fn cloud(
    store: &dyn SecretStore,
    site: &str,
    env: &FromEnv,
    saved_email: Option<&str>,
    file_token: Option<&FileToken>,
) -> Login {
    let (named, saved_email) = (env.email(), trimmed(saved_email));
    let off = file_token.is_some_and(|f| f.token == OFF);
    let file_token = file_token.filter(|f| !f.token.is_empty() && !off);
    let mut unused = Vec::new();
    if env.token.is_some() && named.is_none() {
        unused.push(Unused::EnvToken);
    }
    let email = match (named, saved_email) {
        (Some(named), Some(saved)) if named.eq_ignore_ascii_case(saved) => Some(saved),
        (named, saved) => named.or(saved),
    };
    let Some(email) = email.map(str::to_string) else {
        if file_token.is_some() {
            unused.push(Unused::FileTokenAlone);
        }
        return Login {
            email: None,
            token: None,
            unused,
        };
    };
    // Whether the variable is what makes the account another one.
    let from_env = named.is_some() && saved_email != Some(email.as_str());
    let token = match (named, env.token()) {
        (Some(_), Some(token)) => Some(token.to_string()),
        _ if off => None,
        _ => kept(store, site, &email)
            .or_else(|| from_file(file_token?, &email, from_env, &mut unused)),
    };
    Login {
        email: Some(email),
        token,
        unused,
    }
}

/// `email` without the spaces around it, when anything is left.
fn trimmed(email: Option<&str>) -> Option<&str> {
    email.map(str::trim).filter(|e| !e.is_empty())
}

/// The keyring's token for the account `email`. A keyring that cannot
/// be used is passed over.
fn kept(store: &dyn SecretStore, site: &str, email: &str) -> Option<String> {
    store.lookup(&token_entry(site, Some(email))).ok().flatten()
}

/// The config file's token when `email`, the one in use, is the one it
/// was saved with; otherwise it goes to `unused`. `from_env` is whether
/// `JIRA_EMAIL` gave `email`, and nothing saved did.
fn from_file(
    file: &FileToken,
    email: &str,
    from_env: bool,
    unused: &mut Vec<Unused>,
) -> Option<String> {
    match file.email.as_deref() {
        Some(saved) if saved.eq_ignore_ascii_case(email) => Some(file.token.clone()),
        Some(saved) => {
            unused.push(Unused::FileToken {
                saved: saved.to_string(),
                used: email.to_string(),
                from_env,
            });
            None
        }
        None => {
            unused.push(Unused::FileTokenAlone);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::{MemoryStore, NoKeyring};

    const SITE: &str = "https://redhat.atlassian.net";

    fn env(email: Option<&str>, token: Option<&str>) -> FromEnv {
        FromEnv::new(email.map(str::to_string), token.map(str::to_string))
    }

    /// [`super::cloud`], with a config file whose token is of the saved
    /// email's account.
    fn cloud(
        store: &dyn SecretStore,
        site: &str,
        env: &FromEnv,
        saved_email: Option<&str>,
        token: Option<&str>,
    ) -> Login {
        let file = token.map(|t| FileToken::new(saved_email, t));
        super::cloud(store, site, env, saved_email, file.as_ref())
    }

    fn login(email: Option<&str>, token: Option<&str>, unused: &[Unused]) -> Login {
        Login {
            email: email.map(str::to_string),
            token: token.map(str::to_string),
            unused: unused.to_vec(),
        }
    }

    #[test]
    fn a_site_is_on_cloud_by_its_host() {
        assert!(on_cloud("https://redhat.atlassian.net"));
        assert!(on_cloud("https://redhat.atlassian.net/"));
        assert!(!on_cloud("https://jira.example"));
        assert!(!on_cloud("http://127.0.0.1:8080"));
        // Not a host that merely ends the same way.
        assert!(!on_cloud("https://notatlassian.net"));
    }

    #[test]
    fn the_entry_is_the_sites_and_the_accounts_when_there_is_one() {
        let alone = token_entry(SITE, None);
        assert_eq!(alone.service(), "redhat.atlassian.net");
        assert_eq!(alone, SecretRef::for_url(SITE, TOKEN_LABEL));
        assert_eq!(
            token_entry(SITE, Some("me@example.com")),
            SecretRef::for_url(SITE, TOKEN_LABEL).account("me@example.com")
        );
    }

    /// Set together, the environment's two are the login, whatever is
    /// saved.
    #[test]
    fn the_environments_email_and_token_together_are_the_login() {
        let store = MemoryStore::default();
        store
            .store(&token_entry(SITE, Some("ci@example.com")), "kept")
            .unwrap();
        let both = env(Some("ci@example.com"), Some("given"));
        for (saved, file) in [
            (None, None),
            (Some("me@example.com"), Some("in-file")),
            (Some("me@example.com"), Some(OFF)),
        ] {
            assert_eq!(
                cloud(&store, SITE, &both, saved, file),
                login(Some("ci@example.com"), Some("given"), &[]),
                "{saved:?} {file:?}"
            );
        }
    }

    /// `JIRA_TOKEN` exported for another Jira must not reach this one
    /// under the email a tool has saved.
    #[test]
    fn a_token_from_the_environment_counts_only_beside_its_email() {
        let store = MemoryStore::default();
        let alone = env(None, Some("elsewhere"));
        // No email anywhere: no login at all.
        assert_eq!(
            cloud(&store, SITE, &alone, None, None),
            login(None, None, &[Unused::EnvToken])
        );
        // An email saved: its own login is used, and here it has none.
        assert_eq!(
            cloud(&store, SITE, &alone, Some("me@example.com"), None),
            login(Some("me@example.com"), None, &[Unused::EnvToken])
        );
        store
            .store(&token_entry(SITE, Some("me@example.com")), "kept")
            .unwrap();
        assert_eq!(
            cloud(
                &store,
                SITE,
                &alone,
                Some("me@example.com"),
                Some("in-file")
            ),
            login(Some("me@example.com"), Some("kept"), &[Unused::EnvToken])
        );
        // Without a keyring, the file's, which was saved for that email.
        assert_eq!(
            cloud(
                &NoKeyring,
                SITE,
                &alone,
                Some("me@example.com"),
                Some("in-file")
            ),
            login(Some("me@example.com"), Some("in-file"), &[Unused::EnvToken])
        );
    }

    /// The token a tool saved without a keyring must not go out under
    /// another account's email.
    #[test]
    fn the_files_token_counts_only_for_the_email_saved_with_it() {
        let store = MemoryStore::default();
        let none = env(None, None);
        assert_eq!(
            cloud(&store, SITE, &none, Some("me@example.com"), Some("in-file")),
            login(Some("me@example.com"), Some("in-file"), &[])
        );
        // The same account, written another way, is the saved one.
        let same = env(Some(" Me@Example.com"), None);
        let saved = Some("me@example.com ");
        assert_eq!(
            cloud(&store, SITE, &same, saved, Some("in-file")),
            login(Some("me@example.com"), Some("in-file"), &[])
        );
        // Another account: it has no token here.
        let other = env(Some("ci@example.com"), None);
        assert_eq!(
            cloud(
                &store,
                SITE,
                &other,
                Some("me@example.com"),
                Some("in-file")
            ),
            login(
                Some("ci@example.com"),
                None,
                &[Unused::FileToken {
                    saved: "me@example.com".to_string(),
                    used: "ci@example.com".to_string(),
                    from_env: true,
                }]
            )
        );
        // Unless the keyring has that account's own.
        store
            .store(&token_entry(SITE, Some("ci@example.com")), "kept")
            .unwrap();
        assert_eq!(
            cloud(
                &store,
                SITE,
                &other,
                Some("me@example.com"),
                Some("in-file")
            ),
            login(Some("ci@example.com"), Some("kept"), &[])
        );
        // A token saved with no email is nobody's.
        assert_eq!(
            cloud(&NoKeyring, SITE, &other, None, Some("in-file")),
            login(Some("ci@example.com"), None, &[Unused::FileTokenAlone])
        );
        assert_eq!(
            cloud(&store, SITE, &none, None, Some("in-file")),
            login(None, None, &[Unused::FileTokenAlone])
        );
        // Both of them at once.
        assert_eq!(
            cloud(
                &store,
                SITE,
                &env(None, Some("elsewhere")),
                None,
                Some("in-file")
            )
            .unused,
            [Unused::EnvToken, Unused::FileTokenAlone]
        );
    }

    /// The email in the file the token is in says whose it is, whatever
    /// the shared file or the other layer has (#487).
    #[test]
    fn a_files_token_goes_with_the_email_in_the_same_file() {
        let none = env(None, None);
        let file = FileToken::new(Some("svc@example.com "), "in-file");
        let found = |saved| super::cloud(&NoKeyring, SITE, &none, Some(saved), Some(&file));
        assert_eq!(
            found("svc@example.com"),
            login(Some("svc@example.com"), Some("in-file"), &[])
        );
        assert_eq!(
            found("me@example.com"),
            login(
                Some("me@example.com"),
                None,
                &[Unused::FileToken {
                    saved: "svc@example.com".to_string(),
                    used: "me@example.com".to_string(),
                    from_env: false,
                }]
            )
        );
        // `JIRA_EMAIL` naming the token's account is that account.
        assert_eq!(
            super::cloud(
                &NoKeyring,
                SITE,
                &env(Some("svc@example.com"), None),
                Some("me@example.com"),
                Some(&file)
            ),
            login(Some("svc@example.com"), Some("in-file"), &[])
        );
        // Naming the saved one, it is not what leaves the token out.
        let named = env(Some("me@example.com"), None);
        let found = super::cloud(
            &NoKeyring,
            SITE,
            &named,
            Some("me@example.com"),
            Some(&file),
        );
        assert!(
            matches!(
                &found.unused[..],
                [Unused::FileToken {
                    from_env: false,
                    ..
                }]
            ),
            "{found:?}"
        );
    }

    #[test]
    fn a_files_token_is_read_with_the_email_of_its_own_layer() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, etc) = (tmp.path().join("home"), tmp.path().join("etc"));
        let file = ConfigFile::in_dirs(&home, &etc, "some-tool", "config.toml");
        let write = |root: &std::path::Path, text: &str| {
            std::fs::create_dir_all(root.join("some-tool")).unwrap();
            std::fs::write(root.join("some-tool/config.toml"), text).unwrap();
        };
        assert_eq!(
            FileToken::read(&file, "https://jira.no-such-host.test"),
            None
        );
        let svc = "[jira]\nemail = \"svc@example.com\"\naccess_token = \"theirs\"\n";
        write(&etc, svc);
        write(&home, "[jira]\nemail = \"me@example.com\"\n");
        assert_eq!(
            FileToken::read(&file, "https://jira.no-such-host.test"),
            Some(FileToken::new(Some("svc@example.com"), "theirs"))
        );
        // The user's token is the one, and `/etc`'s email is not its.
        write(&home, "[jira]\naccess_token = \"mine\"\n");
        assert_eq!(
            FileToken::read(&file, "https://jira.no-such-host.test"),
            Some(FileToken::new(None, "mine"))
        );
        write(&home, "not toml");
        assert_eq!(
            FileToken::read(&file, "https://jira.no-such-host.test"),
            None
        );
    }

    /// Asked for the site alone, the keyring answers with any account's
    /// token, so it is asked only for the email in use.
    #[test]
    fn the_keyring_is_asked_only_for_the_email_in_use() {
        let store = MemoryStore::default();
        store
            .store(&token_entry(SITE, Some("me@example.com")), "mine")
            .unwrap();
        assert_eq!(
            store.lookup(&token_entry(SITE, None)).unwrap().as_deref(),
            Some("mine")
        );
        let none = env(None, None);
        assert_eq!(
            cloud(&store, SITE, &none, None, None),
            login(None, None, &[])
        );
        assert_eq!(
            cloud(&store, SITE, &none, Some("me@example.com"), None),
            login(Some("me@example.com"), Some("mine"), &[])
        );
        assert_eq!(
            cloud(&store, SITE, &none, Some("you@example.com"), None),
            login(Some("you@example.com"), None, &[])
        );
        // The entry is under the saved spelling, so `JIRA_EMAIL` naming
        // that account in another case, or with a space, still finds it.
        let cased = env(Some("Me@Example.com "), None);
        assert_eq!(
            cloud(&store, SITE, &cased, Some("me@example.com"), None),
            login(Some("me@example.com"), Some("mine"), &[])
        );
        // With nothing saved, the variable's email is the one, trimmed.
        let spaced = env(Some(" me@example.com "), None);
        assert_eq!(
            cloud(&store, SITE, &spaced, None, None),
            login(Some("me@example.com"), Some("mine"), &[])
        );
        // A variable holding only spaces names no account.
        let blank = env(Some(" "), Some("given"));
        assert_eq!(
            cloud(&store, SITE, &blank, None, None),
            login(None, None, &[Unused::EnvToken])
        );
        // An empty saved email or file token is none.
        assert_eq!(
            cloud(&store, SITE, &none, Some(" "), Some("")),
            login(None, None, &[])
        );
    }

    /// `-` in the file turns the keyring off for the tool, and is not a
    /// token.
    #[test]
    fn a_keyring_turned_off_in_the_file_is_not_asked() {
        let store = MemoryStore::default();
        store
            .store(&token_entry(SITE, Some("me@example.com")), "mine")
            .unwrap();
        let none = env(None, None);
        assert_eq!(
            cloud(&store, SITE, &none, Some("me@example.com"), Some(OFF)),
            login(Some("me@example.com"), None, &[])
        );
        assert_eq!(
            cloud(&store, SITE, &none, None, Some(OFF)),
            login(None, None, &[])
        );
        assert_eq!(
            cloud(
                &store,
                SITE,
                &env(Some("ci@example.com"), None),
                None,
                Some(OFF)
            ),
            login(Some("ci@example.com"), None, &[])
        );
    }

    #[test]
    fn each_unused_token_has_a_warning_that_says_why_and_what_to_do() {
        let found = login(
            None,
            None,
            &[
                Unused::EnvToken,
                Unused::FileToken {
                    saved: "me@example.com".to_string(),
                    used: "ci@example.com".to_string(),
                    from_env: true,
                },
                Unused::FileToken {
                    saved: "svc@example.com".to_string(),
                    used: "me@example.com".to_string(),
                    from_env: false,
                },
                Unused::FileTokenAlone,
            ],
        );
        assert_eq!(
            found.warnings(SITE, Some("some-tool config")),
            [
                "JIRA_TOKEN is set without JIRA_EMAIL, so it is left unused: \
                 redhat.atlassian.net takes a token only with its account's email, and this \
                 one may be another Jira's. Set JIRA_EMAIL too, or run `some-tool config`.",
                "The config file's Jira token was saved for me@example.com, and JIRA_EMAIL \
                 names ci@example.com, so it is left unused: redhat.atlassian.net takes a \
                 token only with its account's email. Set JIRA_TOKEN to that account's token \
                 too, or unset JIRA_EMAIL.",
                "The config file's Jira token was saved for svc@example.com, and the email \
                 saved for this login is me@example.com, so it is left unused: \
                 redhat.atlassian.net takes a token only with its account's email. Run \
                 `some-tool config` to save a token for me@example.com.",
                "The config file's Jira token has no email saved with it, so it is left \
                 unused: redhat.atlassian.net takes a token only with its account's email. \
                 Run `some-tool config` to save both.",
            ]
        );
        // The command is named only where it gives the run a login.
        let without = found.warnings(SITE, None);
        assert!(without.iter().all(|w| !w.contains("Run `")), "{without:?}");
        assert!(without[0].ends_with("another Jira's. Set JIRA_EMAIL too."));
        let used = login(Some("me@example.com"), Some("saved"), &[Unused::EnvToken]);
        let said = used.warnings(SITE, Some("some-tool config"));
        assert!(
            said[0].ends_with(
                "The saved login for me@example.com is used. Set JIRA_EMAIL too to use \
                 JIRA_TOKEN, or unset it."
            ),
            "{said:?}"
        );
        assert!(
            Login::new(None, Some("pat".to_string()))
                .warnings(SITE, None)
                .is_empty()
        );
    }

    #[test]
    fn a_variable_with_nothing_in_it_counts_as_unset() {
        let given = env(Some(" me@example.com "), Some("tok"));
        assert_eq!(given.email(), Some("me@example.com"));
        assert_eq!(given.token(), Some("tok"));
        assert_eq!(env(Some(""), Some("")), FromEnv::default());
        assert_eq!(env(Some("  "), None), FromEnv::default());
    }

    /// The process's own variables, whatever they hold.
    #[test]
    fn the_environment_is_read_from_the_two_variables() {
        let variable = |name: &str| std::env::var(name).ok();
        assert_eq!(
            FromEnv::read(),
            FromEnv::new(variable("JIRA_EMAIL"), variable("JIRA_TOKEN"))
        );
    }
}
