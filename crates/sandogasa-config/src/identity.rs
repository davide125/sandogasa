// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Who the person running the tools is, kept once for every tool
//! (#259).
//!
//! Several tools ask for the same account: the Jira email, the Bugzilla
//! email, the Fedora account. Each used to keep it in its own config, so
//! someone running several tools set it in each. The shared file,
//! `~/.config/sandogasa/config.toml` over `/etc/sandogasa/config.toml`,
//! holds each identity by service host, the way the keyring holds
//! secrets:
//!
//! ```toml
//! [jira."redhat.atlassian.net"]
//! email = "someone@example.com"
//! ```
//!
//! A tool reads its own field first and falls back to the shared value
//! ([`lookup`]), so a setup written before the shared file keeps
//! working. Its `config` command moves the value over: [`choose`] gives
//! the default to offer, from the tool's own file, the shared one, or
//! another tool's, and [`settle`] saves the answer to the shared file and
//! offers to remove the copies the tools hold. [`FIELDS`] says where
//! each tool keeps each identity, as [`crate::secret::USERS`] says which
//! tools keep each secret.

use std::path::PathBuf;

use crate::ConfigFile;
use crate::credentials::wrapped;

/// An identity the tools share, per service host.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    /// The shared file's table (`jira`), holding one table per host.
    pub table: &'static str,
    /// The key in a host's table (`email`).
    pub key: &'static str,
    /// What to call it ("Jira account email").
    pub what: &'static str,
    /// Whether keyring entries are kept per account of it (a Jira token
    /// belongs to an Atlassian email), so changing it leaves them behind.
    pub keys_secrets: bool,
}

/// The Atlassian account a Jira API token belongs to, per Jira site.
pub const JIRA_EMAIL: Identity = Identity {
    table: "jira",
    key: "email",
    what: "Jira account email",
    keys_secrets: true,
};

/// The Bugzilla account (its login email), per Bugzilla instance.
pub const BUGZILLA_EMAIL: Identity = Identity {
    table: "bugzilla",
    key: "email",
    what: "Bugzilla account email",
    keys_secrets: false,
};

/// The Fedora account (FAS) username, kept under [`FAS_HOST`]. It is
/// also the login on Fedora's dist-git.
pub const FAS_USERNAME: Identity = Identity {
    table: "fas",
    key: "username",
    what: "Fedora account (FAS) username",
    keys_secrets: false,
};

/// The host the Fedora account is kept under.
pub const FAS_HOST: &str = "accounts.fedoraproject.org";

/// Red Hat's Bugzilla, the instance the tools use unless told otherwise.
pub const REDHAT_BUGZILLA: &str = "bugzilla.redhat.com";

/// Where one tool keeps an identity in its own config file. The field
/// holds the value for the one instance the tool works with: the host
/// its `url` setting names, else `host`. With neither (`host` empty),
/// [`choose`] and [`settle`] take another tool's copy as being for the
/// host asked about.
#[derive(Debug)]
pub struct Field {
    pub tool: &'static str,
    pub identity: &'static Identity,
    /// The key's path in the tool's file (`["jira", "email"]`).
    pub path: &'static [&'static str],
    /// The path of the tool's setting for the instance's URL
    /// (`["bugzilla", "url"]`), empty when it has none.
    pub url: &'static [&'static str],
    /// The host the tool works with when `url` sets none; empty for any.
    pub host: &'static str,
}

impl Field {
    /// A config file setting this field to `value`, for a tool's test
    /// that its config reads the field from where this says it is.
    pub fn toml(&self, value: &str) -> String {
        let mut item = toml::Value::String(value.to_string());
        for key in self.path.iter().rev() {
            let mut t = toml::Table::new();
            t.insert(key.to_string(), item);
            item = toml::Value::Table(t);
        }
        toml::to_string(&item).expect("a table")
    }
}

/// Every tool field holding a shared identity, sorted by tool. Each tool
/// listed checks its entries against its config struct in its own tests,
/// through [`fields_of`].
pub const FIELDS: &[Field] = &[
    Field {
        tool: "centos-contribute",
        identity: &JIRA_EMAIL,
        path: &["jira", "email"],
        url: &[],
        host: "",
    },
    Field {
        tool: "cpu-sig-tracker",
        identity: &JIRA_EMAIL,
        path: &["jira", "email"],
        url: &[],
        host: "",
    },
    Field {
        tool: "ebranch",
        identity: &BUGZILLA_EMAIL,
        path: &["bugzilla", "email"],
        url: &["bugzilla", "url"],
        host: REDHAT_BUGZILLA,
    },
    Field {
        tool: "ebranch",
        identity: &FAS_USERNAME,
        path: &["packager", "fas"],
        url: &[],
        host: FAS_HOST,
    },
    Field {
        tool: "fedora-cve-triage",
        identity: &BUGZILLA_EMAIL,
        path: &["bugzilla", "email"],
        url: &[],
        host: REDHAT_BUGZILLA,
    },
    Field {
        tool: "fedora-review-digest",
        identity: &BUGZILLA_EMAIL,
        path: &["bugzilla", "email"],
        url: &[],
        host: REDHAT_BUGZILLA,
    },
    Field {
        tool: "poi-tracker",
        identity: &BUGZILLA_EMAIL,
        path: &["bugzilla", "email"],
        url: &["bugzilla", "url"],
        host: REDHAT_BUGZILLA,
    },
    Field {
        tool: "sandogasa-pkg-acl",
        identity: &FAS_USERNAME,
        path: &["dist-git", "username"],
        url: &[],
        host: FAS_HOST,
    },
];

