//! The Slack Web API client of the native runtime (`apps/engine-helper/src/slack/webApi.ts`):
//! one call shape for every method (JSON POST, GET query or form POST, the bot token as a sensitive
//! Bearer header sent only to the API base URL), `auth.test`, `apps.connections.open` with the
//! Socket Mode URL check, request validation helpers and the `chat:write.customize` fields.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use serde_json::{Map, Value, json};

use super::error::SlackError;
use super::rate_limit::RateLimiter;
use super::redact::redact_slack_tokens;
use super::token::SecretToken;
use super::validate::{is_dns_hostname, is_slack_id, is_slack_ts, js_trim, utf16_len};

pub const SLACK_API_BASE_URL: &str = "https://slack.com/api";
/// Bound for one Web API request (the helper had none; a hung request would block its lane).
pub const WEB_API_TIMEOUT: Duration = Duration::from_secs(60);
/// Bound for one file transfer hop (downloads up to 25 MiB, uploads up to 50 MiB).
pub const FILE_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_USERNAME_CHARS: usize = 80;

/// The HTTP side of the runtime: neither Web API nor file requests follow redirects implicitly.
pub struct SlackHttp {
    api: reqwest::Client,
    files: reqwest::Client,
    api_base: String,
    /// Test seam: after a Slack socket, file or upload URL passed its checks, its origin is
    /// replaced with this local one. Never set outside this crate's tests.
    pub(crate) host_rewrite: Option<String>,
}

impl SlackHttp {
    pub fn new(api_base: &str) -> Result<Self, SlackError> {
        let build = |redirects: reqwest::redirect::Policy| {
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .redirect(redirects)
                .build()
                .map_err(|err| SlackError::other(format!("could not build the HTTP client: {err}")))
        };
        Ok(Self {
            api: build(reqwest::redirect::Policy::none())?,
            files: build(reqwest::redirect::Policy::none())?,
            api_base: api_base.trim_end_matches('/').to_owned(),
            host_rewrite: None,
        })
    }

    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    pub(crate) fn files_client(&self) -> &reqwest::Client {
        &self.files
    }

    /// The URL actually dialed for a checked Slack socket, file or upload URL (see
    /// [SlackHttp::host_rewrite]).
    pub(crate) fn route(&self, checked: &str, websocket: bool) -> String {
        let Some(origin) = self.host_rewrite.as_deref() else {
            return checked.to_owned();
        };
        let Ok(url) = url::Url::parse(checked) else {
            return checked.to_owned();
        };
        let origin = if websocket {
            origin.replacen("http://", "ws://", 1)
        } else {
            origin.to_owned()
        };
        let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
        format!("{}{}{query}", origin.trim_end_matches('/'), url.path())
    }
}

/// How a method's arguments travel (`SlackHttpMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    /// Query string.
    Get,
    /// JSON body.
    Post,
    /// Form-encoded POST body (methods without JSON support).
    Form,
}

/// Runs before every attempt and may refuse it (the lease fence).
pub type Fence = Arc<dyn Fn() -> Result<(), SlackError> + Send + Sync>;
/// `Some(reason)` once the connection stopped: a failed request is then a shutdown error.
pub type ShutdownProbe = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub(crate) type UserCache = Arc<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Map<String, Value>)>>,
>;

/// What one Web API call needs (`SlackWebApiContext`).
#[derive(Clone)]
pub struct ApiCtx {
    pub http: Arc<SlackHttp>,
    pub token: Arc<SecretToken>,
    pub limiter: Option<Arc<RateLimiter>>,
    pub fence: Option<Fence>,
    pub shutdown: Option<ShutdownProbe>,
    /// Set the moment a `chat.postMessage` request is sent (a post failing after it is ambiguous).
    pub post_started: Option<Arc<AtomicBool>>,
    pub(crate) scope_observer: Option<Arc<dyn Fn(Vec<String>) + Send + Sync>>,
    pub(crate) user_cache: UserCache,
}

