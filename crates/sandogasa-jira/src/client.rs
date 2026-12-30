// SPDX-License-Identifier: Apache-2.0 OR MIT

use reqwest::Client;

use crate::models::{
    Comment, CreatedIssue, FieldMeta, FiledBetween, Issue, Myself, NewIssue, Version,
};

/// The windows [`JiraClient::filed_between`] looks for neighbors in, as
/// how far to either side of the key and in what steps: at most 81 keys
/// a query, sampled more thinly the wider it gets.
const NEIGHBOR_WINDOWS: [(u64, u64); 4] = [(25, 1), (150, 4), (600, 15), (1500, 40)];

/// Minimal JIRA REST v2 client.
///
/// Configured with a base URL like `https://redhat.atlassian.net`.
/// Public issues work anonymously. For anything else, an Atlassian
/// Cloud site takes an API token from
/// <https://id.atlassian.com/manage-profile/security/api-tokens>
/// beside the account's email, as basic auth
/// ([`with_api_token`](Self::with_api_token)) — through Atlassian's
/// API gateway rather than the site itself, since a scoped token is
/// honored only there: [`cloud_id`] reads the site's tenant id and
/// [`gateway_url`] turns it into the base URL. A self-hosted Jira
/// takes a personal access token as a bearer
/// ([`with_api_key`](Self::with_api_key)). Give a Cloud site its own
/// host, not a redirecting alias: an `Authorization` header does not
/// survive a redirect to another host.
pub struct JiraClient {
    base_url: String,
    client: Client,
    auth: Option<Auth>,
}

/// Why [`JiraClient::try_create_issue`] answered no issue, by what the
/// request may have left behind. An issue cannot be taken back, so
/// whoever files again after an error has to know whether the first
/// request went through.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CreateError {
    /// Nothing was filed: no connection could be made, or Jira answered
    /// that it does not take the request (a 4xx status but 408), with
    /// its own complaint.
    NotFiled(String),
    /// The request was sent and what became of it is not known: no
    /// answer came, or a server error or a timeout did (a 5xx status, or
    /// 408), which a gateway also answers with while Jira is still at
    /// work.
    Unknown(String),
    /// Jira filed the issue, and the answer carrying its key could not
    /// be read.
    Filed(String),
}

impl CreateError {
    /// Whether the issue may exist all the same: true for every error
    /// but [`Self::NotFiled`].
    pub fn may_have_filed(&self) -> bool {
        !matches!(self, Self::NotFiled(_))
    }
}

impl std::fmt::Display for CreateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::NotFiled(why) | Self::Unknown(why) | Self::Filed(why)) = self;
        f.write_str(why)
    }
}

impl std::error::Error for CreateError {}

/// How requests are authenticated.
enum Auth {
    /// A self-hosted Jira's personal access token.
    Bearer(String),
    /// An Atlassian Cloud API token, sent as basic auth with the
    /// account's email.
    Basic { email: String, token: String },
}