/// Where a default offered for an identity came from.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// The tool's own file.
    Own,
    /// The shared file.
    Shared,
    /// Another tool's file, the one value any holds.
    Tool(&'static str),
}

/// What a `config` command offers for an identity.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// Offer this value, saying where it came from.
    Offer(String, Source),
    /// Other tools hold different values: list them, and offer none.
    Differ(Vec<(&'static str, String)>),
    /// Nothing holds it.
    Nothing,
}

/// What a `config` run got for an identity, for [`settle`].
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Answer<'a> {
    /// The value the tool's own file held before the run saved it, empty
    /// for none. The file holds the answer by the time [`settle`] is
    /// called, so it can't say.
    pub own: &'a str,
    /// The value the run got.
    pub value: &'a str,
    /// Whether the run asks about every setting again (`config --all`).
    pub all: bool,
}

impl<'a> Answer<'a> {
    /// `value`, got by a run that found `own` in the tool's file (empty
    /// for none), as [`prompt`] takes it; `all` is `config --all`.
    pub fn new(own: &'a str, value: &'a str, all: bool) -> Self {
        Self { own, value, all }
    }
}

/// What a tool keeps in its own field once [`settle`] is done.
#[derive(Debug, PartialEq, Eq)]
pub enum Kept {
    /// Nothing: the shared value serves it.
    Shared,
    /// Its own value, differing from the shared one on purpose.
    Own(String),
}

impl Choice {
    /// The value to offer, empty for none.
    pub fn value(&self) -> &str {
        match self {
            Choice::Offer(v, _) => v,
            _ => "",
        }
    }

    /// A line to print before asking, `None` when there is nothing to
    /// say: the tool's own value needs no explanation.
    pub fn note(&self, identity: &Identity) -> Option<String> {
        match self {
            Choice::Offer(_, Source::Own) | Choice::Nothing => None,
            Choice::Offer(v, Source::Shared) => Some(format!(
                "  {}: {v}, shared by the sandogasa tools.",
                identity.what
            )),
            Choice::Offer(v, Source::Tool(t)) => {
                Some(format!("  {}: {v}, as {t} has it.", identity.what))
            }
            Choice::Differ(found) => {
                let list: Vec<String> = found.iter().map(|(t, v)| format!("{t}: {v}")).collect();
                Some(format!(
                    "  The tools set up here hold different values for the {} ({}); \
                     enter the one to use.",
                    identity.what,
                    list.join(", ")
                ))
            }
        }
    }
}

/// The fields `tool` keeps, for its tests to check against its config.
pub fn fields_of(tool: &str) -> impl Iterator<Item = &'static Field> + '_ {
    FIELDS.iter().filter(move |f| f.tool == tool)
}

/// The host an identity is kept under for a service at `base_url`, as
/// the keyring names it: `https://redhat.atlassian.net/` gives
/// `redhat.atlassian.net`.
pub fn host_of(base_url: &str) -> String {
    crate::secret::SecretRef::for_url(base_url, "")
        .service()
        .to_string()
}

/// The shared value of `identity` for `host`, from the shared file over
/// `/etc/sandogasa/config.toml`; `None` when neither sets it or neither
/// can be read.
pub fn lookup(identity: &Identity, host: &str) -> Option<String> {
    lookup_in(&Dirs::here()?, identity, host)
}

/// What to offer `tool`'s `config` for `identity` at `host`, given the
/// value its own file holds (empty for none): its own value, else the
/// shared one, else the one value the other tools' files hold.
pub fn choose(identity: &Identity, host: &str, tool: &str, own: &str) -> Choice {
    match Dirs::here() {
        Some(dirs) => choose_in(&dirs, identity, host, tool, own),
        None if own.is_empty() => Choice::Nothing,
        None => Choice::Offer(own.to_string(), Source::Own),
    }
}

/// The value a tool uses: its own (`own`, empty for none), else the
/// shared one for `host`.
pub fn resolve(identity: &Identity, host: &str, own: &str) -> Option<String> {
    match own.trim() {
        "" => lookup(identity, host),
        v => Some(v.to_string()),
    }
}

/// Ask `tool`'s `config` for `identity` at `host` with `setting`, given
/// the value its own file holds (`own`, empty for none), and return the
/// answer, for the tool to save and then pass to [`settle`].
///
/// Its own value is kept unasked, as [`crate::ask`] keeps a saved one,
/// and so is the shared value when the tool has none, saying where it
/// comes from; `all` (`config --all`) asks about either. A value only
/// other tools hold is offered and asked about, and so is nothing.
pub fn prompt(
    identity: &Identity,
    host: &str,
    tool: &str,
    own: &str,
    setting: &crate::Setting<'_>,
    all: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let choice = choose(identity, host, tool, own);
    let shared = lookup(identity, host);
    prompt_with(
        identity,
        setting,
        choice,
        shared.as_deref(),
        all,
        &mut |prompt, sensitive| crate::read_line_from_terminal(prompt, sensitive),
    )
}