impl ApiCtx {
    pub fn new(http: Arc<SlackHttp>, token: Arc<SecretToken>) -> Self {
        Self {
            http,
            token,
            limiter: None,
            fence: None,
            shutdown: None,
            post_started: None,
            scope_observer: None,
            user_cache: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// The same context with another token (the owner's user token for search).
    pub fn with_token(&self, token: Arc<SecretToken>) -> Self {
        Self {
            token,
            scope_observer: None,
            ..self.clone()
        }
    }

    /// The error a failed request becomes: a shutdown error once the connection stopped.
    pub fn network_failure(&self, fallback: SlackError) -> SlackError {
        match self.shutdown.as_ref().and_then(|probe| probe()) {
            Some(reason) => SlackError::shutdown(&reason),
            None => fallback,
        }
    }

    pub(super) fn check_fence(&self) -> Result<(), SlackError> {
        match &self.fence {
            Some(fence) => fence(),
            None => Ok(()),
        }
    }

    /// Runs `attempt` through the rate limiter (when there is one) after the fence, under the
    /// lane of `task`.
    pub async fn schedule<T, F, Fut>(
        &self,
        task: &str,
        channel_id: Option<&str>,
        mut attempt: F,
    ) -> Result<T, SlackError>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T, SlackError>>,
    {
        match &self.limiter {
            None => {
                self.check_fence()?;
                attempt().await
            }
            Some(limiter) => {
                limiter
                    .run(task, channel_id, |_| {
                        let checked = self.check_fence();
                        let next = checked.is_ok().then(&mut attempt);
                        async move {
                            checked?;
                            match next {
                                Some(future) => future.await,
                                None => Err(SlackError::other("refused by the lease fence")),
                            }
                        }
                    })
                    .await
            }
        }
    }

    /// Calls one Web API method with the bot token (`callSlackWebApi`). Throws
    /// [SlackError::Api] (`ok: false`, HTTP error, network, bad JSON), [SlackError::RateLimited]
    /// (HTTP 429 or `ratelimited`) or a shutdown error.
    pub async fn call(
        &self,
        method: &str,
        body: Map<String, Value>,
        http_method: HttpMethod,
        channel_id: Option<&str>,
    ) -> Result<Map<String, Value>, SlackError> {
        let body = &body;
        self.schedule(method, channel_id, || self.send(method, body, http_method))
            .await
    }

    async fn send(
        &self,
        method: &str,
        body: &Map<String, Value>,
        http_method: HttpMethod,
    ) -> Result<Map<String, Value>, SlackError> {
        let endpoint = format!("{}/{method}", self.http.api_base);
        let bearer = self
            .token
            .bearer()
            .ok_or_else(|| SlackError::validation("the Slack token is not a valid header value"))?;
        let request = match http_method {
            HttpMethod::Post => self
                .http
                .api
                .post(&endpoint)
                .header(CONTENT_TYPE, "application/json; charset=utf-8")
                .body(serde_json::to_vec(body).map_err(|e| SlackError::other(e.to_string()))?),
            HttpMethod::Get => {
                let query = form_encode(body);
                let url = if query.is_empty() {
                    endpoint
                } else {
                    format!("{endpoint}?{query}")
                };
                self.http.api.get(url)
            }
            HttpMethod::Form => self
                .http
                .api
                .post(&endpoint)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(form_encode(body)),
        };
        if method == "chat.postMessage"
            && let Some(flag) = &self.post_started
        {
            flag.store(true, Ordering::SeqCst);
        }
        let sent = request
            .header(AUTHORIZATION, bearer)
            .timeout(WEB_API_TIMEOUT)
            .send()
            .await;
        let response = sent.map_err(|err| {
            self.network_failure(SlackError::api(
                method,
                "network_error",
                &net_error(err),
                None,
            ))
        })?;
        if let Some(scopes) = response
            .headers()
            .get("x-oauth-scopes")
            .and_then(|v| v.to_str().ok())
            && let Some(observer) = &self.scope_observer
        {
            observer(
                scopes
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            );
        }
        read_web_api_answer(method, response).await
    }
}

/// A network error's text without the URL it was sent to (a file or upload URL is a credential).
pub fn net_error(err: reqwest::Error) -> String {
    redact_slack_tokens(&err.without_url().to_string())
}

/// `URLSearchParams` of a body: strings as they are, anything else as JSON.
///
/// Fields go out sorted by key. `serde_json::Map` iterates sorted in one build and in insertion order
/// when any crate in the build enables `serde_json/preserve_order` (agent-client-protocol does), so
/// iterating it directly made the bytes on the wire depend on which crates were compiled together.
pub fn form_encode(body: &Map<String, Value>) -> String {
    let mut fields: Vec<(&String, &Value)> = body.iter().collect();
    fields.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in fields {
        match value {
            Value::String(text) => out.append_pair(key, text),
            other => out.append_pair(key, &other.to_string()),
        };
    }
    out.finish()
}

fn retry_after(response: &reqwest::Response) -> Option<String> {
    response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// The shared answer handling of every Web API call.
async fn read_web_api_answer(
    method: &str,
    response: reqwest::Response,
) -> Result<Map<String, Value>, SlackError> {
    let status = response.status().as_u16();
    if status == 429 {
        return Err(SlackError::rate_limited(
            &format!("{method} rate limited (HTTP 429)"),
            retry_after(&response),
        ));
    }
    let header = retry_after(&response);
    if !response.status().is_success() {
        let body = response.text().await.unwrap_or_default();
        let detail = if body.is_empty() {
            String::new()
        } else {
            format!(": {body}")
        };
        return Err(SlackError::api(
            method,
            &format!("http_{status}"),
            &format!("{method} failed with HTTP {status}{detail}"),
            Some(status),
        ));
    }
    let parsed = match response.text().await {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()),
        Err(err) => Err(net_error(err)),
    };
    let payload = parsed.map_err(|err| {
        SlackError::api(
            method,
            "invalid_json",
            &format!("{method} returned invalid JSON: {err}"),
            None,
        )
    })?;
    let record = match payload {
        Value::Object(record) if record.get("ok") == Some(&Value::Bool(true)) => record,
        other => {
            let code = other
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown_error")
                .to_owned();
            if code == "ratelimited" {
                return Err(SlackError::rate_limited(
                    &format!("{method} returned ratelimited"),
                    header,
                ));
            }
            let needed = if code == "missing_scope" {
                other
                    .get("needed")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        other
                            .pointer("/response_metadata/messages")
                            .and_then(Value::as_array)
                            .and_then(|messages| {
                                messages
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .find_map(|message| {
                                        let lower = message.to_ascii_lowercase();
                                        let (pos, marker) = ["missing scope", "missing_scope"]
                                            .into_iter()
                                            .find_map(|marker| {
                                                lower.find(marker).map(|pos| (pos, marker))
                                            })?;
                                        let tail = &message[pos + marker.len()..];
                                        let scopes: Vec<_> = tail
                                            .split(|c: char| {
                                                c.is_whitespace()
                                                    || matches!(
                                                        c,
                                                        ',' | '(' | ')' | '\'' | '"' | '[' | ']'
                                                    )
                                            })
                                            .map(|part| {
                                                part.trim_matches(|c: char| {
                                                    !c.is_ascii_alphanumeric()
                                                        && c != ':'
                                                        && c != '.'
                                                        && c != '_'
                                                        && c != '-'
                                                })
                                            })
                                            .filter(|part| {
                                                part.split_once(':').is_some_and(|(a, b)| {
                                                    !a.is_empty() && !b.is_empty()
                                                })
                                            })
                                            .collect();
                                        (!scopes.is_empty()).then(|| scopes.join(","))
                                    })
                            })
                    })
            } else {
                None
            };
            let message = match needed {
                Some(scope) => format!("{method} failed: {code} (needed: {scope})"),
                None => format!("{method} failed: {code}"),
            };
            return Err(SlackError::api(method, &code, &message, None));
        }
    };
    Ok(record)
}