impl JiraClient {
    /// Construct a new client. The base URL should NOT include the
    /// `/rest/api/2` path — that's added by each endpoint.
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            client: build_http_client(),
            auth: None,
        }
    }

    /// Attach a self-hosted Jira's personal access token, sent as a
    /// bearer. An Atlassian Cloud site ignores an API token sent this
    /// way; use [`with_api_token`](Self::with_api_token) there.
    ///
    /// Errors if the base URL is not https, so a token cannot be put
    /// on the wire in cleartext; loopback is allowed, for tests.
    pub fn with_api_key(mut self, key: String) -> Result<Self, String> {
        sandogasa_cli::ensure_secure_url(&self.base_url)?;
        self.auth = Some(Auth::Bearer(key));
        Ok(self)
    }

    /// Attach an Atlassian Cloud API token with the account's email,
    /// sent as basic auth. Build the client on [`gateway_url`] for
    /// this: the site host ignores a scoped token. A scoped token
    /// needs `read:jira-user` for [`myself`](Self::myself) and
    /// `read:jira-work` for issues.
    ///
    /// Errors if the base URL is not https, as [`Self::with_api_key`]
    /// does and for the same reason.
    pub fn with_api_token(mut self, email: String, token: String) -> Result<Self, String> {
        sandogasa_cli::ensure_secure_url(&self.base_url)?;
        self.auth = Some(Auth::Basic { email, token });
        Ok(self)
    }

    /// A client for the Jira at `site`, logged in the way the
    /// credentials call for:
    ///
    /// - a token with the account's email is an Atlassian Cloud API
    ///   token: basic auth, through the API gateway for the site (the
    ///   only place a scoped token works), whose tenant id [`cloud_id`]
    ///   reads, once per site per process;
    /// - a token alone is a self-hosted Jira's personal access token: a
    ///   bearer, against the site;
    /// - no token is anonymous, against the site, which reads public
    ///   issues.
    ///
    /// Errors if the tenant id cannot be read, or a token would go to a
    /// plaintext URL.
    pub async fn for_site(
        site: &str,
        email: Option<String>,
        token: Option<String>,
    ) -> Result<Self, String> {
        match (email, token) {
            (Some(email), Some(token)) => {
                Self::new(&gateway_for(site).await?).with_api_token(email, token)
            }
            (None, Some(token)) => Self::new(site).with_api_key(token),
            (_, None) => Ok(Self::new(site)),
        }
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/rest/api/2/{}",
            self.base_url,
            path.trim_start_matches('/')
        )
    }

    fn auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.auth {
            Some(Auth::Bearer(key)) => req.bearer_auth(key),
            Some(Auth::Basic { email, token }) => req.basic_auth(email, Some(token)),
            None => req,
        }
    }

    /// Who the credentials belong to (`GET myself`), which is also
    /// the check that they work: Jira answers 401 to an anonymous or
    /// rejected request, so the error's status tells a bad token from
    /// an unreachable server.
    pub async fn myself(&self) -> Result<Myself, reqwest::Error> {
        self.auth(self.client.get(self.url("myself")))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    /// Fetch a single issue by key (e.g. "RHEL-12345").
    ///
    /// Returns `Ok(None)` for 404 (issue not found or not visible
    /// to the current credentials); `Err` for other errors.
    pub async fn issue(&self, key: &str) -> Result<Option<Issue>, reqwest::Error> {
        let resp = self
            .auth(self.client.get(self.url(&format!("issue/{key}"))))
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let issue: Issue = resp.error_for_status()?.json().await?;
        Ok(Some(issue))
    }

    /// The issues `jql` matches, with `fields` read (an empty list
    /// reads Jira's default set), up to `limit`, through Jira Cloud's
    /// paginated `search/jql`. Public issues are found anonymously.
    pub async fn search(
        &self,
        jql: &str,
        fields: &[&str],
        limit: usize,
    ) -> Result<Vec<Issue>, reqwest::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            issues: Vec<Issue>,
            #[serde(default)]
            next_page_token: Option<String>,
            #[serde(default)]
            is_last: Option<bool>,
        }
        let mut out: Vec<Issue> = Vec::new();
        let mut token: Option<String> = None;
        let fields = fields.join(",");
        while out.len() < limit {
            let page_size = (limit - out.len()).min(100).to_string();
            let mut query: Vec<(&str, &str)> = vec![("jql", jql), ("maxResults", &page_size)];
            if !fields.is_empty() {
                query.push(("fields", &fields));
            }
            if let Some(t) = &token {
                query.push(("nextPageToken", t));
            }
            let page: Page = self
                .auth(self.client.get(self.url("search/jql")).query(&query))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let done = page.issues.is_empty()
                || page.is_last.unwrap_or(true)
                || page.next_page_token.is_none();
            out.extend(page.issues);
            if done {
                break;
            }
            token = page.next_page_token;
        }
        out.truncate(limit);
        Ok(out)
    }

    /// When the issue `key` was filed, for one these credentials cannot
    /// read: between its readable neighbors, as a project's keys are
    /// numbered in the order its issues are created. An issue moved in
    /// from another project is numbered when it moved but keeps its
    /// older date, so the latest date below the key is taken, and an
    /// issue above it dated earlier than that is passed over. One just
    /// above can still make the end too early, so this is an estimate.
    ///
    /// The search widens until the neighbors on both sides are within a
    /// day of each other, one query per window. `None` when there is
    /// none on either, or `key` is not `<PROJECT>-<number>`.
    pub async fn filed_between(&self, key: &str) -> Result<Option<FiledBetween>, reqwest::Error> {
        let Some((project, number)) = key
            .rsplit_once('-')
            .and_then(|(p, n)| Some((p, n.parse::<u64>().ok()?)))
        else {
            return Ok(None);
        };
        let mut neighbors = std::collections::BTreeMap::new();
        let mut found = None;
        for (reach, step) in NEIGHBOR_WINDOWS {
            let keys: Vec<String> = (1..=reach / step)
                .flat_map(|i| [number.checked_sub(i * step), number.checked_add(i * step)])
                .flatten()
                .filter(|n| *n > 0)
                .map(|n| format!("{project}-{n}"))
                .collect();
            let jql = format!("key in ({}) ORDER BY key ASC", keys.join(", "));
            let fields = ["created", "status", "summary"];
            for issue in self.search(&jql, &fields, keys.len()).await? {
                // One since moved away answers under its new key.
                if let Some((p, n)) = issue.key.rsplit_once('-')
                    && p == project
                    && let Ok(n) = n.parse::<u64>()
                    && let Some(at) = issue.created_at()
                {
                    neighbors.insert(n, at);
                }
            }
            let after = neighbors.range(..number).map(|(_, at)| *at).max();
            let before = neighbors
                .range(number + 1..)
                .map(|(_, at)| *at)
                .find(|at| after.is_none_or(|a| *at >= a));
            found = FiledBetween::new(after, before);
            if let (Some(a), Some(b)) = (after, before)
                && b - a <= chrono::Duration::days(1)
            {
                break;
            }
        }
        Ok(found)
    }

    /// A project's versions, released and archived ones included:
    /// what affected versions are chosen from. Public for a public
    /// project.
    pub async fn project_versions(&self, project: &str) -> Result<Vec<Version>, reqwest::Error> {
        self.auth(
            self.client
                .get(self.url(&format!("project/{project}/versions"))),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
    }

    /// The fields an issue of type `issue_type` (by name) takes in
    /// `project`, from the create metadata: which are required, and
    /// what a choice accepts. `Ok(None)` when the project has no such
    /// issue type for these credentials. Needs credentials that may
    /// create issues there; anonymously Jira answers 404.
    pub async fn create_metadata(
        &self,
        project: &str,
        issue_type: &str,
    ) -> Result<Option<Vec<FieldMeta>>, reqwest::Error> {
        let types = self
            .paged(
                &format!("issue/createmeta/{project}/issuetypes"),
                "issueTypes",
            )
            .await?;
        let Some(id) = types.iter().find_map(|t| {
            (t["name"].as_str()?.eq_ignore_ascii_case(issue_type))
                .then(|| t["id"].as_str().map(str::to_string))
                .flatten()
        }) else {
            return Ok(None);
        };
        let fields = self
            .paged(
                &format!("issue/createmeta/{project}/issuetypes/{id}"),
                "fields",
            )
            .await?;
        Ok(Some(fields.iter().filter_map(field_meta).collect()))
    }

    /// File `issue`, answering its key. Jira's own complaint is kept
    /// in the error (a required field left out, a version the project
    /// does not have), since it is what says how to fix the request.
    ///
    /// The error is [`Self::try_create_issue`]'s, as text: that one
    /// also says whether the issue may have been filed all the same.
    pub async fn create_issue(&self, issue: &NewIssue) -> Result<CreatedIssue, String> {
        self.try_create_issue(issue)
            .await
            .map_err(|e| e.to_string())
    }

    /// [`Self::create_issue`], with an error that tells a request Jira
    /// refused, which filed nothing, from one whose outcome is not
    /// known, and from an issue that was filed with its key unread.
    /// The request is sent once.
    pub async fn try_create_issue(&self, issue: &NewIssue) -> Result<CreatedIssue, CreateError> {
        let sent = self
            .auth(self.client.post(self.url("issue")).json(&issue.to_json()))
            .send()
            .await;
        let resp = match sent {
            Ok(resp) => resp,
            // No connection: the request never left.
            Err(e) if e.is_connect() => {
                return Err(CreateError::NotFiled(format!("could not reach Jira: {e}")));
            }
            Err(e) => {
                return Err(CreateError::Unknown(format!(
                    "no answer came from Jira: {e}"
                )));
            }
        };
        let status = resp.status();
        if status.is_success() {
            return resp.json().await.map_err(|e| {
                CreateError::Filed(format!(
                    "Jira filed the issue but its answer did not parse: {e}"
                ))
            });
        }
        let body = resp.text().await.unwrap_or_default();
        let complaint = jira_errors(&body);
        let refused = status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT;
        Err(match refused {
            true => {
                CreateError::NotFiled(format!("Jira refused the issue ({status}): {complaint}"))
            }
            false => CreateError::Unknown(format!(
                "Jira failed while filing the issue ({status}): {complaint}"
            )),
        })
    }

    /// Every comment on the issue `key`, oldest first. Needs
    /// credentials that may read the issue, as [`Self::issue`] does.
    pub async fn comments(&self, key: &str) -> Result<Vec<Comment>, reqwest::Error> {
        let items = self
            .paged(&format!("issue/{key}/comment"), "comments")
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|c| serde_json::from_value(c).ok())
            .collect())
    }

    /// Comment `body` (wiki markup) on the issue `key`, answering the
    /// comment as Jira stored it. A scoped token needs
    /// `write:jira-work`. Jira's own complaint is kept in the error, as
    /// [`Self::create_issue`] keeps it.
    pub async fn add_comment(&self, key: &str, body: &str) -> Result<Comment, String> {
        let resp = self
            .auth(
                self.client
                    .post(self.url(&format!("issue/{key}/comment")))
                    .json(&serde_json::json!({ "body": body })),
            )
            .send()
            .await
            .map_err(|e| format!("could not reach Jira: {e}"))?;
        let status = resp.status();
        if status.is_success() {
            return resp
                .json()
                .await
                .map_err(|e| format!("Jira took the comment but its answer did not parse: {e}"));
        }
        let body = resp.text().await.unwrap_or_default();
        Err(format!(
            "Jira refused the comment on {key} ({status}): {}",
            jira_errors(&body)
        ))
    }

    /// Every item under `key` in a paginated answer (`startAt`,
    /// `maxResults`); the create metadata lists both issue types and
    /// fields this way. `values` is accepted too, as Jira names the
    /// list that in some answers.
    async fn paged(&self, path: &str, key: &str) -> Result<Vec<serde_json::Value>, reqwest::Error> {
        let mut out = Vec::new();
        loop {
            let start = out.len().to_string();
            let page: serde_json::Value = self
                .auth(
                    self.client
                        .get(self.url(path))
                        .query(&[("startAt", start.as_str()), ("maxResults", "50")]),
                )
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let items = page[key]
                .as_array()
                .or_else(|| page["values"].as_array())
                .cloned()
                .unwrap_or_default();
            let total = page["total"].as_u64();
            let got = items.len();
            out.extend(items);
            if got == 0 || total.is_none_or(|t| out.len() as u64 >= t) {
                break;
            }
        }
        Ok(out)
    }
}

