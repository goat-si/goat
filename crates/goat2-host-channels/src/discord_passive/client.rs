//! Discord REST v10 passive reader and human-confirmed reply client.

use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use goat2_secret_redaction::{redact_diagnostic, redact_exact_needles};
use reqwest::header::{AUTHORIZATION, HeaderValue, RETRY_AFTER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// Write-only secret key stored in `FileSecretStore` for passive Discord REST polling and
/// human-confirmed draft replies.
pub const DISCORD_PASSIVE_TOKEN_SECRET_KEY: &str = "discord-passive-bot-token";

/// Default Discord REST API v10 base URL.
pub const DISCORD_API_V10_BASE_URL: &str = "https://discord.com/api/v10";

/// Maximum messages fetched per passive sweep request.
pub const DISCORD_MAX_FETCH_LIMIT: u8 = 50;

/// Discord's per-message Unicode character limit.
pub const DISCORD_MAX_MESSAGE_CHARS: usize = 2_000;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_USER_AGENT: &str = "GOAT2-DiscordPassive (https://goat.si, 1.0)";
const DEFAULT_RETRY_AFTER_MS: u64 = 1_000;
const MAX_RETRY_AFTER_MS: u64 = 300_000;
const MAX_SNOWFLAKE_LEN: usize = 32;
const MAX_ERROR_SNIPPET_CHARS: usize = 240;

/// Zeroizing wrapper for a Discord bot token whose `Debug` and `Display` always redact the secret.
#[derive(Clone)]
pub struct DiscordPassiveToken(Zeroizing<String>);

impl DiscordPassiveToken {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(Zeroizing::new(raw.into()))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }

    /// Formats `Authorization: Bot <token>` as a sensitive HTTP header value.
    pub fn authorization_header(&self) -> Result<HeaderValue, DiscordPassiveError> {
        build_bot_auth_header(self.expose())
    }
}

impl fmt::Debug for DiscordPassiveToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DiscordPassiveToken([redacted])")
    }
}

impl fmt::Display for DiscordPassiveToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Configuration for [`DiscordPassiveClient`].
#[derive(Clone)]
pub struct DiscordPassiveConfig {
    pub base_url: String,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub user_agent: String,
}

impl Default for DiscordPassiveConfig {
    fn default() -> Self {
        Self {
            base_url: DISCORD_API_V10_BASE_URL.to_owned(),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            user_agent: DEFAULT_USER_AGENT.to_owned(),
        }
    }
}

impl fmt::Debug for DiscordPassiveConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordPassiveConfig")
            .field("base_url", &self.base_url)
            .field("request_timeout", &self.request_timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

/// One Discord message returned by [`DiscordPassiveClient::fetch_messages_after`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordPassiveMessage {
    pub id: String,
    pub channel_id: String,
    pub author_id: String,
    pub author_username: String,
    pub author_is_bot: bool,
    pub content: String,
    pub timestamp: String,
    pub referenced_message_id: Option<String>,
    pub mentions_user_ids: Vec<String>,
}

/// Confirmation returned by [`DiscordPassiveClient::post_confirmed_reply`] when Discord accepts a
/// human-confirmed message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordPostedMessage {
    pub id: String,
    pub channel_id: String,
    pub timestamp: String,
}

/// Errors returned by [`DiscordPassiveClient`].
///
/// Separates definite pre-send / 4xx rejections from post-dispatch ambiguous failures so callers
/// can enforce one-shot no-retry delivery semantics for confirmed replies.
#[derive(thiserror::Error, Clone, PartialEq, Eq)]
pub enum DiscordPassiveError {
    #[error("invalid {field}: {message}")]
    InvalidInput {
        field: &'static str,
        message: String,
    },

    #[error("discord authentication failed (HTTP {status}): {message}")]
    Unauthorized { status: u16, message: String },

    #[error("discord resource not found: {message}")]
    NotFound { message: String },

    #[error("discord rate limited; retry after {retry_after_ms}ms")]
    RateLimited { retry_after_ms: u64 },

    /// Definite pre-send or 4xx rejection: Discord did not accept the request.
    #[error("discord rejected request (HTTP {status}): {message}")]
    Rejected { status: u16, message: String },