/// What `auth.test` says about the bot token (`SlackAuthInfo`).
#[derive(Debug, Clone, PartialEq)]
pub struct AuthInfo {
    pub team_id: String,
    pub granted_scopes: Option<Vec<String>>,
    pub bot_user_id: String,
    pub bot_id: Option<String>,
    pub team: Option<String>,
}

fn auth_request(
    http: &SlackHttp,
    endpoint: &str,
    token: &SecretToken,
) -> Option<reqwest::RequestBuilder> {
    Some(
        http.api
            .post(endpoint)
            .header(AUTHORIZATION, token.bearer()?)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body("")
            .timeout(WEB_API_TIMEOUT),
    )
}

/// `callSlackAuthTest`: verifies the bot token and reads the team and bot user ids.
pub async fn auth_test(http: &SlackHttp, bot_token: &SecretToken) -> Result<AuthInfo, SlackError> {
    let endpoint = format!("{}/auth.test", http.api_base);
    let request = auth_request(http, &endpoint, bot_token).ok_or_else(|| {
        SlackError::auth("invalid_auth", "the bot token is not a valid header value")
    })?;
    let response = request
        .send()
        .await
        .map_err(|err| SlackError::auth("network_error", &net_error(err)))?;
    let granted_scopes = response
        .headers()
        .get("x-oauth-scopes")
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect()
        });
    let record = match read_web_api_answer("auth.test", response).await {
        Ok(record) => record,
        // Same wording as the helper: "auth.test failed: <code>", "... with HTTP <n>", "... invalid JSON".
        Err(SlackError::Api {
            slack_error,
            message,
            ..
        }) => return Err(SlackError::auth(&slack_error, &message)),
        Err(other) => return Err(other),
    };
    let field = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_str)
            .map(|v| js_trim(v).to_owned())
            .unwrap_or_default()
    };
    let (team_id, bot_user_id) = (field("team_id"), field("user_id"));
    if !is_slack_id(&team_id) || !is_slack_id(&bot_user_id) {
        return Err(SlackError::auth(
            "invalid_auth_response",
            "auth.test response missing valid team_id or user_id",
        ));
    }
    let optional = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    Ok(AuthInfo {
        team_id,
        granted_scopes,
        bot_user_id,
        bot_id: optional("bot_id"),
        team: optional("team"),
    })
}