/// Save `answer` for `identity` at `host` as `tool`'s `config` got it,
/// and tidy up the copies:
///
/// - With no shared value, `answer` becomes it.
/// - When the shared value differs, `ask` decides (with no default)
///   whether `answer` replaces it for every tool; declined, `tool` keeps
///   `answer` as its own and the shared value stays.
/// - Each other tool's copy equal to `answer` is offered for removal
///   (default yes); one that differs is left, and said to override it.
/// - `tool`'s own copy is removed from its file, unless it keeps one: an
///   override it already held ([`Answer::own`]) and was given again
///   stays, and is asked about only with [`Answer::all`].
/// - A copy the tool needs stays in its file, or is written there, and
///   is not offered for removal: one beside a token saved in that file,
///   which is that account's, and one without which `/etc`'s file for
///   the tool would give another value.
///
/// Call it once the tool's own config is saved, with the field set, so
/// nothing moves unless that save worked. Its file keeps the field when
/// told [`Kept::Own`] and has lost it when told [`Kept::Shared`], but
/// for a copy it needs; the removal prints nothing, so the caller says
/// what its file holds afterward (it may be gone, if nothing else was in
/// it). `ask` is the prompt (question, default if any): [`ask`], or
/// [`never`] for a run that must not ask. An empty `answer` changes
/// nothing.
pub fn settle(
    identity: &Identity,
    host: &str,
    tool: &str,
    answer: &Answer<'_>,
    ask: &dyn Fn(&str, Option<bool>) -> bool,
) -> Result<Kept, Box<dyn std::error::Error>> {
    match Dirs::here() {
        Some(dirs) => settle_in(&dirs, identity, host, tool, answer, ask),
        None => Ok(Kept::Own(answer.value.to_string())),
    }
}

/// Ask a yes/no `question` for [`settle`], where Enter answers
/// `default`; with none, anything but a yes or a no asks again. No when
/// standard input is not a terminal, or ends: nothing changes unasked.
pub fn ask(question: &str, default: Option<bool>) -> bool {
    if !crate::can_ask() {
        return false;
    }
    let hint = match default {
        Some(true) => "[Y/n]",
        Some(false) => "[y/N]",
        None => "[y/n]",
    };
    let prompt = format!("{question} {hint}: ");
    loop {
        let Ok(answer) = crate::read_line_from_terminal(&prompt, false) else {
            return false;
        };
        match (answer.trim().to_ascii_lowercase().as_str(), default) {
            ("y" | "yes", _) => return true,
            ("n" | "no", _) => return false,
            (_, Some(d)) => return d,
            _ => println!("Enter y or n."),
        }
    }
}

/// Decline every question of [`settle`], for a run that must not ask.
pub fn never(_question: &str, _default: Option<bool>) -> bool {
    false
}

/// The config directories: the user's, and the system layer's.
struct Dirs {
    home: PathBuf,
    etc: PathBuf,
}

impl Dirs {
    fn here() -> Option<Self> {
        Some(Self {
            home: dirs::config_dir()?,
            etc: crate::system_root(),
        })
    }

    fn file(&self, tool: &str) -> ConfigFile {
        ConfigFile::in_dirs(&self.home, &self.etc, tool, "config.toml")
    }

    fn shared(&self) -> ConfigFile {
        self.file("sandogasa")
    }
}

/// The string at `path` in `table`, without the spaces around it, if
/// there is one and anything is left: a keyring entry is stored and
/// looked up under it, so both have to read a hand-edited file alike.
fn value_at(table: &toml::Table, path: &[&str]) -> Option<String> {
    let (last, tables) = path.split_last()?;
    let mut t = table;
    for key in tables {
        t = t.get(*key)?.as_table()?;
    }
    let v = t.get(*last)?.as_str()?.trim();
    (!v.is_empty()).then(|| v.to_string())
}

fn lookup_in(dirs: &Dirs, identity: &Identity, host: &str) -> Option<String> {
    let table = dirs.shared().read_merged().ok()??;
    value_at(&table, &[identity.table, host, identity.key])
}

/// [`prompt`], with the choice made, the shared value (`shared`), and
/// reading answers through `read`.
fn prompt_with(
    identity: &Identity,
    setting: &crate::Setting<'_>,
    choice: Choice,
    shared: Option<&str>,
    all: bool,
    read: &mut dyn FnMut(&str, bool) -> std::io::Result<String>,
) -> Result<String, Box<dyn std::error::Error>> {
    // The tool's own value differing from the shared one is kept, as an
    // override may be meant; but it may as well be an address from
    // before the shared file, so it is never kept without a word.
    if let (Choice::Offer(v, Source::Own), Some(s)) = (&choice, shared)
        && v != s
    {
        println!(
            "{}",
            wrapped(&format!(
                "  The {} here, {v}, differs from the one the sandogasa tools share, {s}; \
                 `config --all` asks which to use.",
                identity.what
            ))
        );
    }
    if let (Choice::Offer(v, Source::Shared), false) = (&choice, all) {
        println!(
            "{} {}: {v} (shared by the sandogasa tools)",
            setting.section, setting.label
        );
        return Ok(v.clone());
    }
    let review = all || !matches!(choice, Choice::Offer(_, Source::Own));
    if let (Some(note), true) = (choice.note(identity), review) {
        println!("{note}");
    }
    crate::ask_with(setting, choice.value(), review, read)
}

/// The host `field`'s tool works with: the one its URL setting names,
/// else its default; `None` for a field that takes any.
fn field_host(dirs: &Dirs, field: &Field) -> Option<String> {
    let named = (!field.url.is_empty())
        .then(|| dirs.file(field.tool).read_merged().ok().flatten())
        .flatten()
        .and_then(|t| value_at(&t, field.url));
    match named {
        Some(url) => Some(host_of(&url)),
        None if field.host.is_empty() => None,
        None => Some(field.host.to_string()),
    }
}

/// The values the tools other than `tool` hold for `identity` at `host`
/// in their own (user) files, by tool. A tool's file holds the value for
/// the one instance it works with, so one working with another host is
/// left out.
fn copies(dirs: &Dirs, identity: &Identity, host: &str, tool: &str) -> Vec<(&'static str, String)> {
    FIELDS
        .iter()
        .filter(|f| f.identity == identity && f.tool != tool)
        .filter(|f| field_host(dirs, f).is_none_or(|h| h == host))
        .filter_map(|f| Some((f.tool, own_copy(dirs, f.tool, identity)?)))
        .collect()
}