    /// Transport error, timeout, HTTP 5xx, redirect, or unreadable 2xx response:
    /// delivery outcome is uncertain and must NOT be retried automatically.
    #[error("discord request outcome ambiguous: {message}")]
    Ambiguous { message: String },
}

impl DiscordPassiveError {
    /// Returns `true` when the request definitely did not land on Discord.
    pub fn is_definite_not_sent(&self) -> bool {
        matches!(
            self,
            Self::InvalidInput { .. }
                | Self::Unauthorized { .. }
                | Self::NotFound { .. }
                | Self::RateLimited { .. }
                | Self::Rejected { .. }
        )
    }

    /// Returns `true` when the request may already have landed on Discord.
    pub fn is_ambiguous(&self) -> bool {
        matches!(self, Self::Ambiguous { .. })
    }
}

impl fmt::Debug for DiscordPassiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { field, message } => f
                .debug_struct("InvalidInput")
                .field("field", field)
                .field("message", &redact_diagnostic(message))
                .finish(),
            Self::Unauthorized { status, message } => f
                .debug_struct("Unauthorized")
                .field("status", status)
                .field("message", &redact_diagnostic(message))
                .finish(),
            Self::NotFound { message } => f
                .debug_struct("NotFound")
                .field("message", &redact_diagnostic(message))
                .finish(),
            Self::RateLimited { retry_after_ms } => f
                .debug_struct("RateLimited")
                .field("retry_after_ms", retry_after_ms)
                .finish(),
            Self::Rejected { status, message } => f
                .debug_struct("Rejected")
                .field("status", status)
                .field("message", &redact_diagnostic(message))
                .finish(),
            Self::Ambiguous { message } => f
                .debug_struct("Ambiguous")
                .field("message", &redact_diagnostic(message))
                .finish(),
        }
    }
}

/// Validates a Discord snowflake identifier (`1..=32` ASCII digits) to prevent path/query injection.
pub fn validate_snowflake<'a>(
    field: &'static str,
    value: &'a str,
) -> Result<&'a str, DiscordPassiveError> {
    if value.is_empty()
        || value.len() > MAX_SNOWFLAKE_LEN
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DiscordPassiveError::InvalidInput {
            field,
            message: format!("must be 1 to {MAX_SNOWFLAKE_LEN} ASCII digits"),
        });
    }
    Ok(value)
}

/// Orders Discord snowflakes ascending by numeric `u64` value, falling back to lexical order.
pub fn compare_snowflakes(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb).then_with(|| a.cmp(b)),
        _ => a.cmp(b),
    }
}

/// Lightweight, strictly REST-only Discord API v10 client.
///
/// Opens zero Gateway WebSockets and never follows HTTP redirects (preventing credential leakage
/// across origins).
#[derive(Clone)]
pub struct DiscordPassiveClient {
    http: reqwest::Client,
    base_url: String,
    request_timeout: Duration,
}

impl fmt::Debug for DiscordPassiveClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordPassiveClient")
            .field("base_url", &self.base_url)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

impl DiscordPassiveClient {
    /// Builds a client targeting Discord's production REST v10 endpoint.
    pub fn new() -> Result<Self, DiscordPassiveError> {
        Self::with_config(DiscordPassiveConfig::default())
    }

    /// Builds a client with a custom `base_url` (e.g., local mock HTTP server in tests).
    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self, DiscordPassiveError> {
        Self::with_config(DiscordPassiveConfig {
            base_url: base_url.into(),
            ..DiscordPassiveConfig::default()
        })
    }