/// `requestSlackSocketUrl`: a Socket Mode URL from `apps.connections.open` with the app token.
pub async fn connections_open(
    http: &SlackHttp,
    app_token: &SecretToken,
) -> Result<String, SlackError> {
    const METHOD: &str = "apps.connections.open";
    let endpoint = format!("{}/{METHOD}", http.api_base);
    let request = auth_request(http, &endpoint, app_token).ok_or_else(|| {
        SlackError::api(
            METHOD,
            "invalid_auth",
            "the app token is not a valid header value",
            None,
        )
    })?;
    let response = request
        .send()
        .await
        .map_err(|err| SlackError::api(METHOD, "network_error", &net_error(err), None))?;
    let record = match read_web_api_answer(METHOD, response).await {
        Ok(record) => record,
        // An `ok: false` answer reads "apps.connections.open rejected: <code>" as in the helper.
        Err(SlackError::Api {
            slack_error,
            http_status: None,
            ..
        }) if slack_error != "invalid_json" => {
            let message = format!("{METHOD} rejected: {slack_error}");
            return Err(SlackError::api(METHOD, &slack_error, &message, None));
        }
        Err(other) => return Err(other),
    };
    let url = record
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !is_valid_slack_socket_url(url) {
        return Err(SlackError::api(
            METHOD,
            "invalid_socket_url",
            &format!(
                "{METHOD} returned disallowed Socket Mode URL: {}",
                redact_slack_tokens(url)
            ),
            None,
        ));
    }
    Ok(url.to_owned())
}

