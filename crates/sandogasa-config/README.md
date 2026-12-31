# sandogasa-config

Shared config file management and interactive prompting for sandogasa CLI tools.

## Features

- **ConfigFile** — load and save TOML config files at
  `~/.config/{tool}/config.toml`, generic over any `Serialize`/`Deserialize`
  type. Reads are layered: an optional system-wide
  `/etc/{tool}/config.toml` is merged beneath the user file (the
  user file wins per key, recursively for tables; command-line
  flags override both). `save` only ever writes the user file.
  `read_merged` exposes the raw merged TOML for generic
  inspection (the flag-defaults lookup uses it). `save` lays the
  struct over what the user file already holds, so a table it does
  not model — a hand-written `[defaults]` — and comments on untouched
  keys survive a `config` command. A `config` command loads with
  `load_user`, the user file alone, so a value shipped in `/etc` is not
  copied into the user file when it saves. Either layer may
  be absent, and the system layer alone is enough — `load`
  succeeds from `/etc` with no user file present. `SANDOGASA_ETC`
  points the system layer at another root, so a config a repository
  ships under `configs/<tool>/` can be tried beneath the real user
  file before it is installed (`SANDOGASA_ETC=$PWD/configs`).
- **system_data_root** — the root of the system data layer, for
  files a package installs beside a tool rather than its config:
  `/usr/share`, or `$SANDOGASA_DATADIR` when set (an empty value counts
  as unset).
- **try_for_tool_file** — the same layered pair for a file other than
  `config.toml`, e.g. a run profile a package ships under
  `/etc/{tool}/` while users override it per key in `~/.config/{tool}/`.
- **Permissions apply to the user file only** — 700 on its
  directory, 600 on the file, corrected in place on read. The
  system file is read as-is, with no mode check, so a packaged
  `root:root 0644` is fine: the system layer is for shared,
  non-secret settings, with credentials left to the per-user file
  (or an environment variable), where the 600 enforcement applies.
- **secret** — secrets in the desktop keyring rather than the config
  file, through libsecret's `secret-tool`. An entry stands for the
  service it unlocks, not the tool, with attributes `application
  sandogasa`, `service <API host>` and, when a service needs one,
  `account <who>` (`SecretRef`), so every tool talking to gitlab.com
  reads one GitLab token. `resolve` finds a secret in the environment,
  then the keyring, then the config file; `keep` / `keep_for_file`
  store one in the keyring and say where it went, falling back to the
  file when there is no keyring to use. `SecretStore` is the seam:
  `SecretTool` for real use, `MemoryStore` for tests that must not
  touch the user's keyring. `ConfigFile::remove` takes a moved secret
  out of the file, which `save` alone never does. `ConfigSecret` is a
  `config` command's whole round trip for a tool with one secret kept
  as `[table] key`: `saved` gives the value to offer from the user's
  file and the keyring, and `save` stores the answer. `NoKeyring`,
  like `MemoryStore`, is for tests: a keyring that cannot be used.
- **identity** — who the person running the tools is, kept once for
  every tool in `~/.config/sandogasa/config.toml` over
  `/etc/sandogasa/config.toml`, per service host as the keyring keys
  secrets (`[jira."redhat.atlassian.net"] email = …`): the Jira email,
  the Bugzilla email and the Fedora account (`JIRA_EMAIL`,
  `BUGZILLA_EMAIL`, `FAS_USERNAME`). `resolve` gives the tool's own
  value, else the shared one (`lookup`). A `config` command asks with
  `prompt`, offering what `choose` gives (the tool's own value, else the
  shared one, else the one other tools' files hold, with a note saying
  where it came from), then `settle`s the answer: saved to the shared
  file, asking before replacing a different shared value (declined, the
  tool keeps it as its own, asked about again only with `--all`), and
  before removing other tools' equal copies. `Answer` carries what
  `settle` needs of the run, and `ask` is the prompt. A Jira token saved in a tool's file, as without a keyring,
  keeps its email beside it there, and so does a value that differs from
  the one in `/etc`'s file for the tool. `FIELDS` lists where each tool keeps each identity, as
  `secret::USERS` lists who keeps each secret; each tool checks its
  entries against its config struct through `fields_of`.
- **jira_login** — the login for a Jira on Atlassian Cloud, as Red
  Hat's is (`on_cloud`), which takes a token only with the email of its
  account. `cloud` gives the email and token to send (`Login`), from
  `JIRA_EMAIL` and `JIRA_TOKEN` (`FromEnv`), the email a tool has saved,
  the keyring and the tool's config file: `JIRA_TOKEN` counts only
  beside `JIRA_EMAIL`, the keyring's token only from the entry of the
  email in use (`token_entry`), and the file's only for the email in the
  same file (`FileToken`, the user's or `/etc`'s), or for the shared one
  when that file has none. `JIRA_EMAIL` naming the saved email in another case, or with
  spaces around it, is the saved account. A token found and left out is
  in `Login::unused`, and `Login::warnings` says of each why, and what
  to set. The variables are for the one run, and nothing saves them.
- **prompt_field** — prompt the user for a config value with support for
  sensitive (hidden) input and optional sync validation.
  `prompt_optional_field` and `prompt_optional_field_validated` take
  an empty answer as "none". All of them apply ^H and DEL characters
  that reach them as erases, for terminals whose backspace sends the
  one the tty does not erase on.
- **Setting** and **ask** — the way a `config` command asks for each
  setting. A `Setting` names it and says whether it is sensitive
  (hidden, and a saved value is never shown), optional, what hint to
  print first, and how to validate it. `ask(setting, saved, review)`
  keeps a saved value without asking; asks for a missing one; reports
  a saved value its validator refuses and asks again; and with
  `review`, asks with the saved value as the default, where an empty
  answer keeps it, an answer replaces it, and `-` clears an optional
  one (unless the validator accepts a lone `-`).
- **validate_email** — basic email address validation for config
  fields; spaces, control characters and a lone `-` are refused.
- **test_support** (the `test-support` feature, for other crates'
  tests) — `EnvGuard` sets environment variables for its lifetime and
  moves the system config layer along with a moved home; `Answers`
  scripts the answers to `ask` and the other prompts on the calling
  thread; `install_stand_in` writes an executable stand-in for an
  external CLI from a child process, so running it cannot fail with
  "Text file busy" while another test thread starts a process.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
