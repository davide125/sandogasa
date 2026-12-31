// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Config file (`~/.config/cpu-sig-tracker/config.toml`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    pub gitlab: Option<GitlabConfig>,
    pub jira: Option<JiraConfig>,
    /// `[nvd]`: an API key lifts NVD's pace from one request per 6 s to
    /// one per 0.6 s, for the CVE lookups of `jira`, `file-issue` and
    /// `status --refresh`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nvd: Option<NvdConfig>,
    /// Where `import` looks for, and clones, package checkouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkouts: Option<CheckoutsConfig>,
}

/// Directories holding one checkout per package (`<dir>/<package>`);
/// `~/` at the start is the home directory.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CheckoutsConfig {
    /// Proposed Updates repos (default:
    /// `~/src/centos/proposed_updates/rpms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_updates: Option<String>,
    /// AlmaLinux's rpms repos (default: `~/src/almalinux/rpms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub almalinux: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GitlabConfig {
    /// Empty when the token is in the keyring (#79).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access_token: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct NvdConfig {
    /// Empty when there is none, or when it is in the keyring (#79);
    /// `-` (`sandogasa_config::secret::OFF`) when it is turned off for
    /// this tool, which is never sent to NVD.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JiraConfig {
    /// The Atlassian account the token belongs to, sent with it as
    /// basic auth — what an Atlassian Cloud site wants. Absent, the
    /// token is sent as a bearer, which is a self-hosted Jira's
    /// personal access token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The API token (Cloud) or personal access token (self-hosted);
    /// empty when it is in the keyring (#79).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub access_token: String,
}

/// The Jira account email: the tool's own, else the one shared by the
/// sandogasa tools for this Jira site (#259). None for a token the
/// keyring keeps without an account: a self-hosted Jira's personal
/// access token, sent alone as a bearer.
///
/// The keyring finds an entry by the attributes asked for, so a lookup
/// without an account also finds the shared email's own entry: that one
/// is looked for first, and only an entry it does not account for
/// counts as a token kept without one.
pub fn jira_email(jira: Option<&JiraConfig>) -> Option<String> {
    let own = jira.and_then(|j| j.email.as_deref()).map(str::trim);
    let own = own.filter(|e| !e.is_empty()).map(str::to_string);
    own.or_else(|| {
        let shared = sandogasa_config::identity::lookup(
            &sandogasa_config::identity::JIRA_EMAIL,
            &jira_host(),
        )?;
        let keyring = crate::secrets::keyring();
        let kept = |email: Option<&str>| {
            matches!(keyring.lookup(&crate::secrets::jira(email)), Ok(Some(_)))
        };
        (kept(Some(&shared)) || !kept(None)).then_some(shared)
    })
}

/// The Jira site's host, which the shared email and the keyring's token
/// are kept under.
pub fn jira_host() -> String {
    sandogasa_config::identity::host_of(&crate::utils::jira_base())
}

pub fn config_file() -> sandogasa_config::ConfigFile {
    sandogasa_config::ConfigFile::for_tool("cpu-sig-tracker")
}

pub fn load() -> Result<Config, Box<dyn std::error::Error>> {
    config_file().load()
}

pub fn config_path() -> std::path::PathBuf {
    config_file().path().to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jira_config_reads_with_and_without_an_email() {
        // Written before the tracker moved to Atlassian Cloud: a bare
        // token, still a valid file.
        let old: Config = toml::from_str("[jira]\naccess_token = \"pat\"\n").unwrap();
        let jira = old.jira.unwrap();
        assert_eq!(jira.email, None);
        assert_eq!(jira.access_token, "pat");
        let new: Config =
            toml::from_str("[jira]\nemail = \"me@example.com\"\naccess_token = \"tok\"\n").unwrap();
        assert_eq!(new.jira.unwrap().email.as_deref(), Some("me@example.com"));
    }
}