/// `isValidSlackSocketUrl`: `wss://` on slack.com, `*.slack.com` or `*.slack-msgs.com`, no
/// userinfo.
pub fn is_valid_slack_socket_url(raw: &str) -> bool {
    if js_trim(raw).is_empty() {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "wss" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    is_dns_hostname(&host)
        && (host == "slack.com"
            || host.ends_with(".slack.com")
            || host.ends_with(".slack-msgs.com"))
}

// ---------------------------------------------------------------------------------------------
// Validation helpers (`requireSlackId`, `requireTs`, `requireText`, `slackCustomizeFields`)

/// A Slack id in `field` (`requireSlackId`).
pub fn require_slack_id(field: &str, value: Option<&Value>) -> Result<String, SlackError> {
    match value.and_then(Value::as_str) {
        Some(id) if is_slack_id(id) => Ok(id.to_owned()),
        _ => Err(SlackError::validation(format!(
            "{field} must be a Slack id"
        ))),
    }
}

/// Absent is `None`; present must be a Slack id (`optionalSlackId`).
pub fn optional_slack_id(field: &str, value: Option<&Value>) -> Result<Option<String>, SlackError> {
    value.map(|v| require_slack_id(field, Some(v))).transpose()
}

/// A message timestamp in `field` (`requireTs`).
pub fn require_ts(field: &str, value: Option<&Value>) -> Result<String, SlackError> {
    match value.and_then(Value::as_str) {
        Some(ts) if is_slack_ts(ts) => Ok(ts.to_owned()),
        _ => Err(SlackError::validation(format!(
            "{field} must be a Slack message timestamp"
        ))),
    }
}

/// Absent is `None`; present must be a message timestamp (`optionalTs`).
pub fn optional_ts(field: &str, value: Option<&Value>) -> Result<Option<String>, SlackError> {
    value.map(|v| require_ts(field, Some(v))).transpose()
}

/// A non-blank string of at most `max_chars` UTF-16 units, returned as given (`requireText`).
pub fn require_text(
    field: &str,
    value: Option<&Value>,
    max_chars: Option<usize>,
) -> Result<String, SlackError> {
    let Some(text) = value
        .and_then(Value::as_str)
        .filter(|t| !js_trim(t).is_empty())
    else {
        return Err(SlackError::validation(format!(
            "{field} must be a non-empty string"
        )));
    };
    if let Some(max) = max_chars
        && utf16_len(text) > max
    {
        return Err(SlackError::validation(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(text.to_owned())
}

/// `chat:write.customize` overrides (`SlackCustomizeOptions`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Customize {
    pub username: Option<String>,
    pub icon_url: Option<String>,
    pub icon_emoji: Option<String>,
}

impl Customize {
    /// `slackCustomizeFields`: the validated Slack body fields.
    pub fn fields(&self) -> Result<Map<String, Value>, SlackError> {
        let mut out = Map::new();
        if let Some(username) = &self.username {
            let name = require_text("username", Some(&json!(username)), Some(MAX_USERNAME_CHARS))?;
            out.insert("username".into(), json!(name));
        }
        if let Some(icon_url) = &self.icon_url {
            let ok = url::Url::parse(icon_url)
                .is_ok_and(|url| url.scheme() == "https" && url.username().is_empty());
            if !ok {
                return Err(SlackError::validation("iconUrl must be an https URL"));
            }
            out.insert("icon_url".into(), json!(icon_url));
        }
        if let Some(icon_emoji) = &self.icon_emoji {
            let inner = icon_emoji
                .strip_prefix(':')
                .and_then(|rest| rest.strip_suffix(':'))
                .filter(|name| super::validate::is_emoji_name(name));
            if inner.is_none() {
                return Err(SlackError::validation("iconEmoji must look like :name:"));
            }
            out.insert("icon_emoji".into(), json!(icon_emoji));
        }
        if out.contains_key("icon_url") && out.contains_key("icon_emoji") {
            return Err(SlackError::validation(
                "pass iconUrl or iconEmoji, not both",
            ));
        }
        Ok(out)
    }
}

/// A JSON object built field by field; `None` fields are left out (`compactBody`).
#[derive(Debug, Default, Clone)]
pub struct Body(pub Map<String, Value>);

impl Body {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key.to_owned(), value.into());
        self
    }

    pub fn opt<V: Into<Value>>(mut self, key: &str, value: Option<V>) -> Self {
        if let Some(value) = value {
            self.0.insert(key.to_owned(), value.into());
        }
        self
    }

    pub fn extend(mut self, fields: Map<String, Value>) -> Self {
        self.0.extend(fields);
        self
    }

    pub fn into_map(self) -> Map<String, Value> {
        self.0
    }
}

#[cfg(test)]
#[path = "web_api_tests.rs"]
mod tests;