fn choose_in(dirs: &Dirs, identity: &Identity, host: &str, tool: &str, own: &str) -> Choice {
    let own = own.trim();
    if !own.is_empty() {
        return Choice::Offer(own.to_string(), Source::Own);
    }
    if let Some(v) = lookup_in(dirs, identity, host) {
        return Choice::Offer(v, Source::Shared);
    }
    let found = copies(dirs, identity, host, tool);
    match found.as_slice() {
        [] => Choice::Nothing,
        [(t, v), rest @ ..] if rest.iter().all(|(_, other)| other == v) => {
            Choice::Offer(v.clone(), Source::Tool(t))
        }
        _ => Choice::Differ(found),
    }
}

/// Set the string at `path` in `file`'s user file, keeping the rest.
fn set(file: &ConfigFile, path: &[&str], value: &str) -> Result<(), Box<dyn std::error::Error>> {
    file.edit(|doc| {
        let (last, tables) = path.split_last().expect("a path");
        let mut t = doc.as_table_mut();
        for key in tables {
            let entry = t.entry(key).or_insert_with(toml_edit::table);
            // A table written inline is kept, as a table; anything else
            // under the name is not an identity table and is replaced.
            if let Some(inline) = entry.as_inline_table() {
                *entry = toml_edit::Item::Table(inline.clone().into_table());
            } else if !entry.is_table() {
                *entry = toml_edit::table();
            }
            let table = entry.as_table_mut().expect("is a table");
            // A host's table is written whole, as [jira."host"], with no
            // empty [jira] above it.
            table.set_implicit(true);
            t = table;
        }
        t.insert(last, toml_edit::value(value));
    })
}

fn settle_in(
    dirs: &Dirs,
    identity: &Identity,
    host: &str,
    tool: &str,
    given: &Answer<'_>,
    ask: &dyn Fn(&str, Option<bool>) -> bool,
) -> Result<Kept, Box<dyn std::error::Error>> {
    let answer = given.value.trim();
    if answer.is_empty() {
        return Ok(Kept::Shared);
    }
    let shared = dirs.shared();
    let key = [identity.table, host, identity.key];
    match lookup_in(dirs, identity, host) {
        Some(v) if v == answer => {}
        None => {
            set(&shared, &key, answer)?;
            eprintln!(
                "{}",
                wrapped(&format!(
                    "Saved the {} for {host} to {}, for every sandogasa tool.",
                    identity.what,
                    shared.path().display()
                ))
            );
        }
        // An override kept before, and kept again: nothing to ask.
        Some(_) if !given.all && given.own.trim() == answer => {
            return Ok(Kept::Own(answer.to_string()));
        }
        Some(v) => {
            let question = format!(
                "Use {answer} as the {} for {host} in every sandogasa tool, replacing {v}?",
                identity.what
            );
            if !ask(&question, None) {
                eprintln!(
                    "{}",
                    wrapped(&format!(
                        "Keeping {answer} for {tool} alone; `{tool} config --all` asks again."
                    ))
                );
                return Ok(Kept::Own(answer.to_string()));
            }
            set(&shared, &key, answer)?;
            eprintln!("Saved to {}.", shared.path().display());
            if identity.keys_secrets {
                eprintln!(
                    "{}",
                    wrapped(&format!(
                        "Tokens kept in the keyring for {v} stay under that account; run \
                         `config` in the other tools that use one to enter it for {answer}."
                    ))
                );
            }
        }
    }
    for (other, value) in copies(dirs, identity, host, tool) {
        if value != answer {
            eprintln!(
                "{}",
                wrapped(&format!(
                    "{other} keeps its own {} ({value}), which it uses instead.",
                    identity.what
                ))
            );
            continue;
        }
        if needs_copy(dirs, other, identity, answer) {
            continue;
        }
        let question =
            format!("Remove the copy in {other}'s config, now that the shared file holds it?");
        if ask(&question, Some(true)) {
            remove_field(dirs, other, identity)?;
        }
    }
    // Not reported: the caller has just saved the tool's file, and says
    // what it holds once this returns.
    let own = own_copy(dirs, tool, identity);
    if needs_copy(dirs, tool, identity, answer) {
        if own.is_none()
            && let Some(field) = fields_of(tool).find(|f| f.identity == identity)
        {
            set(&dirs.file(tool), field.path, answer)?;
        }
    } else if own.is_some() {
        remove_field(dirs, tool, identity)?;
    }
    Ok(Kept::Shared)
}

/// The value `tool` keeps for `identity` in its own user file.
fn own_copy(dirs: &Dirs, tool: &str, identity: &Identity) -> Option<String> {
    let field = fields_of(tool).find(|f| f.identity == identity)?;
    let table = crate::read_optional_table(dirs.file(tool).path()).ok()??;
    value_at(&table, field.path)
}

/// Whether `tool`'s own user file has to hold `value` for `identity`,
/// though the shared file does too: a token saved in that file, as
/// without a keyring, is that account's, and the shared value can change
/// later; and `/etc`'s file for the tool, read before the shared one,
/// may give another.
fn needs_copy(dirs: &Dirs, tool: &str, identity: &Identity, value: &str) -> bool {
    let in_etc = || {
        let field = fields_of(tool).find(|f| f.identity == identity)?;
        let file = dirs.file(tool);
        let table = crate::read_optional_table(file.system_path.as_deref()?).ok()??;
        value_at(&table, field.path)
    };
    token_in_file(dirs, tool, identity) || in_etc().is_some_and(|v| v != value)
}