    /// Builds a client with explicit configuration.
    pub fn with_config(config: DiscordPassiveConfig) -> Result<Self, DiscordPassiveError> {
        let trimmed = config.base_url.trim().trim_end_matches('/').to_owned();
        let parsed =
            url::Url::parse(&trimmed).map_err(|err| DiscordPassiveError::InvalidInput {
                field: "base_url",
                message: format!("must be a valid http(s) URL: {err}"),
            })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(DiscordPassiveError::InvalidInput {
                field: "base_url",
                message: "must use http or https scheme".to_owned(),
            });
        }
        let http = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(&config.user_agent)
            .build()
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: format!("failed to build Discord HTTP client: {err}"),
            })?;
        Ok(Self {
            http,
            base_url: trimmed,
            request_timeout: config.request_timeout,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Fetches messages in `channel_id` strictly after `after_snowflake` (when provided), clamping
    /// `limit` to `1..=50` and returning results sorted in ascending numeric snowflake order.
    pub async fn fetch_messages_after(
        &self,
        token: &str,
        channel_id: &str,
        after_snowflake: Option<&str>,
        limit: u8,
    ) -> Result<Vec<DiscordPassiveMessage>, DiscordPassiveError> {
        let auth_header = build_bot_auth_header(token)?;
        let channel_id = validate_snowflake("channel_id", channel_id)?;
        let after = after_snowflake
            .map(|id| validate_snowflake("after_snowflake", id))
            .transpose()?;
        let clamped_limit = limit.clamp(1, DISCORD_MAX_FETCH_LIMIT);

        let mut url = format!(
            "{}/channels/{channel_id}/messages?limit={clamped_limit}",
            self.base_url
        );
        if let Some(after_id) = after {
            url.push_str("&after=");
            url.push_str(after_id);
        }

        let response = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth_header)
            .send()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(&format!("request failed: {err}"), token),
            })?;

        let status = response.status();
        let headers = response.headers().clone();
        let body = response
            .text()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!("failed to read response body: {err}"),
                    token,
                ),
            })?;

        if !status.is_success() {
            return Err(classify_http_error(status.as_u16(), &headers, &body, token));
        }

        let raw_messages: Vec<RawDiscordMessage> =
            serde_json::from_str(&body).map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!("invalid Discord message list JSON: {err}"),
                    token,
                ),
            })?;

        let mut messages: Vec<DiscordPassiveMessage> = raw_messages
            .into_iter()
            .map(|raw| raw.into_passive_message(channel_id))
            .collect();
        messages.sort_by(|a, b| compare_snowflakes(&a.id, &b.id));
        Ok(messages)
    }

    /// Sends a strictly human-confirmed reply to `channel_id` with `allowed_mentions: { parse: [] }`
    /// and optional `message_reference: { message_id }`.
    ///
    /// Never called automatically by passive sweeps. Callers must treat
    /// [`DiscordPassiveError::Ambiguous`] as uncertain delivery and must not auto-retry.
    pub async fn post_confirmed_reply(
        &self,
        token: &str,
        channel_id: &str,
        reply_to_message_id: Option<&str>,
        content: &str,
    ) -> Result<DiscordPostedMessage, DiscordPassiveError> {
        let auth_header = build_bot_auth_header(token)?;
        let channel_id = validate_snowflake("channel_id", channel_id)?;
        let reply_to = reply_to_message_id
            .map(|id| validate_snowflake("reply_to_message_id", id))
            .transpose()?;

        if content.trim().is_empty() {
            return Err(DiscordPassiveError::InvalidInput {
                field: "content",
                message: "must not be empty".to_owned(),
            });
        }
        if content.chars().count() > DISCORD_MAX_MESSAGE_CHARS {
            return Err(DiscordPassiveError::InvalidInput {
                field: "content",
                message: format!("must be at most {DISCORD_MAX_MESSAGE_CHARS} Unicode characters"),
            });
        }

        let mut payload = json!({
            "content": content,
            "allowed_mentions": { "parse": [] },
        });
        if let Some(message_id) = reply_to {
            payload["message_reference"] = json!({ "message_id": message_id });
        }

        let url = format!("{}/channels/{channel_id}/messages", self.base_url);
        let response = self
            .http
            .post(url)
            .header(AUTHORIZATION, auth_header)
            .json(&payload)
            .send()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(&format!("post failed: {err}"), token),
            })?;

        let status = response.status();
        let headers = response.headers().clone();
        let body = response
            .text()
            .await
            .map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!("failed to read post response: {err}"),
                    token,
                ),
            })?;

        if !status.is_success() {
            return Err(classify_http_error(status.as_u16(), &headers, &body, token));
        }

        let raw: RawPostedMessage =
            serde_json::from_str(&body).map_err(|err| DiscordPassiveError::Ambiguous {
                message: sanitize_error_text(
                    &format!(
                        "Discord accepted reply (HTTP {}) but returned invalid JSON: {err}",
                        status.as_u16()
                    ),
                    token,
                ),
            })?;

        if raw.id.trim().is_empty() {
            return Err(DiscordPassiveError::Ambiguous {
                message: format!(
                    "Discord accepted reply (HTTP {}) without a message id",
                    status.as_u16()
                ),
            });
        }

        Ok(DiscordPostedMessage {
            id: raw.id,
            channel_id: if raw.channel_id.is_empty() {
                channel_id.to_owned()
            } else {
                raw.channel_id
            },
            timestamp: raw.timestamp,
        })
    }
}