/// One field of the create metadata.
fn field_meta(f: &serde_json::Value) -> Option<FieldMeta> {
    Some(FieldMeta {
        field_id: f["fieldId"]
            .as_str()
            .or_else(|| f["key"].as_str())?
            .to_string(),
        name: f["name"].as_str().unwrap_or_default().to_string(),
        required: f["required"].as_bool().unwrap_or(false),
        has_default_value: f["hasDefaultValue"].as_bool().unwrap_or(false),
        allowed_values: f["allowedValues"]
            .as_array()
            .map(|vs| {
                vs.iter()
                    .filter_map(|v| v["name"].as_str().or_else(|| v["value"].as_str()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Jira's complaint in an error body: its `errorMessages` and the
/// per-field `errors`, or the body itself when it is neither.
fn jira_errors(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.trim().to_string();
    };
    let mut parts: Vec<String> = v["errorMessages"]
        .as_array()
        .map(|m| {
            m.iter()
                .filter_map(|x| x.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if let Some(errors) = v["errors"].as_object() {
        let mut fields: Vec<_> = errors.iter().collect();
        fields.sort_by(|a, b| a.0.cmp(b.0));
        parts.extend(
            fields
                .into_iter()
                .map(|(k, e)| format!("{k}: {}", e.as_str().unwrap_or_default())),
        );
    }
    if parts.is_empty() {
        body.trim().to_string()
    } else {
        parts.join("; ")
    }
}

/// An Atlassian Cloud site's tenant id, from its public
/// `_edge/tenant_info` endpoint — what [`gateway_url`] needs.
pub async fn cloud_id(site_url: &str) -> Result<String, reqwest::Error> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TenantInfo {
        cloud_id: String,
    }
    let info: TenantInfo = build_http_client()
        .get(format!(
            "{}/_edge/tenant_info",
            site_url.trim_end_matches('/')
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(info.cloud_id)
}

/// The base URL for a Cloud site's API through Atlassian's gateway,
/// `https://api.atlassian.com/ex/jira/<cloud id>`, which accepts the
/// site's API tokens, scoped ones included.
pub fn gateway_url(cloud_id: &str) -> String {
    format!("https://api.atlassian.com/ex/jira/{cloud_id}")
}

/// The gateway base URL for `site`, from its tenant id, remembered for
/// the process so a run over many issues asks once per site.
async fn gateway_for(site: &str) -> Result<String, String> {
    static GATEWAYS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    let site = site.trim_end_matches('/');
    let known = |gateways: &Vec<(String, String)>| {
        gateways
            .iter()
            .find(|(s, _)| s == site)
            .map(|(_, g)| g.clone())
    };
    if let Some(gateway) = known(&GATEWAYS.lock().unwrap_or_else(|e| e.into_inner())) {
        return Ok(gateway);
    }
    let gateway = cloud_id(site)
        .await
        .map(|id| gateway_url(&id))
        .map_err(|e| format!("cannot read {site}'s tenant id: {e}"))?;
    GATEWAYS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((site.to_string(), gateway.clone()));
    Ok(gateway)
}

/// Build the crate's HTTP client with the shared sandogasa defaults
/// (user agent, request timeout, crypto provider). Panics only where
/// `Client::new()` would too (TLS backend init).
fn build_http_client() -> Client {
    sandogasa_cli::http::builder(concat!(
        env!("CARGO_PKG_NAME"),
        "/",
        env!("CARGO_PKG_VERSION")
    ))
    .build()
    .expect("build reqwest client")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A token is only attached to an https base URL (loopback aside,
    /// for tests), so it never goes over the wire in cleartext.
    #[test]
    fn a_token_is_refused_for_a_plaintext_base_url() {
        let plain = || JiraClient::new("http://issues.example.com");
        assert!(plain().with_api_key("k".into()).is_err());
        assert!(plain().with_api_token("a@b".into(), "t".into()).is_err());
        let https = || JiraClient::new("https://issues.example.com");
        assert!(https().with_api_key("k".into()).is_ok());
        assert!(https().with_api_token("a@b".into(), "t".into()).is_ok());
    }
    use wiremock::matchers::{
        body_json, header, method, path, query_param, query_param_is_missing,
    };
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn comments_are_read_across_pages() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        let comment = |id: &str, body: &str| {
            serde_json::json!({
                "id": id,
                "body": body,
                "author": {"displayName": "Someone"},
                "created": "2026-11-20T10:00:00.000+0000",
            })
        };
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-1/comment"))
            .and(query_param("startAt", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "startAt": 0, "maxResults": 2, "total": 3,
                "comments": [comment("1", "first"), comment("2", "second")],
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-1/comment"))
            .and(query_param("startAt", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "startAt": 2, "maxResults": 2, "total": 3,
                "comments": [{"id": "3", "body": "by a deleted account"}],
            })))
            .mount(&server)
            .await;
        let comments = client.comments("RHEL-1").await.unwrap();
        let bodies: Vec<_> = comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, ["first", "second", "by a deleted account"]);
        assert_eq!(comments[0].author.as_ref().unwrap().display_name, "Someone");
        assert!(comments[2].author.is_none());
    }

    #[tokio::test]
    async fn add_comment_posts_the_body() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "tok".into())
            .unwrap();
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue/RHEL-1/comment"))
            .and(header("authorization", "Basic bWVAZXhhbXBsZS5jb206dG9r"))
            .and(body_json(serde_json::json!({"body": "Released."})))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(serde_json::json!({"id": "77", "body": "Released."})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let posted = client.add_comment("RHEL-1", "Released.").await.unwrap();
        assert_eq!(posted.id, "77");
    }

    #[tokio::test]
    async fn a_refused_comment_says_why() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue/RHEL-1/comment"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "errorMessages": ["You do not have permission to comment on this issue."],
            })))
            .mount(&server)
            .await;
        let err = client.add_comment("RHEL-1", "x").await.unwrap_err();
        assert_eq!(
            err,
            "Jira refused the comment on RHEL-1 (403 Forbidden): \
             You do not have permission to comment on this issue."
        );
    }

    #[tokio::test]
    async fn for_site_logs_in_as_the_credentials_call_for() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"cloudId": "abc-123"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let site = server.uri();
        let cloud =
            |email: &str| JiraClient::for_site(&site, Some(email.into()), Some("tok".into()));
        // An email and a token: the gateway, its tenant id read once.
        let first = cloud("me@example.com").await.unwrap();
        assert_eq!(first.base_url, "https://api.atlassian.com/ex/jira/abc-123");
        assert!(matches!(first.auth, Some(Auth::Basic { .. })));
        let again = cloud("other@example.com").await.unwrap();
        assert_eq!(again.base_url, first.base_url);
        // A token alone: a bearer on the site.
        let bearer = JiraClient::for_site(&site, None, Some("pat".into()))
            .await
            .unwrap();
        assert_eq!(bearer.base_url, site);
        assert!(matches!(bearer.auth, Some(Auth::Bearer(_))));
        // No token: anonymous on the site, the email unused.
        let anonymous = JiraClient::for_site(&site, Some("me@example.com".into()), None)
            .await
            .unwrap();
        assert_eq!(anonymous.base_url, site);
        assert!(anonymous.auth.is_none());
    }

    #[tokio::test]
    async fn for_site_says_when_the_tenant_cannot_be_read() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let err = JiraClient::for_site(&server.uri(), Some("a@b".into()), Some("t".into()))
            .await
            .err()
            .unwrap();
        assert!(
            err.starts_with(&format!("cannot read {}'s tenant id", server.uri())),
            "{err}"
        );
    }

    #[test]
    fn new_trims_trailing_slashes() {
        let client = JiraClient::new("https://redhat.atlassian.net/");
        assert_eq!(client.base_url, "https://redhat.atlassian.net");
        let client = JiraClient::new("https://redhat.atlassian.net///");
        assert_eq!(client.base_url, "https://redhat.atlassian.net");
    }

    #[test]
    fn url_composes_rest_path() {
        let client = JiraClient::new("https://redhat.atlassian.net");
        assert_eq!(
            client.url("issue/RHEL-123"),
            "https://redhat.atlassian.net/rest/api/2/issue/RHEL-123"
        );
    }

    #[tokio::test]
    async fn issue_returns_parsed_issue() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-12345"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "RHEL-12345",
                "fields": {
                    "summary": "CVE-2026-0001 xz: example",
                    "status": {"name": "In Progress"},
                    "resolution": null
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let issue = client.issue("RHEL-12345").await.unwrap().unwrap();
        assert_eq!(issue.key, "RHEL-12345");
        assert_eq!(issue.summary(), "CVE-2026-0001 xz: example");
        assert_eq!(issue.status(), "In Progress");
        assert!(!issue.is_resolved());
        assert_eq!(issue.resolution(), None);
    }

    #[tokio::test]
    async fn issue_returns_resolved() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-6789"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "RHEL-6789",
                "fields": {
                    "summary": "Closed issue",
                    "status": {"name": "Closed"},
                    "resolution": {"name": "Done"}
                }
            })))
            .mount(&server)
            .await;

        let issue = client.issue("RHEL-6789").await.unwrap().unwrap();
        assert!(issue.is_resolved());
        assert_eq!(issue.resolution(), Some("Done"));
        assert_eq!(issue.status(), "Closed");
    }

    #[tokio::test]
    async fn issue_returns_none_on_404() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/DOES-NOTEXIST"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let result = client.issue("DOES-NOTEXIST").await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn issue_propagates_500_error() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/ANY-1"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let result = client.issue("ANY-1").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn with_api_token_sends_basic_auth_and_myself_reads_the_account() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "secret-token".into())
            .unwrap();

        Mock::given(method("GET"))
            .and(path("/rest/api/2/myself"))
            .and(header(
                "authorization",
                "Basic bWVAZXhhbXBsZS5jb206c2VjcmV0LXRva2Vu",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accountId": "5b10a2844c20165700ede21g",
                "emailAddress": "me@example.com",
                "displayName": "Me Myself"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let me = client.myself().await.unwrap();
        assert_eq!(me.display_name, "Me Myself");
        assert_eq!(me.email_address.as_deref(), Some("me@example.com"));
    }

    #[tokio::test]
    async fn cloud_id_reads_the_tenant_and_names_the_gateway() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "cloudId": "2b9e35e3-6bd3-4cec-b838-f4249ee02432"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let id = cloud_id(&format!("{}/", server.uri())).await.unwrap();
        assert_eq!(
            gateway_url(&id),
            "https://api.atlassian.com/ex/jira/2b9e35e3-6bd3-4cec-b838-f4249ee02432"
        );
    }

    #[tokio::test]
    async fn myself_reports_a_rejected_token_by_status() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "bad".into())
            .unwrap();
        Mock::given(method("GET"))
            .and(path("/rest/api/2/myself"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let err = client.myself().await.unwrap_err();
        assert_eq!(err.status(), Some(reqwest::StatusCode::UNAUTHORIZED));
    }

    #[tokio::test]
    async fn with_api_key_sends_bearer_auth() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_key("secret-token".to_string())
            .unwrap();

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-1"))
            .and(header("authorization", "Bearer secret-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "RHEL-1",
                "fields": {
                    "summary": "",
                    "status": {"name": "New"}
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let _ = client.issue("RHEL-1").await.unwrap();
    }

    #[tokio::test]
    async fn issue_parses_without_resolution_field() {
        // JIRA sometimes omits `resolution` entirely rather than
        // returning null. Our model uses #[serde(default)] to tolerate.
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());

        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/RHEL-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "RHEL-2",
                "fields": {
                    "summary": "no-resolution field",
                    "status": {"name": "New"}
                }
            })))
            .mount(&server)
            .await;

        let issue = client.issue("RHEL-2").await.unwrap().unwrap();
        assert!(!issue.is_resolved());
    }

    #[tokio::test]
    async fn search_follows_the_page_token_and_reads_the_fields() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        let issue = |key: &str, versions: &[&str]| {
            serde_json::json!({
                "key": key,
                "fields": {
                    "summary": "CVE-2025-27363: out of bounds write in FreeType <= 2.13.0",
                    "status": {"name": "Closed"},
                    "resolution": {"name": "Duplicate"},
                    "issuetype": {"name": "Bug"},
                    "priority": {"name": "Critical"},
                    "components": [{"name": "freetype"}],
                    "versions": versions.iter().map(|v| serde_json::json!({"name": v})).collect::<Vec<_>>(),
                }
            })
        };
        let jql = "project = RHEL AND component = freetype";
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search/jql"))
            .and(query_param("jql", jql))
            .and(query_param("fields", "summary,versions"))
            .and(query_param_is_missing("nextPageToken"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issues": [issue("RHEL-83280", &["CentOS Stream 9", "rhel-9.5"])],
                "nextPageToken": "page2",
                "isLast": false,
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search/jql"))
            .and(query_param("nextPageToken", "page2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issues": [issue("RHEL-83281", &["rhel-8.10"])],
                "isLast": true,
            })))
            .expect(1)
            .mount(&server)
            .await;

        let found = client
            .search(jql, &["summary", "versions"], 10)
            .await
            .unwrap();
        assert_eq!(
            found.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(),
            ["RHEL-83280", "RHEL-83281"]
        );
        let first = &found[0].fields;
        assert_eq!(first.issuetype.as_ref().unwrap().name, "Bug");
        assert_eq!(first.priority.as_ref().unwrap().name, "Critical");
        assert_eq!(first.components[0].name, "freetype");
        assert_eq!(
            first
                .versions
                .iter()
                .map(|v| v.name.as_str())
                .collect::<Vec<_>>(),
            ["CentOS Stream 9", "rhel-9.5"]
        );
    }

    /// Answers a `key in (…)` search with those of `public` it asks for.
    struct Neighbors(Vec<(u64, &'static str)>);

    impl wiremock::Respond for Neighbors {
        fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
            let jql = request
                .url
                .query_pairs()
                .find(|(k, _)| k == "jql")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            let asked: Vec<&str> = jql.split(['(', ')', ',']).map(str::trim).collect();
            let issues: Vec<serde_json::Value> = self
                .0
                .iter()
                .filter(|(n, _)| asked.contains(&format!("RHEL-{n}").as_str()))
                // One since moved to another project comes back too.
                .chain(&[(0, "2026-12-01T00:00:00.000+0000")])
                .map(|(n, at)| serde_json::json!({"key": if *n == 0 { "OTHER-12".into() } else { format!("RHEL-{n}") }, "fields": {"created": at, "status": {"name": ""}, "summary": ""}}))
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"issues": issues, "isLast": true}))
        }
    }

    #[tokio::test]
    async fn a_restricted_issue_was_filed_between_its_public_neighbors() {
        // Red Hat's keys and dates as of 2026-12-28, the last key
        // moved onto one the widest window samples.
        let near = [
            (300036, "2026-11-03T17:20:00.000+0000"),
            (300037, "2026-11-03T17:21:00.491+0000"),
            (300068, "2026-11-03T18:58:24.991+0000"),
        ];
        let sparse = [
            (300689, "2026-11-04T10:28:44.990+0000"),
            (301444, "2026-11-05T00:35:48.077+0000"),
        ];
        for (key, public, queries, text) in [
            (
                "RHEL-300046",
                near.to_vec(),
                1,
                Some("between 2026-11-03 17:21 and 18:58 UTC"),
            ),
            // One neighbor within 600, the other only within 1500: the
            // nearer one found first is kept.
            (
                "RHEL-300764",
                sparse.to_vec(),
                4,
                Some("between 2026-11-04 10:28 and 2026-11-05 00:35 UTC"),
            ),
            (
                "RHEL-300764",
                sparse[..1].to_vec(),
                4,
                Some("after 2026-11-04 10:28 UTC"),
            ),
            // Moved in from another project, with their older dates: the
            // nearest on each side.
            (
                "RHEL-170492",
                vec![
                    (170480, "2026-03-04T17:33:00.000+0000"),
                    (170452, "2026-04-22T15:02:00.000+0000"),
                    (170495, "2026-02-01T09:00:00.000+0000"),
                    (170500, "2026-04-22T17:51:00.000+0000"),
                ],
                2,
                Some("between 2026-04-22 15:02 and 17:51 UTC"),
            ),
            ("RHEL-5", vec![], 4, None),
            ("nonsense", vec![], 0, None),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/rest/api/2/search/jql"))
                .and(query_param("fields", "created,status,summary"))
                .respond_with(Neighbors(public))
                .expect(queries)
                .mount(&server)
                .await;
            let found = JiraClient::new(&server.uri())
                .filed_between(key)
                .await
                .unwrap();
            assert_eq!(found.map(|f| f.to_string()).as_deref(), text, "{key}");
        }
    }

    #[tokio::test]
    async fn search_stops_at_the_limit() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        let issue = |key: &str| serde_json::json!({"key": key, "fields": {"summary": "s", "status": {"name": "New"}}});
        // One page holding more than asked for, and a token that must
        // not be followed.
        Mock::given(method("GET"))
            .and(path("/rest/api/2/search/jql"))
            .and(query_param("maxResults", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issues": [issue("RHEL-1"), issue("RHEL-2")],
                "nextPageToken": "more",
                "isLast": false,
            })))
            .expect(1)
            .mount(&server)
            .await;
        let found = client.search("project = RHEL", &[], 1).await.unwrap();
        assert_eq!(found.len(), 1);
    }

    #[tokio::test]
    async fn project_versions_lists_released_and_archived_state() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri());
        Mock::given(method("GET"))
            .and(path("/rest/api/2/project/RHEL/versions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"id": "1", "name": "rhel-9.8", "archived": false, "released": true, "releaseDate": "2026-05-19"},
                {"id": "2", "name": "rhel-9.9", "archived": false, "released": false},
            ])))
            .mount(&server)
            .await;
        let versions = client.project_versions("RHEL").await.unwrap();
        assert_eq!(versions.len(), 2);
        assert!(versions[0].released);
        assert_eq!(versions[0].release_date.as_deref(), Some("2026-05-19"));
        assert!(!versions[1].released && !versions[1].archived);
    }

    #[tokio::test]
    async fn create_metadata_finds_the_type_and_its_fields() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "tok".into())
            .unwrap();
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issueTypes": [{"id": "1", "name": "Story"}, {"id": "2", "name": "Bug"}],
                "total": 2,
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/rest/api/2/issue/createmeta/RHEL/issuetypes/2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "fields": [
                    {"fieldId": "summary", "name": "Summary", "required": true, "hasDefaultValue": false},
                    {"fieldId": "versions", "name": "Affects Versions", "required": true,
                     "allowedValues": [{"name": "CentOS Stream 9"}, {"name": "rhel-9.9"}]},
                    {"fieldId": "customfield_10868", "name": "Product", "required": false,
                     "hasDefaultValue": true, "allowedValues": [{"value": "Red Hat Enterprise Linux"}]},
                ],
                "total": 3,
            })))
            .mount(&server)
            .await;

        let fields = client
            .create_metadata("RHEL", "bug")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(fields.len(), 3);
        let versions = fields.iter().find(|f| f.field_id == "versions").unwrap();
        assert!(versions.required);
        assert_eq!(versions.allowed_values, ["CentOS Stream 9", "rhel-9.9"]);
        let product = fields
            .iter()
            .find(|f| f.field_id == "customfield_10868")
            .unwrap();
        assert!(product.has_default_value);
        assert_eq!(product.allowed_values, ["Red Hat Enterprise Linux"]);
        // A type the project does not have is not an error.
        assert!(
            client
                .create_metadata("RHEL", "Epic")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn create_issue_sends_the_fields_and_answers_the_key() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "tok".into())
            .unwrap();
        let mut issue = NewIssue::new(
            "RHEL",
            "Bug",
            "CVE-2025-27363: out of bounds write in FreeType <= 2.13.0",
        );
        issue.description = "severity: high (CVSS 3.1: 8.1)".into();
        issue.components = vec!["freetype".into()];
        issue.versions = vec!["CentOS Stream 9".into(), "rhel-9.9".into()];
        issue.priority = Some("Critical".into());
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue"))
            .and(body_json(serde_json::json!({"fields": {
                "project": {"key": "RHEL"},
                "issuetype": {"name": "Bug"},
                "summary": "CVE-2025-27363: out of bounds write in FreeType <= 2.13.0",
                "description": "severity: high (CVSS 3.1: 8.1)",
                "components": [{"name": "freetype"}],
                "versions": [{"name": "CentOS Stream 9"}, {"name": "rhel-9.9"}],
                "priority": {"name": "Critical"},
            }})))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(serde_json::json!({"id": "1", "key": "RHEL-200001"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let created = client.create_issue(&issue).await.unwrap();
        assert_eq!(created.key, "RHEL-200001");
    }

    #[tokio::test]
    async fn a_refused_issue_says_what_jira_objected_to() {
        let server = MockServer::start().await;
        let client = JiraClient::new(&server.uri())
            .with_api_token("me@example.com".into(), "tok".into())
            .unwrap();
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "errorMessages": [],
                "errors": {"versions": "Version name 'rhel-9.99' is not valid"},
            })))
            .mount(&server)
            .await;
        let err = client
            .create_issue(&NewIssue::new("RHEL", "Bug", "x"))
            .await
            .unwrap_err();
        assert!(err.contains("400"), "{err}");
        assert!(
            err.contains("versions: Version name 'rhel-9.99' is not valid"),
            "{err}"
        );
        // Refused is certain: nothing was filed.
        let err = client
            .try_create_issue(&NewIssue::new("RHEL", "Bug", "x"))
            .await
            .unwrap_err();
        assert!(matches!(err, CreateError::NotFiled(_)), "{err:?}");
        assert!(!err.may_have_filed());
    }

    /// An issue cannot be taken back, so an error says whether the
    /// request may have gone through.
    #[tokio::test]
    async fn a_failed_filing_says_whether_the_issue_may_exist() {
        let issue = NewIssue::new("RHEL", "Bug", "x");
        let token = |site: &str| {
            JiraClient::new(site)
                .with_api_token("me@example.com".into(), "tok".into())
                .unwrap()
        };
        // Nothing listens there: no connection, so nothing was sent.
        let err = token("http://127.0.0.1:1")
            .try_create_issue(&issue)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CreateError::NotFiled(why) if why.starts_with("could not reach Jira"))
        );
        assert!(!err.may_have_filed());

        // A gateway's error or timeout can come while Jira is still at
        // work.
        let mut server = MockServer::start().await;
        for status in [408, 502] {
            server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/rest/api/2/issue"))
                .respond_with(ResponseTemplate::new(status).set_body_string("Bad Gateway"))
                .mount(&server)
                .await;
            let err = token(&server.uri())
                .try_create_issue(&issue)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, CreateError::Unknown(why) if why.contains(&status.to_string())),
                "{err:?}"
            );
            assert!(err.may_have_filed());
        }
        // The text is what `create_issue` gives.
        let filing = token(&server.uri());
        let err = filing.try_create_issue(&issue).await.unwrap_err();
        let text = filing.create_issue(&issue).await.unwrap_err();
        assert_eq!(text, err.to_string());

        // Filed, with an answer that is no JSON.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/rest/api/2/issue"))
            .respond_with(ResponseTemplate::new(201).set_body_string("created"))
            .mount(&server)
            .await;
        let err = token(&server.uri())
            .try_create_issue(&issue)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CreateError::Filed(why) if why.contains("did not parse")),
            "{err:?}"
        );
        assert!(err.may_have_filed());

        // A connection that closes with no answer: the request was
        // sent, and nobody knows what became of it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        let closing = std::thread::spawn(move || {
            use std::io::Read;
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]);
        });
        let err = token(&site).try_create_issue(&issue).await.unwrap_err();
        closing.join().unwrap();
        assert!(
            matches!(&err, CreateError::Unknown(why) if why.starts_with("no answer came")),
            "{err:?}"
        );
        assert!(err.may_have_filed());
    }
}