/// Whether `tool`'s own user file holds the token that belongs to its
/// account of `identity`: the `access_token` beside the field. False
/// for an identity that no secret is kept per account of.
fn token_in_file(dirs: &Dirs, tool: &str, identity: &Identity) -> bool {
    let token = || {
        let field = fields_of(tool).find(|f| f.identity == identity)?;
        let table = crate::read_optional_table(dirs.file(tool).path()).ok()??;
        let (_, tables) = field.path.split_last()?;
        value_at(&table, &[tables, &["access_token"]].concat())
    };
    identity.keys_secrets && token().is_some_and(|t| t != crate::secret::OFF)
}

/// Remove `tool`'s copy of `identity` from its user file, if it keeps one.
fn remove_field(
    dirs: &Dirs,
    tool: &str,
    identity: &Identity,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(field) = fields_of(tool).find(|f| f.identity == identity) {
        dirs.file(tool).remove_path(field.path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const HOST: &str = "redhat.atlassian.net";

    fn dirs() -> (tempfile::TempDir, Dirs) {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            home: tmp.path().join("home"),
            etc: tmp.path().join("etc"),
        };
        (tmp, dirs)
    }

    fn write(root: &Path, tool: &str, text: &str) {
        std::fs::create_dir_all(root.join(tool)).unwrap();
        std::fs::write(root.join(tool).join("config.toml"), text).unwrap();
    }

    fn read(root: &Path, tool: &str) -> String {
        std::fs::read_to_string(root.join(tool).join("config.toml")).unwrap_or_default()
    }

    fn shared(email: &str) -> String {
        format!("[jira.\"redhat.atlassian.net\"]\nemail = \"{email}\"\n")
    }

    #[test]
    fn the_host_is_the_keyring_service() {
        assert_eq!(host_of("https://redhat.atlassian.net/"), HOST);
        assert_eq!(host_of("https://Jira.Example:8443/x"), "jira.example:8443");
    }

    #[test]
    fn a_field_writes_its_own_path() {
        let f = fields_of("sandogasa-pkg-acl").next().unwrap();
        let t: toml::Table = toml::from_str(&f.toml("me")).unwrap();
        assert_eq!(value_at(&t, f.path).as_deref(), Some("me"));
    }

    #[test]
    fn fields_are_sorted_by_tool() {
        let tools: Vec<&str> = FIELDS.iter().map(|f| f.tool).collect();
        assert!(tools.is_sorted(), "{tools:?}");
        assert_eq!(fields_of("cpu-sig-tracker").count(), 1);
        assert_eq!(fields_of("ebranch").count(), 2);
        assert_eq!(fields_of("dbranch").count(), 0);
    }

    #[test]
    fn the_shared_value_comes_from_the_user_file_over_etc() {
        let (_tmp, d) = dirs();
        assert_eq!(lookup_in(&d, &JIRA_EMAIL, HOST), None);
        write(&d.etc, "sandogasa", &shared("etc@example.com"));
        assert_eq!(
            lookup_in(&d, &JIRA_EMAIL, HOST).as_deref(),
            Some("etc@example.com")
        );
        write(&d.home, "sandogasa", &shared("me@example.com"));
        assert_eq!(
            lookup_in(&d, &JIRA_EMAIL, HOST).as_deref(),
            Some("me@example.com")
        );
        assert_eq!(lookup_in(&d, &JIRA_EMAIL, "other.atlassian.net"), None);
    }

    /// `config` stores a token under the email this gives, and a run
    /// looks it up under the same one.
    #[test]
    fn a_shared_value_edited_by_hand_is_read_without_the_spaces_around_it() {
        let (_tmp, d) = dirs();
        write(&d.home, "sandogasa", &shared(" me@example.com "));
        assert_eq!(
            lookup_in(&d, &JIRA_EMAIL, HOST).as_deref(),
            Some("me@example.com")
        );
        assert_eq!(
            choose_in(&d, &JIRA_EMAIL, HOST, "cbspkg", ""),
            Choice::Offer("me@example.com".into(), Source::Shared)
        );
        write(&d.home, "sandogasa", &shared(" "));
        assert_eq!(lookup_in(&d, &JIRA_EMAIL, HOST), None);
    }

    #[test]
    fn the_offer_is_the_own_value_then_the_shared_then_another_tools() {
        let (_tmp, d) = dirs();
        assert_eq!(
            choose_in(&d, &JIRA_EMAIL, HOST, "cbspkg", ""),
            Choice::Nothing
        );
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"tool@example.com\"\n",
        );
        let from_tool = choose_in(&d, &JIRA_EMAIL, HOST, "cbspkg", "");
        assert_eq!(
            from_tool,
            Choice::Offer("tool@example.com".into(), Source::Tool("cpu-sig-tracker"))
        );
        assert_eq!(from_tool.value(), "tool@example.com");
        let note = from_tool.note(&JIRA_EMAIL).unwrap();
        assert!(note.contains("as cpu-sig-tracker has it"), "{note}");
        // A tool's own copy is never offered back to it as another's.
        assert_eq!(
            choose_in(&d, &JIRA_EMAIL, HOST, "cpu-sig-tracker", ""),
            Choice::Nothing
        );
        write(&d.home, "sandogasa", &shared("shared@example.com"));
        let from_shared = choose_in(&d, &JIRA_EMAIL, HOST, "cbspkg", "");
        assert_eq!(
            from_shared,
            Choice::Offer("shared@example.com".into(), Source::Shared)
        );
        let note = from_shared.note(&JIRA_EMAIL).unwrap();
        assert!(note.contains("shared by the sandogasa tools"), "{note}");
        let own = choose_in(&d, &JIRA_EMAIL, HOST, "cbspkg", "own@example.com");
        assert_eq!(own, Choice::Offer("own@example.com".into(), Source::Own));
        assert_eq!(own.note(&JIRA_EMAIL), None);
    }

    #[test]
    fn differing_values_are_listed_and_none_is_offered() {
        let differ = Choice::Differ(vec![
            ("a", "x@example.com".into()),
            ("b", "y@example.com".into()),
        ]);
        assert_eq!(differ.value(), "");
        let note = differ.note(&JIRA_EMAIL).unwrap();
        assert!(
            note.contains("(a: x@example.com, b: y@example.com)"),
            "{note}"
        );
        assert_eq!(Choice::Nothing.value(), "");
        assert_eq!(Choice::Nothing.note(&JIRA_EMAIL), None);
    }

    #[test]
    fn a_first_answer_becomes_the_shared_value_and_leaves_the_tools_file() {
        let (_tmp, d) = dirs();
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"me@example.com\"\n\n[checkouts]\nroot = \"/src\"\n",
        );
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cpu-sig-tracker",
            &Answer::new("", "me@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert_eq!(kept, Kept::Shared);
        assert_eq!(read(&d.home, "sandogasa"), shared("me@example.com"));
        let tool = read(&d.home, "cpu-sig-tracker");
        assert!(!tool.contains("email"), "{tool}");
        assert!(tool.contains("root = \"/src\""), "{tool}");
    }

    /// Without a keyring the token is in the tool's own file, where the
    /// email has to stay with it: another tool's `config` can replace
    /// the shared one (#487).
    #[test]
    fn an_email_stays_beside_a_token_in_the_tools_file() {
        let (_tmp, d) = dirs();
        let pair = "[jira]\nemail = \"me@example.com\"\naccess_token = \"tok\"\n";
        let settle = |tool: &str, answer: &str, yes: bool| {
            settle_in(
                &d,
                &JIRA_EMAIL,
                HOST,
                tool,
                &Answer::new("", answer, false),
                &|q, _| {
                    assert!(yes, "asked {q}");
                    assert!(q.contains("replacing"), "{q}");
                    true
                },
            )
            .unwrap()
        };
        write(&d.home, "cpu-sig-tracker", pair);
        assert_eq!(
            settle("cpu-sig-tracker", "me@example.com", false),
            Kept::Shared
        );
        assert_eq!(read(&d.home, "sandogasa"), shared("me@example.com"));
        assert_eq!(read(&d.home, "cpu-sig-tracker"), pair);
        // Another tool neither offers to remove that copy, nor changes
        // it when it replaces the shared email.
        settle("centos-contribute", "me@example.com", false);
        settle("centos-contribute", "ci@example.com", true);
        assert_eq!(read(&d.home, "sandogasa"), shared("ci@example.com"));
        assert_eq!(read(&d.home, "cpu-sig-tracker"), pair);
        // A token saved before the email was kept beside it gets it.
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\naccess_token = \"tok\"\n",
        );
        settle("cpu-sig-tracker", "ci@example.com", false);
        let file = read(&d.home, "cpu-sig-tracker");
        assert!(file.contains("email = \"ci@example.com\""), "{file}");
        assert!(file.contains("access_token = \"tok\""), "{file}");
        // Turned off, or in the keyring, there is no token to go with.
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"ci@example.com\"\naccess_token = \"-\"\n",
        );
        settle("cpu-sig-tracker", "ci@example.com", false);
        assert!(!read(&d.home, "cpu-sig-tracker").contains("email"));
    }

    /// `/etc`'s value for the tool is read before the shared one, so the
    /// tool's own copy is what keeps the person's in use (#487).
    #[test]
    fn a_value_stays_in_the_tools_file_over_another_in_etc() {
        let (_tmp, d) = dirs();
        let own = "[jira]\nemail = \"me@example.com\"\n";
        write(
            &d.etc,
            "cpu-sig-tracker",
            "[jira]\nemail = \"svc@example.com\"\n",
        );
        write(&d.home, "cpu-sig-tracker", own);
        for tool in ["cpu-sig-tracker", "centos-contribute"] {
            settle_in(
                &d,
                &JIRA_EMAIL,
                HOST,
                tool,
                &Answer::new("", "me@example.com", false),
                &|q, _| panic!("asked {q}"),
            )
            .unwrap();
            assert_eq!(read(&d.home, "sandogasa"), shared("me@example.com"));
            assert_eq!(read(&d.home, "cpu-sig-tracker"), own, "{tool}");
        }
        // The same value there needs no copy.
        write(&d.etc, "cpu-sig-tracker", own);
        settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cpu-sig-tracker",
            &Answer::new("", "me@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert!(!d.home.join("cpu-sig-tracker/config.toml").exists());
    }

    #[test]
    fn an_answer_matching_etc_writes_nothing() {
        let (_tmp, d) = dirs();
        write(&d.etc, "sandogasa", &shared("me@example.com"));
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "me@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert_eq!(kept, Kept::Shared);
        assert!(!d.home.join("sandogasa/config.toml").exists());
    }

    #[test]
    fn a_different_answer_replaces_the_shared_value_or_stays_the_tools_own() {
        let (_tmp, d) = dirs();
        write(&d.home, "sandogasa", &shared("old@example.com"));
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "new@example.com", false),
            &|q, default| {
                assert!(q.contains("replacing old@example.com"), "{q}");
                assert_eq!(default, None);
                false
            },
        )
        .unwrap();
        assert_eq!(kept, Kept::Own("new@example.com".into()));
        assert_eq!(read(&d.home, "sandogasa"), shared("old@example.com"));
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "new@example.com", false),
            &|_, _| true,
        )
        .unwrap();
        assert_eq!(kept, Kept::Shared);
        assert_eq!(read(&d.home, "sandogasa"), shared("new@example.com"));
        // Nothing answered, nothing changed.
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "", false),
            &|q, _| panic!("{q}"),
        );
        assert_eq!(kept.unwrap(), Kept::Shared);
        assert_eq!(read(&d.home, "sandogasa"), shared("new@example.com"));
    }

    #[test]
    fn an_inline_table_in_the_shared_file_is_kept() {
        let (_tmp, d) = dirs();
        write(
            &d.home,
            "sandogasa",
            "jira = { \"a.example\" = { email = \"x@a.example\" } }\n",
        );
        settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "me@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert_eq!(
            lookup_in(&d, &JIRA_EMAIL, "a.example").as_deref(),
            Some("x@a.example")
        );
        assert_eq!(
            lookup_in(&d, &JIRA_EMAIL, HOST).as_deref(),
            Some("me@example.com")
        );
    }

    /// A tool saves its file before it settles, so its file holds the
    /// answer by then, new or not: only what it held before tells an
    /// override from an email just typed (#488).
    #[test]
    fn a_new_answer_already_in_the_tools_file_is_still_asked_about() {
        let saved = "[jira]\nemail = \"new@example.com\"\n";
        for own in ["", "me@example.com", "older@example.com"] {
            for yes in [true, false] {
                let (_tmp, d) = dirs();
                write(&d.home, "sandogasa", &shared("me@example.com"));
                write(&d.home, "cpu-sig-tracker", saved);
                let asked = std::cell::Cell::new(0);
                let kept = settle_in(
                    &d,
                    &JIRA_EMAIL,
                    HOST,
                    "cpu-sig-tracker",
                    &Answer::new(own, "new@example.com", false),
                    &|q, _| {
                        assert!(q.contains("replacing me@example.com"), "{q}");
                        asked.set(asked.get() + 1);
                        yes
                    },
                )
                .unwrap();
                assert_eq!(asked.get(), 1, "own {own:?}");
                let tool = read(&d.home, "cpu-sig-tracker");
                if yes {
                    assert_eq!(kept, Kept::Shared);
                    assert_eq!(read(&d.home, "sandogasa"), shared("new@example.com"));
                    assert_eq!(tool, "");
                } else {
                    assert_eq!(kept, Kept::Own("new@example.com".into()));
                    assert_eq!(read(&d.home, "sandogasa"), shared("me@example.com"));
                    assert_eq!(tool, saved);
                }
            }
        }
    }

    #[test]
    fn an_override_given_again_is_kept_unasked() {
        let (_tmp, d) = dirs();
        write(&d.home, "sandogasa", &shared("me@example.com"));
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"work@example.com\"\n",
        );
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cpu-sig-tracker",
            &Answer::new("work@example.com", "work@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert_eq!(kept, Kept::Own("work@example.com".into()));
        assert!(read(&d.home, "cpu-sig-tracker").contains("work@example.com"));
    }

    /// `config --all` goes over every setting, so it asks about an
    /// override too, as [`prompt`] says it does (#488).
    #[test]
    fn an_override_is_asked_about_with_all() {
        let (_tmp, d) = dirs();
        write(&d.home, "sandogasa", &shared("me@example.com"));
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"work@example.com\"\n",
        );
        let kept = settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cpu-sig-tracker",
            &Answer::new("work@example.com", "work@example.com", true),
            &|q, _| q.contains("replacing me@example.com"),
        );
        assert_eq!(kept.unwrap(), Kept::Shared);
        assert_eq!(read(&d.home, "sandogasa"), shared("work@example.com"));
        assert!(!read(&d.home, "cpu-sig-tracker").contains("email"));
    }

    #[test]
    fn another_tools_equal_copy_is_offered_for_removal_and_a_different_one_kept() {
        let (_tmp, d) = dirs();
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"me@example.com\"\n",
        );
        let asked = std::cell::Cell::new(0);
        settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "me@example.com", false),
            &|q, _| {
                assert!(q.contains("cpu-sig-tracker's config"), "{q}");
                asked.set(asked.get() + 1);
                false
            },
        )
        .unwrap();
        assert_eq!(asked.get(), 1);
        assert!(read(&d.home, "cpu-sig-tracker").contains("me@example.com"));
        settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "me@example.com", false),
            &|_, _| true,
        )
        .unwrap();
        // The file held nothing else, so it is gone.
        assert!(!d.home.join("cpu-sig-tracker/config.toml").exists());
        // A copy that differs overrides the shared value: left, unasked.
        write(
            &d.home,
            "cpu-sig-tracker",
            "[jira]\nemail = \"work@example.com\"\n",
        );
        settle_in(
            &d,
            &JIRA_EMAIL,
            HOST,
            "cbspkg",
            &Answer::new("", "me@example.com", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert!(read(&d.home, "cpu-sig-tracker").contains("work@example.com"));
    }

    /// A tool working with another Bugzilla holds that one's email: it
    /// is neither offered nor tidied away for Red Hat's.
    #[test]
    fn a_copy_for_another_host_is_left_out() {
        let (_tmp, d) = dirs();
        write(
            &d.home,
            "poi-tracker",
            "[bugzilla]\nemail = \"fusion@example.com\"\n\
             url = \"https://bugzilla.rpmfusion.org\"\n",
        );
        write(
            &d.home,
            "ebranch",
            "[bugzilla]\nemail = \"me@example.com\"\n",
        );
        let choice = choose_in(
            &d,
            &BUGZILLA_EMAIL,
            REDHAT_BUGZILLA,
            "fedora-cve-triage",
            "",
        );
        assert_eq!(
            choice,
            Choice::Offer("me@example.com".into(), Source::Tool("ebranch"))
        );
        assert_eq!(
            choose_in(
                &d,
                &BUGZILLA_EMAIL,
                "bugzilla.rpmfusion.org",
                "fedora-cve-triage",
                ""
            ),
            Choice::Offer("fusion@example.com".into(), Source::Tool("poi-tracker"))
        );
        settle_in(
            &d,
            &BUGZILLA_EMAIL,
            REDHAT_BUGZILLA,
            "fedora-cve-triage",
            &Answer::new("", "me@example.com", false),
            &|q, _| {
                assert!(q.contains("ebranch's config"), "{q}");
                true
            },
        )
        .unwrap();
        assert!(!d.home.join("ebranch/config.toml").exists());
        assert!(read(&d.home, "poi-tracker").contains("fusion@example.com"));
        // The Fedora account is kept under its own host.
        write(
            &d.home,
            "sandogasa-pkg-acl",
            "[dist-git]\nusername = \"someone\"\n",
        );
        assert_eq!(
            choose_in(&d, &FAS_USERNAME, FAS_HOST, "ebranch", "").value(),
            "someone"
        );
    }

    fn setting() -> crate::Setting<'static> {
        crate::Setting::new("Bugzilla", "email")
    }

    /// Answers `answers` in turn, failing the test past the last.
    fn answering(
        answers: &'static [&'static str],
    ) -> impl FnMut(&str, bool) -> std::io::Result<String> {
        let mut left = answers.iter().copied();
        move |prompt, _| {
            Ok(left
                .next()
                .unwrap_or_else(|| panic!("asked {prompt}"))
                .into())
        }
    }

    #[test]
    fn a_kept_or_shared_value_is_not_asked_about_on_a_plain_run() {
        let own = Choice::Offer("own@example.com".into(), Source::Own);
        let answer = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            own,
            None,
            false,
            &mut answering(&[]),
        );
        assert_eq!(answer.unwrap(), "own@example.com");
        let shared = Choice::Offer("shared@example.com".into(), Source::Shared);
        let answer = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            shared,
            None,
            false,
            &mut answering(&[]),
        );
        assert_eq!(answer.unwrap(), "shared@example.com");
        // --all asks, Enter keeping it.
        let shared = Choice::Offer("shared@example.com".into(), Source::Shared);
        let answer = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            shared,
            None,
            true,
            &mut answering(&[""]),
        );
        assert_eq!(answer.unwrap(), "shared@example.com");
    }

    #[test]
    fn another_tools_value_or_none_is_asked_about() {
        let tool = Choice::Offer("tool@example.com".into(), Source::Tool("ebranch"));
        let answer = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            tool,
            None,
            false,
            &mut answering(&[""]),
        );
        assert_eq!(answer.unwrap(), "tool@example.com");
        let differ = Choice::Differ(vec![("a", "x@example.com".into())]);
        let answer = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            differ,
            None,
            false,
            &mut answering(&["new@example.com"]),
        );
        assert_eq!(answer.unwrap(), "new@example.com");
    }

    #[test]
    fn a_question_with_no_default_is_asked_until_answered() {
        use crate::test_support::Answers;
        let answers = Answers::new(&["", "maybe", " Yes "]);
        assert!(ask("Replace it?", None));
        assert_eq!(answers.asked(), ["Replace it? [y/n]: "; 3]);
        let _answers = Answers::new(&["", "n", "", "x", "y"]);
        assert!(!ask("Replace it?", None));
        assert!(ask("Remove it?", Some(true)));
        assert!(!ask("Remove it?", Some(false)));
        assert!(ask("Remove it?", Some(false)));
        // Input ended: no, whatever the default.
        assert!(!ask("Replace it?", None));
        assert!(!ask("Remove it?", Some(true)));
        assert!(!never("Remove it?", Some(true)));
    }

    #[test]
    fn a_tools_own_value_comes_before_the_shared_one() {
        assert_eq!(
            resolve(&BUGZILLA_EMAIL, "no-such-host.invalid", " own@example.com "),
            Some("own@example.com".into())
        );
    }

    /// A tool's own value differing from the shared one is still kept
    /// unasked on a plain run (with a note), and asked about with --all.
    #[test]
    fn a_differing_own_value_is_kept_and_asked_about_with_all() {
        let own = || Choice::Offer("old@example.com".into(), Source::Own);
        let shared = Some("new@example.com");
        let kept = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            own(),
            shared,
            false,
            &mut answering(&[]),
        );
        assert_eq!(kept.unwrap(), "old@example.com");
        let asked = prompt_with(
            &BUGZILLA_EMAIL,
            &setting(),
            own(),
            shared,
            true,
            &mut answering(&["new@example.com"]),
        );
        assert_eq!(asked.unwrap(), "new@example.com");
    }

    /// Whitespace is no value: not offered as the tool's own, and not
    /// saved as the shared one.
    #[test]
    fn a_blank_value_is_none() {
        let (_tmp, d) = dirs();
        assert_eq!(
            choose_in(&d, &FAS_USERNAME, FAS_HOST, "ebranch", " "),
            Choice::Nothing
        );
        settle_in(
            &d,
            &FAS_USERNAME,
            FAS_HOST,
            "ebranch",
            &Answer::new("", "  ", false),
            &|q, _| panic!("asked {q}"),
        )
        .unwrap();
        assert!(!d.home.join("sandogasa/config.toml").exists());
    }
}