#[derive(Deserialize)]
struct RawDiscordAuthor {
    #[serde(default)]
    id: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    bot: Option<bool>,
}

#[derive(Deserialize)]
struct RawDiscordMention {
    #[serde(default)]
    id: String,
}

#[derive(Deserialize)]
struct RawDiscordMessageReference {
    #[serde(default)]
    message_id: Option<String>,
}

#[derive(Deserialize)]
struct RawDiscordReferencedMessage {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
struct RawDiscordMessage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    channel_id: String,
    author: Option<RawDiscordAuthor>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    message_reference: Option<RawDiscordMessageReference>,
    #[serde(default)]
    referenced_message: Option<RawDiscordReferencedMessage>,
    #[serde(default)]
    mentions: Vec<RawDiscordMention>,
    #[serde(default)]
    webhook_id: Option<String>,
}

impl RawDiscordMessage {
    fn into_passive_message(self, requested_channel_id: &str) -> DiscordPassiveMessage {
        let (author_id, author_username, author_bot_flag) = match self.author {
            Some(author) => (author.id, author.username, author.bot.unwrap_or(false)),
            None => (String::new(), String::new(), false),
        };
        let referenced_message_id = self
            .message_reference
            .and_then(|r| r.message_id)
            .filter(|id| !id.is_empty())
            .or_else(|| {
                self.referenced_message
                    .and_then(|m| m.id)
                    .filter(|id| !id.is_empty())
            });
        let mentions_user_ids = self
            .mentions
            .into_iter()
            .filter_map(|m| (!m.id.is_empty()).then_some(m.id))
            .collect();

        DiscordPassiveMessage {
            id: self.id,
            channel_id: if self.channel_id.is_empty() {
                requested_channel_id.to_owned()
            } else {
                self.channel_id
            },
            author_id,
            author_username,
            author_is_bot: author_bot_flag || self.webhook_id.is_some(),
            content: self.content,
            timestamp: self.timestamp,
            referenced_message_id,
            mentions_user_ids,
        }
    }
}

#[derive(Deserialize)]
struct RawPostedMessage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    channel_id: String,
    #[serde(default)]
    timestamp: String,
}

fn normalize_token(raw: &str) -> Result<&str, DiscordPassiveError> {
    let trimmed = raw.trim();
    let bare = trimmed
        .strip_prefix("Bot ")
        .map(str::trim)
        .unwrap_or(trimmed);
    if bare.is_empty() || bare.bytes().any(|b| b.is_ascii_control()) {
        return Err(DiscordPassiveError::InvalidInput {
            field: "token",
            message: "must be a non-empty single-line bot token".to_owned(),
        });
    }
    Ok(bare)
}

fn build_bot_auth_header(raw_token: &str) -> Result<HeaderValue, DiscordPassiveError> {
    let bare = normalize_token(raw_token)?;
    let line = Zeroizing::new(format!("Bot {bare}"));
    let mut value =
        HeaderValue::from_str(line.as_str()).map_err(|_| DiscordPassiveError::InvalidInput {
            field: "token",
            message: "contains invalid HTTP header characters".to_owned(),
        })?;
    value.set_sensitive(true);
    Ok(value)
}

fn sanitize_error_text(raw: &str, token: &str) -> String {
    let mut needles: Vec<&str> = Vec::new();
    let trimmed = token.trim();
    if !trimmed.is_empty() {
        needles.push(trimmed);
        if let Some(bare) = trimmed.strip_prefix("Bot ").map(str::trim)
            && !bare.is_empty()
            && bare != trimmed
        {
            needles.push(bare);
        }
    }
    let scrubbed = if needles.is_empty() {
        raw.to_owned()
    } else {
        redact_exact_needles(raw, &needles, "[redacted]")
    };
    let redacted = redact_diagnostic(&scrubbed);
    let mut clipped: String = redacted.chars().take(MAX_ERROR_SNIPPET_CHARS).collect();
    if redacted.chars().count() > MAX_ERROR_SNIPPET_CHARS {
        clipped.push_str("...");
    }
    clipped
}

