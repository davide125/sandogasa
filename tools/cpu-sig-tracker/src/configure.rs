// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `config` subcommand — interactively set up GitLab and JIRA
//! credentials, and an optional NVD API key: the secrets in the desktop
//! keyring when there is one,
//! the rest in `~/.config/cpu-sig-tracker/config.toml`.

use std::process::ExitCode;

use sandogasa_config::identity;
use sandogasa_config::secret::{self, Before};

use crate::config::{self, Config, GitlabConfig, JiraConfig, NvdConfig};
use crate::utils::{gitlab_base, jira_base};

const TOOL: &str = "cpu-sig-tracker";

pub fn run(args: &sandogasa_cli::ConfigArgs) -> ExitCode {
    match run_inner(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Ask for what is missing, or with `--all` for every setting with the
/// saved value as the default, check the credentials, and save. With
/// `--token <host>`, only that instance's credentials are asked about,
/// again; the other's are kept as they are, unchecked.
fn run_inner(args: &sandogasa_cli::ConfigArgs) -> Result<(), Box<dyn std::error::Error>> {
    run_with(args, &|email, token| {
        crate::jira::whoami(email, token).map(|me| me.display_name)
    })
}

/// Whose account a Jira email and token log in to, by its display name.
type JiraCheck<'a> = dyn Fn(Option<String>, String) -> Result<String, String> + 'a;

/// [`run_inner`], checking the Jira login with `whoami`: the real check
/// goes through Atlassian's gateway, which a test can't stand in for.
fn run_with(
    args: &sandogasa_cli::ConfigArgs,
    whoami: &JiraCheck<'_>,
) -> Result<(), Box<dyn std::error::Error>> {
    let gitlab_host = crate::secrets::gitlab().service().to_string();
    let jira_host = crate::secrets::jira(None).service().to_string();
    let nvd_host = crate::secrets::nvd().service().to_string();
    args.token
        .check([gitlab_host.as_str(), jira_host.as_str(), nvd_host.as_str()])?;
    let keep = |host: &str| args.tokens_only() && !args.token.again(host);
    let (mut existing, before) = saved(args.all, &args.reenable());
    if let Some(g) = existing.gitlab.as_mut() {
        args.ask_anew(&gitlab_host, &mut g.access_token);
    }
    if let Some(j) = existing.jira.as_mut() {
        args.ask_anew(&jira_host, &mut j.access_token);
    }
    if let Some(n) = existing.nvd.as_mut() {
        args.ask_anew(&nvd_host, &mut n.api_key);
    }
    let path = config::config_path();
    let existed = path.exists();
    let gitlab_asked = !keep(&gitlab_host);
    let gitlab_token = match gitlab_asked {
        false => existing
            .gitlab
            .as_ref()
            .map(|g| g.access_token.clone())
            .unwrap_or_default(),
        true => {
            let token =
                prompt_gitlab_token(existing.gitlab.as_ref(), args.review_secret(&gitlab_host))?;
            save_gitlab(&token, &before)?;
            token
        }
    };
    let jira = match keep(&jira_host) {
        true => existing.jira.as_ref().map(|j| JiraConfig {
            email: j.email.clone(),
            access_token: j.access_token.clone(),
        }),
        false => prompt_jira(
            existing.jira.as_ref(),
            args.review_secret(&jira_host),
            whoami,
        )?,
    };
    // The email in use, to share once the rest is saved: not on a run
    // about the other instance's token, and not while Jira is off.
    let email = match keep(&jira_host) {
        true => None,
        false => jira
            .as_ref()
            .filter(|j| j.access_token != secret::OFF)
            .and_then(|j| config::jira_email(Some(j))),
    };
    let nvd_key = match keep(&nvd_host) {
        true => existing
            .nvd
            .as_ref()
            .map(|n| n.api_key.clone())
            .unwrap_or_default(),
        false => prompt_nvd_key(existing.nvd.as_ref(), args.review_secret(&nvd_host))?,
    };
    let own_email = existing
        .jira
        .as_ref()
        .and_then(|j| j.email.clone())
        .unwrap_or_default();
    let mut cfg = to_save(gitlab_token, jira, existing.jira, nvd_key);
    // A GitLab token asked for is saved already. Its slot is the first,
    // so the other slots keep their places without it.
    let rest = match gitlab_asked {
        true => {
            cfg.gitlab = None;
            &before[1..]
        }
        false => &before[..],
    };
    save(&mut cfg, rest)?;
    if let Some(e) = email {
        share_email(
            &identity::Answer::new(&own_email, &e, args.all),
            &args.ask_to_share(),
        )?;
    }
    // Said once everything is settled: sharing the email can leave the
    // file just saved empty, and then removed.
    if existed || path.exists() {
        eprintln!("{}", sandogasa_config::saved_line(&path));
    }
    Ok(())
}

/// The settings saved in the user's file alone, never `/etc`'s, which
/// saving would copy into it; the tokens the keyring's first (#79), and
/// how each stood. `review` is the `--all` run, and `ask` whether to use
/// the keyring's entry for a token turned off again. The GitLab table is
/// always there, and so is the NVD one, so the slots line up with those
/// saved.
fn saved(review: bool, ask: &dyn Fn(&str, bool) -> bool) -> (Config, Vec<Before>) {
    let mut existing: Config = config::config_file().load_user().ok().unwrap_or_default();
    existing.gitlab.get_or_insert_with(Default::default);
    existing.nvd.get_or_insert_with(Default::default);
    // Set up with only the shared email (#259) and the keyring's token:
    // the table is there for the token to be found under that account.
    if existing.jira.is_none() && config::jira_email(None).is_some() {
        existing.jira = Some(JiraConfig {
            email: None,
            access_token: String::new(),
        });
    }
    let before = secret::fill(
        crate::secrets::keyring(),
        "cpu-sig-tracker",
        crate::secrets::slots(&mut existing),
        review,
        ask,
    );
    (existing, before)
}

/// What `config` saves: the answers, with a Jira set up before and
/// skipped now kept with its token cleared, which turns it off for
/// the tool rather than leaving the old one in use.
fn to_save(
    gitlab_token: String,
    jira: Option<JiraConfig>,
    before: Option<JiraConfig>,
    nvd_key: String,
) -> Config {
    Config {
        gitlab: Some(GitlabConfig {
            access_token: gitlab_token,
        }),
        nvd: Some(NvdConfig { api_key: nvd_key }),
        jira: jira.or_else(|| {
            before.map(|j| JiraConfig {
                access_token: String::new(),
                ..j
            })
        }),
        // Not asked about: saving lays the answers over the file, so a
        // [checkouts] table written by hand stays.
        checkouts: None,
    }
}

/// Keep the tokens in the keyring when there is one, `before` being how
/// each stood before the prompts, and save the rest. The caller says
/// where it went, once the email is shared.
fn save(cfg: &mut Config, before: &[Before]) -> Result<(), Box<dyn std::error::Error>> {
    secret::save_with(
        &config::config_file(),
        crate::secrets::keyring(),
        "cpu-sig-tracker",
        cfg,
        before,
        crate::secrets::slots,
    )?;
    Ok(())
}

/// Save the GitLab token on its own, once it has been checked (and kept,
/// if GitLab refused it or could not be asked), so a Jira check failing
/// later in the run does not lose it.
/// `before` is every slot's state, the GitLab slot's first.
fn save_gitlab(token: &str, before: &[Before]) -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = Config {
        gitlab: Some(GitlabConfig {
            access_token: token.to_string(),
        }),
        ..Config::default()
    };
    save(&mut cfg, &before[..1])
}

fn prompt_gitlab_token(
    existing: Option<&GitlabConfig>,
    all: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let saved = existing.map(|c| c.access_token.clone()).unwrap_or_default();
    let hint = sandogasa_config::credentials::token_help(
        "sandogasa: GitLab token",
        "cpu-sig-tracker",
        &crate::utils::gitlab_base(),
    );
    let have = sandogasa_config::ask(
        &sandogasa_config::Setting::new("GitLab", "token")
            .sensitive()
            .hint(hint.trim_end()),
        &saved,
        all,
    )?;
    let token =
        sandogasa_cli::credential::validated_key_blocking("GitLab", "token", have, |token| {
            sandogasa_gitlab::token_verdict(&gitlab_base(), token)
        })
        .key;
    if token.is_empty() {
        return Err("no GitLab token provided".into());
    }
    Ok(token)
}

/// The NVD API key: optional, as NVD answers without one at a tenth of
/// the pace. Checked with NVD, which offers to replace a key it does
/// not know.
fn prompt_nvd_key(
    existing: Option<&NvdConfig>,
    all: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let saved = existing.map(|n| n.api_key.clone()).unwrap_or_default();
    let hint = format!(
        "\n  Empty to skip.\n{}",
        sandogasa_config::credentials::token_help("sandogasa: NVD API key", TOOL, "").trim_end()
    );
    let have = sandogasa_config::ask(
        &sandogasa_config::Setting::new("NVD", "API key (optional, empty to skip)")
            .sensitive()
            .optional()
            .hint(&hint),
        &saved,
        all,
    )?;
    Ok(
        sandogasa_cli::credential::validated_key_blocking("NVD", "API key", have, |key| {
            sandogasa_cli::block_on(sandogasa_cve::cache::check_api_key(key))
                .map(sandogasa_cve::cache::KeyCheck::verdict)
                .unwrap_or_else(|e| {
                    sandogasa_cli::credential::KeyVerdict::Unknown(format!("could not check: {e}"))
                })
        })
        .key,
    )
}

/// Red Hat's tracker is an Atlassian Cloud site, so the credentials
/// are an API token from id.atlassian.com beside the account's
/// email; both are checked against `myself` before being kept.
///
/// A token turned off for the tool (skipped at an earlier run) is left
/// off, unasked, on a plain run; `--all` offers it again.
///
/// The email is the one the sandogasa tools share (#259): offered from
/// there, or from another tool, when the tool has none of its own.
/// [`run_inner`] moves it there once everything is saved.
fn prompt_jira(
    existing: Option<&JiraConfig>,
    all: bool,
    whoami: &JiraCheck<'_>,
) -> Result<Option<JiraConfig>, Box<dyn std::error::Error>> {
    if let Some(cfg) = existing.filter(|c| c.access_token == secret::OFF && !all) {
        eprintln!("JIRA: off for cpu-sig-tracker (`config --all` to set it up).");
        return Ok(Some(JiraConfig {
            email: cfg.email.clone(),
            access_token: secret::OFF.to_string(),
        }));
    }
    // The credentials are a pair, so a refusal may be either half —
    // which is why this falls back to asking for both rather than
    // replacing the token alone.
    if let Some(cfg) = existing.filter(|_| !all) {
        let email = config::jira_email(Some(cfg));
        let checked = sandogasa_cli::credential::validated_key_blocking(
            "JIRA",
            "API token",
            cfg.access_token.clone(),
            |token| match whoami(email.clone(), token.to_string()) {
                Ok(name) => {
                    sandogasa_cli::credential::KeyVerdict::Accepted(format!("valid ({name})."))
                }
                Err(e) => sandogasa_cli::credential::KeyVerdict::Refused(format!(
                    "{e} — the token, or the account it belongs to, is not the one JIRA has."
                )),
            },
        );
        if checked.accepted {
            return Ok(Some(JiraConfig {
                email: cfg.email.clone(),
                access_token: checked.key,
            }));
        }
    }

    let hint = format!(
        "  JIRA at {} is an Atlassian Cloud site. Empty to skip.\n{}",
        jira_base(),
        sandogasa_config::credentials::token_help(
            "sandogasa: Jira API token",
            "cpu-sig-tracker",
            &jira_base()
        )
        .trim_end(),
    );
    // With --all, or after a refusal, the saved pair is offered as the
    // default: Enter keeps each half.
    let own = existing.and_then(|c| c.email.clone()).unwrap_or_default();
    let choice = identity::choose(&identity::JIRA_EMAIL, &config::jira_host(), TOOL, &own);
    if let Some(note) = choice.note(&identity::JIRA_EMAIL) {
        println!("{note}");
    }
    // Reached after a refusal or with --all, or with nothing saved: an
    // email offered is always asked about, Enter keeping it.
    let review = true;
    let saved_email = choice.value().to_string();
    let email = sandogasa_config::ask(
        &sandogasa_config::Setting::new("Atlassian account", "email (empty to skip)")
            .optional()
            .hint(&hint)
            .validated(&sandogasa_config::validate_email),
        &saved_email,
        review,
    )?;
    if email.is_empty() {
        return Ok(None);
    }
    let saved_token = existing.map(|c| c.access_token.clone()).unwrap_or_default();
    let token = sandogasa_config::ask(
        &sandogasa_config::Setting::new("JIRA", "API token").sensitive(),
        &saved_token,
        review,
    )?;

    if !secret::is_set(&token) {
        return Err("no JIRA API token provided".into());
    }
    eprint!("Validating JIRA credentials... ");
    let name = whoami(Some(email.clone()), token.clone())?;
    eprintln!("valid ({name}).");
    Ok(Some(JiraConfig {
        email: Some(email),
        access_token: token,
    }))
}

/// Make the accepted `email` the shared one (#259), after the rest of
/// the config is saved, asking through `ask` before replacing a
/// different shared value or removing other tools' copies. The tool's
/// own file loses its copy unless it keeps it as its own.
fn share_email(
    email: &identity::Answer<'_>,
    ask: &dyn Fn(&str, Option<bool>) -> bool,
) -> Result<(), Box<dyn std::error::Error>> {
    identity::settle(
        &identity::JIRA_EMAIL,
        &config::jira_host(),
        TOOL,
        email,
        ask,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::EnvGuard;
    use sandogasa_config::secret::{OFF, never};

    /// `--token` names one of the instances the credentials are kept
    /// for; another host is refused, naming both, before anything is
    /// asked.
    #[test]
    #[serial_test::serial]
    fn token_names_the_gitlab_or_jira_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let _env = env(tmp.path());
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        let args =
            <Cli as clap::Parser>::parse_from(["cpu-sig-tracker", "--token", "gitlab.example"]);
        let err = run_inner(&args.config).unwrap_err().to_string();
        assert_eq!(
            err,
            "--token: no secret is kept for gitlab.example; this configuration has: \
             gitlab.configure.test, jira.configure.test, services.nvd.nist.gov"
        );
    }

    /// The config file in a temp dir, `/etc` an empty one beside it,
    /// and the keyring entries pointed at test hosts.
    fn env(dir: &std::path::Path) -> EnvGuard {
        EnvGuard::new(&[
            ("XDG_CONFIG_HOME", &dir.to_string_lossy()),
            ("SANDOGASA_ETC", &dir.join("etc").to_string_lossy()),
            (
                "CPU_SIG_TRACKER_GITLAB_BASE",
                "https://gitlab.configure.test",
            ),
            ("CPU_SIG_TRACKER_JIRA_BASE", "https://jira.configure.test"),
        ])
        .unset(&["GITLAB_TOKEN", "JIRA_TOKEN", "JIRA_EMAIL"])
    }

    fn write_config(text: &str) {
        let path = config::config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read_config() -> String {
        std::fs::read_to_string(config::config_path()).unwrap()
    }

    fn clear_keyring() {
        let k = crate::secrets::keyring();
        k.clear(&crate::secrets::gitlab()).unwrap();
        k.clear(&crate::secrets::jira(Some("me@example.com")))
            .unwrap();
        k.clear(&crate::secrets::nvd()).unwrap();
    }

    /// #257: an NVD API key `config` keeps goes to the keyring, shared
    /// with the other tools, and is what NVD lookups then send; the file
    /// is left without it, and without an empty `[nvd]` table.
    #[test]
    #[serial_test::serial]
    fn an_nvd_api_key_is_kept_in_the_keyring_and_used() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        let unasked = |q: &str, _: bool| -> bool { panic!("asked {q}") };
        let (existing, before) = saved(false, &unasked);
        assert_eq!(before[1], Before::Absent, "the NVD key's slot is second");
        assert_eq!(crate::secrets::nvd_api_key(), "");
        let mut cfg = to_save("glpat-1".into(), existing.jira, None, "nvd-key".into());
        save(&mut cfg, &before).unwrap();
        assert_eq!(
            crate::secrets::keyring()
                .lookup(&crate::secrets::nvd())
                .unwrap()
                .as_deref(),
            Some("nvd-key")
        );
        assert_eq!(crate::secrets::nvd_api_key(), "nvd-key");
        let file = std::fs::read_to_string(config::config_path()).unwrap_or_default();
        assert!(!file.contains("nvd"), "{file}");
        // Cleared (`-`) on a later run: it was set, so it is turned off
        // for this tool, the shared entry kept for the others.
        let (existing, before) = saved(false, &unasked);
        assert_eq!(
            before[1],
            Before::Set {
                keyring: Some("nvd-key".into())
            }
        );
        let mut cfg = to_save("glpat-1".into(), existing.jira, None, String::new());
        save(&mut cfg, &before).unwrap();
        assert_eq!(crate::secrets::nvd_api_key(), "");
        assert!(
            read_config().contains("api_key = \"-\""),
            "{}",
            read_config()
        );
        clear_keyring();
    }

    /// A Jira set up on this run has no slot state from before it; the
    /// NVD key's, before it, stays its own.
    #[test]
    #[serial_test::serial]
    fn a_jira_set_up_now_does_not_take_the_nvd_keys_state() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        crate::secrets::keyring()
            .store(&crate::secrets::nvd(), "nvd-shared")
            .unwrap();
        let unasked = |q: &str, _: bool| -> bool { panic!("asked {q}") };
        let (existing, before) = saved(false, &unasked);
        assert!(existing.jira.is_none());
        let jira = JiraConfig {
            email: Some("me@example.com".into()),
            access_token: "jira-new".into(),
        };
        let nvd = existing.nvd.unwrap().api_key;
        let mut cfg = to_save("glpat-1".into(), Some(jira), None, nvd);
        save(&mut cfg, &before).unwrap();
        let keyring = crate::secrets::keyring();
        assert_eq!(
            keyring
                .lookup(&crate::secrets::jira(Some("me@example.com")))
                .unwrap()
                .as_deref(),
            Some("jira-new")
        );
        assert_eq!(crate::secrets::nvd_api_key(), "nvd-shared");
        clear_keyring();
    }

    /// Tokens in an old file are offered keyring-first, then moved to
    /// the keyring, the file keeping the Jira account's email.
    #[test]
    #[serial_test::serial]
    fn saved_tokens_are_offered_from_the_keyring_and_moved_there() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_config(
            "[gitlab]\naccess_token = \"glpat-stale\"\n\n\
             [jira]\nemail = \"me@example.com\"\naccess_token = \"jira-in-file\"\n",
        );
        let keyring = crate::secrets::keyring();
        keyring
            .store(&crate::secrets::gitlab(), "glpat-newer")
            .unwrap();

        let (mut existing, before) = saved(false, &never);
        assert_eq!(
            before,
            [
                Before::Set {
                    keyring: Some("glpat-newer".into())
                },
                Before::Absent,
                Before::Set { keyring: None },
            ]
        );
        assert_eq!(
            existing.gitlab.as_ref().unwrap().access_token,
            "glpat-newer"
        );
        assert_eq!(existing.jira.as_ref().unwrap().access_token, "jira-in-file");

        // Enter at every prompt keeps what was offered.
        let jira = existing.jira.take();
        let mut cfg = to_save("glpat-newer".into(), jira, None, String::new());
        save(&mut cfg, &before).unwrap();
        let text = read_config();
        assert!(!text.contains("access_token"), "{text}");
        assert!(text.contains("email = \"me@example.com\""), "{text}");
        assert_eq!(
            keyring
                .lookup(&crate::secrets::jira(Some("me@example.com")))
                .unwrap()
                .as_deref(),
            Some("jira-in-file")
        );
        assert_eq!(crate::gitlab::load_token().unwrap(), "glpat-newer");
        clear_keyring();
    }

    /// Skipping Jira that was set up turns it off for the tool, the
    /// keyring entry kept; a run without `--all` keeps it off without
    /// asking; `--all` can take the keyring's entry back.
    #[test]
    #[serial_test::serial]
    fn skipping_jira_turns_it_off_and_all_can_turn_it_back_on() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_config("[jira]\nemail = \"me@example.com\"\n");
        let keyring = crate::secrets::keyring();
        let entry = crate::secrets::jira(Some("me@example.com"));
        keyring.store(&entry, "jira-shared").unwrap();
        let unasked = |q: &str, _: bool| -> bool { panic!("asked {q}") };

        let (existing, before) = saved(false, &unasked);
        assert_eq!(before[0], Before::Absent);
        // The email cleared at its prompt: no Jira.
        let mut cfg = to_save("glpat-1".into(), None, existing.jira, String::new());
        save(&mut cfg, &before).unwrap();
        assert!(read_config().contains("access_token = \"-\""));
        assert_eq!(
            keyring.lookup(&entry).unwrap().as_deref(),
            Some("jira-shared")
        );
        // Off: the keyring's token is not used.
        assert!(!crate::jira::logged_in());

        // A plain run: left off, nothing asked, and saved off again.
        let (existing, before) = saved(false, &unasked);
        assert_eq!(before[2], Before::Off);
        let jira = prompt_jira(existing.jira.as_ref(), false, &|_, _| {
            panic!("a token turned off is not checked")
        })
        .unwrap()
        .unwrap();
        assert_eq!(jira.access_token, OFF);
        assert_eq!(jira.email.as_deref(), Some("me@example.com"));
        let mut cfg = to_save("glpat-1".into(), Some(jira), None, String::new());
        save(&mut cfg, &before).unwrap();
        assert!(read_config().contains("access_token = \"-\""));

        // With --all it is offered: asked, defaulting to no, and a no
        // offers it blank.
        let (existing, before) = saved(true, &|q, default_yes| {
            assert!(q.contains("JIRA API token: off for cpu-sig-tracker"), "{q}");
            assert!(!default_yes, "optional: not the default");
            false
        });
        assert_eq!(before[2], Before::Off);
        assert_eq!(existing.jira.as_ref().unwrap().access_token, "");

        // A yes takes the entry back, and Enter keeps it.
        let (mut existing, before) = saved(true, &|_, _| true);
        assert_eq!(existing.jira.as_ref().unwrap().access_token, "jira-shared");
        let mut cfg = to_save("glpat-1".into(), existing.jira.take(), None, String::new());
        save(&mut cfg, &before).unwrap();
        let text = read_config();
        assert!(!text.contains("access_token"), "{text}");
        assert!(crate::jira::logged_in());
        assert_eq!(
            keyring.lookup(&entry).unwrap().as_deref(),
            Some("jira-shared")
        );
        clear_keyring();
    }

    /// Where the identity registry says the tool keeps the Jira email
    /// is where its config reads it from.
    #[test]
    fn identity_fields_match_the_config() {
        let fields: Vec<_> = identity::fields_of(TOOL).collect();
        assert_eq!(fields.len(), 1);
        for field in fields {
            let (last, tables) = field.path.split_last().unwrap();
            let text = format!("[{}]\n{last} = \"x@example.com\"\n", tables.join("."));
            let cfg: Config = toml::from_str(&text).unwrap();
            assert_eq!(field.identity, &identity::JIRA_EMAIL);
            assert_eq!(cfg.jira.unwrap().email.as_deref(), Some("x@example.com"));
        }
    }

    fn write_shared(text: &str) {
        let dir = dirs::config_dir().unwrap().join("sandogasa");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), text).unwrap();
    }

    /// An email in the tool's file moves to the shared file once
    /// accepted; afterwards the tool logs in with the shared email and
    /// the keyring's token, its own file holding no Jira table at all.
    #[test]
    #[serial_test::serial]
    fn the_jira_email_moves_to_the_shared_file_and_is_read_from_there() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_config(
            "[gitlab]\naccess_token = \"glpat-1\"\n\n[jira]\nemail = \"me@example.com\"\n",
        );
        let entry = crate::secrets::jira(Some("me@example.com"));
        crate::secrets::keyring()
            .store(&entry, "jira-kept")
            .unwrap();
        let unasked = |q: &str, _: bool| -> bool { panic!("asked {q}") };

        let own = identity::Answer::new("me@example.com", "me@example.com", false);
        share_email(&own, &|q, _| panic!("asked {q}")).unwrap();
        let shared = std::fs::read_to_string(dir.path().join("sandogasa/config.toml")).unwrap();
        assert_eq!(
            shared,
            "[jira.\"jira.configure.test\"]\nemail = \"me@example.com\"\n"
        );
        let text = read_config();
        assert!(!text.contains("[jira]"), "{text}");

        // No [jira] table: still logged in, as the shared account.
        assert!(crate::jira::logged_in());
        assert_eq!(config::jira_email(None).as_deref(), Some("me@example.com"));
        // config finds the keyring's token under that account.
        let (existing, before) = saved(false, &unasked);
        assert_eq!(existing.jira.as_ref().unwrap().access_token, "jira-kept");
        assert_eq!(
            before[2],
            Before::Set {
                keyring: Some("jira-kept".into())
            }
        );
        clear_keyring();
    }

    /// The tool's own email, differing from the shared one and kept on
    /// purpose, wins over it.
    #[test]
    #[serial_test::serial]
    fn an_own_jira_email_overrides_the_shared_one() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_shared("[jira.\"jira.configure.test\"]\nemail = \"me@example.com\"\n");
        write_config("[jira]\nemail = \"work@example.com\"\n");
        // Kept before, given again: kept, unasked.
        let own = identity::Answer::new("work@example.com", "work@example.com", false);
        share_email(&own, &|q, _| panic!("asked {q}")).unwrap();
        assert!(read_config().contains("work@example.com"));
        assert_eq!(
            config::jira_email(config::load().unwrap().jira.as_ref()).as_deref(),
            Some("work@example.com")
        );
        assert!(!crate::jira::logged_in(), "no token for that account");
    }

    /// A token kept without an account is a self-hosted Jira's personal
    /// access token, sent alone as a bearer: a shared email for the host
    /// does not turn it into an Atlassian Cloud login.
    #[test]
    #[serial_test::serial]
    fn a_personal_access_token_takes_no_shared_email() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_shared("[jira.\"jira.configure.test\"]\nemail = \"me@example.com\"\n");
        write_config("[jira]\n");
        let pat = crate::secrets::jira(None);
        crate::secrets::keyring().store(&pat, "pat").unwrap();
        assert_eq!(config::jira_email(None), None);
        assert!(crate::jira::logged_in());
        crate::secrets::keyring().clear(&pat).unwrap();
        assert_eq!(config::jira_email(None).as_deref(), Some("me@example.com"));
    }

    /// The GitLab token is required: turned off, it is offered again on
    /// a plain run, using the keyring's entry being the default.
    #[test]
    #[serial_test::serial]
    fn an_off_gitlab_token_is_asked_about_with_yes_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        write_config("[gitlab]\naccess_token = \"-\"\n");
        let asked = std::cell::Cell::new(false);
        let ask = |q: &str, default_yes: bool| {
            assert!(q.contains("GitLab token: off for cpu-sig-tracker"), "{q}");
            assert!(default_yes, "required: the default");
            asked.set(true);
            true
        };
        // Nothing in the keyring to take back: offered blank, unasked.
        let (existing, before) = saved(false, &ask);
        assert!(!asked.get());
        assert_eq!(before[0], Before::Off);
        assert_eq!(existing.gitlab.unwrap().access_token, "");
        crate::secrets::keyring()
            .store(&crate::secrets::gitlab(), "glpat-shared")
            .unwrap();
        let (existing, before) = saved(false, &ask);
        assert!(asked.get());
        assert_eq!(existing.gitlab.unwrap().access_token, "glpat-shared");
        assert_eq!(
            before[0],
            Before::Set {
                keyring: Some("glpat-shared".into())
            }
        );
        clear_keyring();
    }

    /// `config` saves what the user's file holds, never what `/etc`
    /// ships, which the tool still reads beneath it.
    #[test]
    #[serial_test::serial]
    fn an_etc_value_is_not_copied_into_the_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        let etc = dir.path().join("etc/cpu-sig-tracker");
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(
            etc.join("config.toml"),
            "[jira]\nemail = \"etc@example.com\"\n",
        )
        .unwrap();
        write_config("[gitlab]\naccess_token = \"glpat-1\"\n");
        assert_eq!(
            config::load().unwrap().jira.unwrap().email.as_deref(),
            Some("etc@example.com"),
            "the tool reads /etc"
        );

        let (mut existing, before) = saved(false, &never);
        assert!(existing.jira.is_none(), "config does not");
        let mut cfg = to_save("glpat-1".into(), existing.jira.take(), None, String::new());
        save(&mut cfg, &before).unwrap();
        // The token went to the keyring, and /etc's Jira email was not
        // saved in its place, so nothing was left to keep.
        assert!(!config::config_path().exists());
        assert_eq!(
            crate::gitlab::load_token().unwrap(),
            "glpat-1",
            "from the keyring"
        );
        clear_keyring();
    }

    /// A first `config` asks for the GitLab token, checks it with the
    /// GitLab in use, and keeps it in the keyring; Jira skipped with an
    /// empty email is not set up, and nothing is left for the file.
    #[test]
    #[serial_test::serial]
    fn config_checks_the_gitlab_token_and_skips_jira() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        rt.block_on(
            Mock::given(path("/api/v4/user"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 1})),
                )
                .expect(1)
                .mount(&server),
        );
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        let _gitlab = EnvGuard::new(&[("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri())]);
        clear_keyring();
        let answers = sandogasa_config::test_support::Answers::new(&["glpat-1", "", ""]);
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        let args = <Cli as clap::Parser>::parse_from(["cpu-sig-tracker"]).config;

        run_inner(&args).unwrap();

        assert_eq!(answers.left(), 0, "{:?}", answers.asked());
        let kept = crate::secrets::keyring()
            .lookup(&crate::secrets::gitlab())
            .unwrap();
        assert_eq!(kept.as_deref(), Some("glpat-1"));
        assert!(!config::config_path().exists());
        assert!(!dir.path().join("sandogasa/config.toml").exists());
        clear_keyring();
        drop(rt);
    }

    /// `--token` for another host keeps the GitLab token unasked and
    /// unchecked, and saves it at the end with the rest, where it was.
    #[test]
    #[serial_test::serial]
    fn a_token_run_for_another_host_keeps_the_gitlab_token() {
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        clear_keyring();
        crate::secrets::keyring()
            .store(&crate::secrets::gitlab(), "glpat-kept")
            .unwrap();
        // Only the NVD key is asked about, and skipped.
        let answers = sandogasa_config::test_support::Answers::new(&[""]);
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        let args = <Cli as clap::Parser>::parse_from([
            "cpu-sig-tracker",
            "--token",
            "services.nvd.nist.gov",
        ])
        .config;

        run_inner(&args).unwrap();

        assert_eq!(answers.left(), 0, "{:?}", answers.asked());
        let kept = crate::secrets::keyring()
            .lookup(&crate::secrets::gitlab())
            .unwrap();
        assert_eq!(kept.as_deref(), Some("glpat-kept"));
        let file = std::fs::read_to_string(config::config_path()).unwrap_or_default();
        assert!(!file.contains("glpat"), "{file}");
        clear_keyring();
    }

    /// A Jira check that fails ends the run, but the GitLab token GitLab
    /// accepted before it is kept, and is offered as the saved one next
    /// time rather than asked for again.
    #[test]
    #[serial_test::serial]
    fn a_failed_jira_check_keeps_the_gitlab_token() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        rt.block_on(
            Mock::given(path("/api/v4/user"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": 1})),
                )
                .expect(1)
                .mount(&server),
        );
        rt.block_on(
            Mock::given(path("/_edge/tenant_info"))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server),
        );
        let dir = tempfile::tempdir().unwrap();
        let _env = env(dir.path());
        let _hosts = EnvGuard::new(&[
            ("CPU_SIG_TRACKER_GITLAB_BASE", &server.uri()),
            ("CPU_SIG_TRACKER_JIRA_BASE", &server.uri()),
        ]);
        clear_keyring();
        let answers =
            sandogasa_config::test_support::Answers::new(&["glpat-1", "me@example.com", "jira-1"]);
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        let args = <Cli as clap::Parser>::parse_from(["cpu-sig-tracker"]).config;

        assert!(run_inner(&args).is_err());

        assert_eq!(answers.left(), 0, "{:?}", answers.asked());
        let kept = crate::secrets::keyring()
            .lookup(&crate::secrets::gitlab())
            .unwrap();
        assert_eq!(kept.as_deref(), Some("glpat-1"));
        let unasked = |q: &str, _: bool| -> bool { panic!("asked {q}") };
        let (existing, before) = saved(false, &unasked);
        assert_eq!(existing.gitlab.unwrap().access_token, "glpat-1");
        assert_eq!(
            before[0],
            Before::Set {
                keyring: Some("glpat-1".into())
            }
        );
        assert!(existing.jira.is_none(), "{:?}", existing.jira);
        clear_keyring();
        drop(rt);
    }

    /// Another email than the shared one is asked about, though the file
    /// holds it by then; a plain run afterwards keeps the login unasked
    /// (#488).
    #[test]
    #[serial_test::serial]
    fn config_asks_before_replacing_the_shared_jira_email() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        // GitLab can't be asked, which keeps its token as entered.
        let hosts = [("CPU_SIG_TRACKER_GITLAB_BASE", "http://127.0.0.1:1")];
        let whoami = |email: Option<String>, token: String| {
            assert_eq!(email.as_deref(), Some("ci@example.com"));
            assert_eq!(token, "jira-1");
            Ok("CI".to_string())
        };
        let table = |email| format!("[jira.\"jira.configure.test\"]\nemail = \"{email}\"\n");
        let entry = crate::secrets::jira(Some("ci@example.com"));
        for (answer, shared) in [("y", "ci@example.com"), ("n", "me@example.com")] {
            let dir = tempfile::tempdir().unwrap();
            let _env = env(dir.path());
            let _hosts = EnvGuard::new(&hosts);
            clear_keyring();
            write_shared(&table("me@example.com"));
            // GitLab's token, the email, Jira's token and NVD's key.
            let answers = sandogasa_config::test_support::Answers::new(&[
                "glpat-1",
                "ci@example.com",
                "jira-1",
                "",
                answer,
            ]);
            let all = <Cli as clap::Parser>::parse_from(["cpu-sig-tracker", "--all"]).config;
            run_with(&all, &whoami).unwrap();
            let asked = answers.asked();
            assert_eq!(answers.left(), 0, "{asked:?}");
            let last = asked.last().unwrap();
            assert!(last.contains("replacing me@example.com?"), "{asked:?}");
            // Only the optional NVD key is asked about again.
            let again = sandogasa_config::test_support::Answers::new(&[""]);
            let plain = <Cli as clap::Parser>::parse_from(["cpu-sig-tracker"]).config;
            run_with(&plain, &whoami).unwrap();
            assert_eq!(again.asked().len(), 1, "{:?}", again.asked());
            let file = std::fs::read_to_string(dir.path().join("sandogasa/config.toml")).unwrap();
            assert_eq!(file, table(shared));
            let own = std::fs::read_to_string(config::config_path()).unwrap_or_default();
            assert_eq!(own.contains("ci@example.com"), answer == "n", "{own}");
            crate::secrets::keyring().clear(&entry).unwrap();
            clear_keyring();
        }
    }
}