fn extract_discord_error_message(body: &str, token: &str) -> String {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(body)
        && let Some(msg) = map.get("message").and_then(Value::as_str)
        && !msg.trim().is_empty()
    {
        return sanitize_error_text(msg.trim(), token);
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty response body".to_owned()
    } else {
        sanitize_error_text(trimmed, token)
    }
}

fn parse_seconds_to_ms(seconds: f64) -> Option<u64> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let ms = (seconds * 1_000.0).ceil();
    if ms >= MAX_RETRY_AFTER_MS as f64 {
        Some(MAX_RETRY_AFTER_MS)
    } else {
        Some(ms as u64)
    }
}

fn parse_retry_after_header(raw: Option<&str>) -> Option<u64> {
    let value = raw.map(str::trim).filter(|v| !v.is_empty())?;
    if let Ok(secs) = value.parse::<f64>()
        && let Some(ms) = parse_seconds_to_ms(secs)
    {
        return Some(ms);
    }
    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
        let delta = date.timestamp_millis() - chrono::Utc::now().timestamp_millis();
        return Some(
            u64::try_from(delta.max(0))
                .unwrap_or(0)
                .min(MAX_RETRY_AFTER_MS),
        );
    }
    None
}

fn parse_discord_retry_after_ms(headers: &reqwest::header::HeaderMap, body: &str) -> u64 {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(body)
        && let Some(secs) = map.get("retry_after").and_then(Value::as_f64)
        && let Some(ms) = parse_seconds_to_ms(secs)
    {
        return ms;
    }
    if let Some(ms) =
        parse_retry_after_header(headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok()))
    {
        return ms;
    }
    if let Some(ms) = parse_retry_after_header(
        headers
            .get("x-ratelimit-reset-after")
            .and_then(|v| v.to_str().ok()),
    ) {
        return ms;
    }
    DEFAULT_RETRY_AFTER_MS
}

fn classify_http_error(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &str,
    token: &str,
) -> DiscordPassiveError {
    match status {
        429 => DiscordPassiveError::RateLimited {
            retry_after_ms: parse_discord_retry_after_ms(headers, body),
        },
        401 | 403 => DiscordPassiveError::Unauthorized {
            status,
            message: extract_discord_error_message(body, token),
        },
        404 => DiscordPassiveError::NotFound {
            message: extract_discord_error_message(body, token),
        },
        // HTTP 408 Request Timeout has uncertain server-side execution state.
        408 => DiscordPassiveError::Ambiguous {
            message: format!("HTTP 408: {}", extract_discord_error_message(body, token)),
        },
        400..=499 => DiscordPassiveError::Rejected {
            status,
            message: extract_discord_error_message(body, token),
        },
        _ => DiscordPassiveError::Ambiguous {
            message: format!(
                "HTTP {status}: {}",
                extract_discord_error_message(body, token)
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::*;

    const TEST_TOKEN: &str = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.super_secret_discord_token_value";

    #[derive(Clone, Default)]
    struct RecordedRequest {
        method: String,
        channel_id: String,
        auth: Option<String>,
        query: HashMap<String, String>,
        body: Option<Value>,
    }

    #[derive(Clone)]
    struct MockReply {
        status: StatusCode,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl MockReply {
        fn json(status: StatusCode, value: Value) -> Self {
            Self {
                status,
                headers: vec![("content-type".into(), "application/json".into())],
                body: value.to_string(),
            }
        }

        fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    #[derive(Default)]
    struct MockState {
        recorded: Mutex<Vec<RecordedRequest>>,
        get_replies: Mutex<Vec<MockReply>>,
        post_replies: Mutex<Vec<MockReply>>,
        stall_post: Mutex<bool>,
    }

    async fn handle_get_messages(
        State(state): State<Arc<MockState>>,
        Path(channel_id): Path<String>,
        Query(query): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> impl IntoResponse {
        state.recorded.lock().unwrap().push(RecordedRequest {
            method: "GET".into(),
            channel_id,
            auth: headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            query,
            body: None,
        });
        let reply = {
            let mut q = state.get_replies.lock().unwrap();
            if q.is_empty() {
                MockReply::json(StatusCode::OK, json!([]))
            } else {
                q.remove(0)
            }
        };
        reply_into_response(reply)
    }

    async fn handle_post_message(
        State(state): State<Arc<MockState>>,
        Path(channel_id): Path<String>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        state.recorded.lock().unwrap().push(RecordedRequest {
            method: "POST".into(),
            channel_id,
            auth: headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            query: HashMap::new(),
            body: Some(body),
        });
        if *state.stall_post.lock().unwrap() {
            std::future::pending::<()>().await;
        }
        let reply = {
            let mut q = state.post_replies.lock().unwrap();
            if q.is_empty() {
                MockReply::json(
                    StatusCode::OK,
                    json!({
                        "id": "999999999999999999",
                        "channel_id": "123456789012345678",
                        "timestamp": "2026-12-12T00:00:00.000000+00:00"
                    }),
                )
            } else {
                q.remove(0)
            }
        };
        reply_into_response(reply)
    }

    fn reply_into_response(reply: MockReply) -> axum::response::Response {
        let mut builder = axum::http::Response::builder().status(reply.status);
        for (name, value) in reply.headers {
            builder = builder.header(name, value);
        }
        builder.body(axum::body::Body::from(reply.body)).unwrap()
    }

    async fn spawn_mock_discord() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockState::default());
        let app = Router::new()
            .route(
                "/channels/{channel_id}/messages",
                get(handle_get_messages).post(handle_post_message),
            )
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), state, handle)
    }

    #[tokio::test]
    async fn fetch_sorts_ascending_by_numeric_snowflake_flags_bots_and_forwards_after_and_clamped_limit()
     {
        let (base_url, state, server) = spawn_mock_discord().await;
        state.get_replies.lock().unwrap().push(MockReply::json(
            StatusCode::OK,
            json!([
                {
                    "id": "1000",
                    "channel_id": "555555555555555555",
                    "author": { "id": "202", "username": "ci-bot", "bot": true },
                    "content": "build passed",
                    "timestamp": "2026-12-12T01:02:00Z",
                    "mentions": [{ "id": "303" }]
                },
                {
                    "id": "99",
                    "channel_id": "555555555555555555",
                    "author": { "id": "101", "username": "alice", "bot": false },
                    "content": "first message",
                    "timestamp": "2026-12-12T01:00:00Z",
                    "message_reference": { "message_id": "88" },
                    "mentions": [{ "id": "202" }, { "id": "404" }]
                },
                {
                    "id": "500",
                    "channel_id": "555555555555555555",
                    "author": { "id": "909", "username": "deploy-hook" },
                    "webhook_id": "777777",
                    "content": "release shipped",
                    "timestamp": "2026-12-12T01:01:00Z"
                }
            ]),
        ));

        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let messages = client
            .fetch_messages_after(TEST_TOKEN, "555555555555555555", Some("50"), 200)
            .await
            .unwrap();

        // Numeric ascending snowflake order: 99 < 500 < 1000 (lexical would put "1000" first).
        let ids: Vec<&str> = messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["99", "500", "1000"]);

        assert_eq!(messages[0].author_id, "101");
        assert_eq!(messages[0].author_username, "alice");
        assert!(!messages[0].author_is_bot);
        assert_eq!(messages[0].referenced_message_id.as_deref(), Some("88"));
        assert_eq!(messages[0].mentions_user_ids, vec!["202", "404"]);

        assert!(
            messages[1].author_is_bot,
            "webhook messages flag author_is_bot"
        );
        assert!(messages[2].author_is_bot, "bot messages flag author_is_bot");

        let recorded = state.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "GET");
        assert_eq!(recorded[0].channel_id, "555555555555555555");
        assert_eq!(
            recorded[0].auth.as_deref(),
            Some(format!("Bot {TEST_TOKEN}").as_str())
        );
        assert_eq!(
            recorded[0].query.get("limit").map(String::as_str),
            Some("50")
        );
        assert_eq!(
            recorded[0].query.get("after").map(String::as_str),
            Some("50")
        );

        server.abort();
    }

    #[tokio::test]
    async fn fetch_clamps_zero_limit_to_one_and_omits_after_when_none() {
        let (base_url, state, server) = spawn_mock_discord().await;
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();

        let messages = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 0)
            .await
            .unwrap();
        assert!(messages.is_empty());

        let recorded = state.recorded.lock().unwrap();
        assert_eq!(
            recorded[0].query.get("limit").map(String::as_str),
            Some("1")
        );
        assert!(!recorded[0].query.contains_key("after"));

        server.abort();
    }

    #[tokio::test]
    async fn fetch_handles_429_rate_limit_from_json_and_header() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.get_replies.lock().unwrap();
            q.push(
                MockReply::json(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({ "message": "You are being rate limited.", "retry_after": 1.35 }),
                )
                .header("retry-after", "5"),
            );
            q.push(
                MockReply::json(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({ "message": "slow down" }),
                )
                .header("retry-after", "2.5"),
            );
        }

        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let err_json = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert_eq!(
            err_json,
            DiscordPassiveError::RateLimited {
                retry_after_ms: 1_350
            }
        );

        let err_header = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert_eq!(
            err_header,
            DiscordPassiveError::RateLimited {
                retry_after_ms: 2_500
            }
        );

        server.abort();
    }

    #[tokio::test]
    async fn fetch_maps_401_403_and_404_errors() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.get_replies.lock().unwrap();
            q.push(MockReply::json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "401: Unauthorized" }),
            ));
            q.push(MockReply::json(
                StatusCode::FORBIDDEN,
                json!({ "message": "Missing Access" }),
            ));
            q.push(MockReply::json(
                StatusCode::NOT_FOUND,
                json!({ "message": "Unknown Channel" }),
            ));
        }

        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let err401 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(
            err401,
            DiscordPassiveError::Unauthorized { status: 401, .. }
        ));
        assert!(err401.is_definite_not_sent());

        let err403 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(
            err403,
            DiscordPassiveError::Unauthorized { status: 403, .. }
        ));

        let err404 = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 10)
            .await
            .unwrap_err();
        assert!(matches!(err404, DiscordPassiveError::NotFound { .. }));

        server.abort();
    }

    #[tokio::test]
    async fn rejects_path_and_query_injection_before_hitting_network() {
        let (base_url, state, server) = spawn_mock_discord().await;
        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();

        for bad_channel in [
            "",
            "../users/@me",
            "12345/pins",
            "12345?limit=1",
            "12345#frag",
            "abc123",
            "123456789012345678901234567890123", // 33 digits
        ] {
            let err = client
                .fetch_messages_after(TEST_TOKEN, bad_channel, None, 10)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    DiscordPassiveError::InvalidInput {
                        field: "channel_id",
                        ..
                    }
                ),
                "expected channel_id rejection for {bad_channel:?}, got {err:?}"
            );
            let post_err = client
                .post_confirmed_reply(TEST_TOKEN, bad_channel, None, "hello")
                .await
                .unwrap_err();
            assert!(matches!(
                post_err,
                DiscordPassiveError::InvalidInput {
                    field: "channel_id",
                    ..
                }
            ));
        }

        for bad_after in ["", "123&before=1", "../123", "not-a-snowflake"] {
            let err = client
                .fetch_messages_after(TEST_TOKEN, "1234567890", Some(bad_after), 10)
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                DiscordPassiveError::InvalidInput {
                    field: "after_snowflake",
                    ..
                }
            ));
        }

        let bad_reply_ref = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", Some("123/evil"), "hello")
            .await
            .unwrap_err();
        assert!(matches!(
            bad_reply_ref,
            DiscordPassiveError::InvalidInput {
                field: "reply_to_message_id",
                ..
            }
        ));

        let empty_content = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "   \n  ")
            .await
            .unwrap_err();
        assert!(matches!(
            empty_content,
            DiscordPassiveError::InvalidInput {
                field: "content",
                ..
            }
        ));

        let too_long = "a".repeat(DISCORD_MAX_MESSAGE_CHARS + 1);
        let over_limit = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, &too_long)
            .await
            .unwrap_err();
        assert!(matches!(
            over_limit,
            DiscordPassiveError::InvalidInput {
                field: "content",
                ..
            }
        ));

        assert!(
            state.recorded.lock().unwrap().is_empty(),
            "invalid inputs must fail before any HTTP call"
        );
        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_sends_message_reference_and_empty_allowed_mentions() {
        let (base_url, state, server) = spawn_mock_discord().await;
        state.post_replies.lock().unwrap().push(MockReply::json(
            StatusCode::OK,
            json!({
                "id": "888888888888888888",
                "channel_id": "123456789012345678",
                "timestamp": "2026-12-12T02:00:00.000000+00:00"
            }),
        ));

        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let posted = client
            .post_confirmed_reply(
                TEST_TOKEN,
                "123456789012345678",
                Some("777777777777777777"),
                "@everyone confirmed reply",
            )
            .await
            .unwrap();

        assert_eq!(
            posted,
            DiscordPostedMessage {
                id: "888888888888888888".into(),
                channel_id: "123456789012345678".into(),
                timestamp: "2026-12-12T02:00:00.000000+00:00".into(),
            }
        );

        let recorded = state.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].method, "POST");
        assert_eq!(
            recorded[0].auth.as_deref(),
            Some(format!("Bot {TEST_TOKEN}").as_str())
        );
        let body = recorded[0].body.as_ref().unwrap();
        assert_eq!(body["content"], "@everyone confirmed reply");
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        assert_eq!(
            body["message_reference"],
            json!({ "message_id": "777777777777777777" })
        );

        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_distinguishes_4xx_rejected_from_5xx_and_timeout_ambiguous() {
        let (base_url, state, server) = spawn_mock_discord().await;
        {
            let mut q = state.post_replies.lock().unwrap();
            q.push(MockReply::json(
                StatusCode::BAD_REQUEST,
                json!({ "code": 50035, "message": "Invalid Form Body" }),
            ));
            q.push(MockReply::json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "message": "upstream overloaded" }),
            ));
        }

        let client = DiscordPassiveClient::with_config(DiscordPassiveConfig {
            base_url: base_url.clone(),
            request_timeout: Duration::from_millis(80),
            ..DiscordPassiveConfig::default()
        })
        .unwrap();

        let rejected = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(
            rejected,
            DiscordPassiveError::Rejected { status: 400, .. }
        ));
        assert!(rejected.is_definite_not_sent());
        assert!(!rejected.is_ambiguous());

        let server_err = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(server_err, DiscordPassiveError::Ambiguous { .. }));
        assert!(server_err.is_ambiguous());
        assert!(!server_err.is_definite_not_sent());

        // Timeout while request is in flight must also return Ambiguous (never auto-retry).
        *state.stall_post.lock().unwrap() = true;
        let timed_out = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(timed_out, DiscordPassiveError::Ambiguous { .. }));
        assert!(timed_out.is_ambiguous());

        server.abort();
    }

    #[tokio::test]
    async fn post_confirmed_reply_treats_connection_drop_as_ambiguous() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let drop_server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });

        let client = DiscordPassiveClient::with_base_url(format!("http://{addr}")).unwrap();
        let err = client
            .post_confirmed_reply(TEST_TOKEN, "1234567890", None, "hello")
            .await
            .unwrap_err();
        assert!(matches!(err, DiscordPassiveError::Ambiguous { .. }));
        assert!(err.is_ambiguous());

        let _ = drop_server.await;
    }

    #[tokio::test]
    async fn debug_and_error_outputs_never_leak_bot_token() {
        let token = DiscordPassiveToken::new(TEST_TOKEN);
        assert_eq!(format!("{token:?}"), "DiscordPassiveToken([redacted])");
        assert_eq!(format!("{token}"), "[redacted]");
        let header = token.authorization_header().unwrap();
        assert!(header.is_sensitive());

        let (base_url, state, server) = spawn_mock_discord().await;
        // Adversarial server echoes the bot token in its error body.
        state.get_replies.lock().unwrap().push(MockReply::json(
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("bad token echoed: Bot {TEST_TOKEN}") }),
        ));

        let client = DiscordPassiveClient::with_base_url(&base_url).unwrap();
        let client_debug = format!("{client:?}");
        assert!(!client_debug.contains(TEST_TOKEN));

        let err = client
            .fetch_messages_after(TEST_TOKEN, "1234567890", None, 5)
            .await
            .unwrap_err();
        let err_debug = format!("{err:?}");
        let err_display = format!("{err}");
        assert!(
            !err_debug.contains(TEST_TOKEN),
            "Debug must redact bot token: {err_debug}"
        );
        assert!(
            !err_display.contains(TEST_TOKEN),
            "Display must redact bot token: {err_display}"
        );

        server.abort();
    }

    #[test]
    fn secret_key_constant_matches_prd() {
        assert_eq!(
            DISCORD_PASSIVE_TOKEN_SECRET_KEY,
            "discord-passive-bot-token"
        );
    }
}
