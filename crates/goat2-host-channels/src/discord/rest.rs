//! Discord REST v10 client with dynamic bucket rate limiting, zero-redirect hardening,
//! RFC 7578 multipart uploads, and `SendOutcome` classification (`Ambiguous` on post-write 5xx/net).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ChannelScopeOption;
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::attachments::{MultipartField, MultipartFile, build_multipart_form_data};

use super::SecretToken;
use super::format::{allowed_mentions_none, encode_reaction_emoji};
use super::rate_limit::{DISCORD_DEFAULT_RETRY_AFTER_MS, DiscordRateLimiter, parse_seconds_to_ms};

/// Canonical Discord REST API v10 base URL.
pub const DISCORD_API_BASE_URL: &str = "https://discord.com/api/v10";

/// Least-privilege BYOB Discord bot permissions bitmask:
/// `ADD_REACTIONS | VIEW_CHANNEL | SEND_MESSAGES | EMBED_LINKS | ATTACH_FILES |
///  READ_MESSAGE_HISTORY | CREATE_PUBLIC_THREADS | SEND_MESSAGES_IN_THREADS`.
pub const DISCORD_BYOB_PERMISSIONS: u64 =
    (1 << 6) | (1 << 10) | (1 << 11) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 35) | (1 << 38);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = "DiscordBot (https://trygoat.ai, 2.0)";

/// Verified Discord bot identity returned by `GET /users/@me`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordBotIdentity {
    pub bot_user_id: String,
    pub username: String,
    pub discriminator: Option<String>,
    pub global_name: Option<String>,
}

/// Gateway discovery payload returned by `GET /gateway/bot`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiscordGatewayBotInfo {
    pub url: String,
    #[serde(default = "default_shards")]
    pub shards: u32,
    #[serde(default)]
    pub session_start_limit: Option<DiscordSessionStartLimit>,
}

fn default_shards() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiscordSessionStartLimit {
    pub total: u32,
    pub remaining: u32,
    pub reset_after: u64,
    #[serde(default)]
    pub max_concurrency: u32,
}

/// Outbound Discord text message request (`POST /channels/{id}/messages`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordSendMessageRequest {
    pub channel_id: String,
    pub content: String,
    pub reply_to_message_id: Option<String>,
    pub components: Option<Vec<Value>>,
}

/// Outbound file payload for multipart Discord uploads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordOutboundFile {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Delivery classification for Discord outbound message/file sends.
///
/// Post-write network errors and HTTP 5xx map to [`SendOutcome::Ambiguous`] so the outbox ledger
/// never auto-retries a write that Discord may already have committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Delivered {
        message_id: String,
    },
    Retryable {
        message: String,
        retry_after_ms: u64,
    },
    Permanent {
        status: u16,
        code: Option<u64>,
        message: String,
    },
    Ambiguous {
        message: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DiscordRestError {
    #[error("invalid discord path segment: {0}")]
    InvalidSegment(String),
    #[error("invalid bot authorization token")]
    InvalidToken,
    #[error("discord API unauthorized ({status}): {message}")]
    Unauthorized { status: u16, message: String },
    #[error("discord API rate limited (retry after {retry_after_ms}ms)")]
    RateLimited { retry_after_ms: u64 },
    #[error("discord API HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("discord network error: {0}")]
    Network(String),
    #[error("discord response parse error: {0}")]
    Parse(String),
}

#[derive(Debug, Deserialize)]
struct DiscordUserPayload {
    id: String,
    username: String,
    #[serde(default)]
    discriminator: Option<String>,
    #[serde(default)]
    global_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DiscordChannelPayload {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    position: i64,
    #[serde(default)]
    permission_overwrites: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct DiscordMessageAck {
    id: String,
}

#[derive(Debug, Deserialize)]
struct DiscordErrorBody {
    #[serde(default)]
    code: Option<u64>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    retry_after: Option<f64>,
    #[serde(default)]
    global: Option<bool>,
}

#[derive(Debug, Serialize)]
struct MessageReference<'a> {
    message_id: &'a str,
    fail_if_not_exists: bool,
}

/// Builds a least-privilege BYOB Discord OAuth2 bot invite URL for `application_id`.
pub fn build_byob_invite_url(application_id: &str) -> String {
    let clean_id: String = application_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
        .collect();
    format!(
        "https://discord.com/oauth2/authorize?client_id={clean_id}&permissions={DISCORD_BYOB_PERMISSIONS}&scope=bot%20applications.commands"
    )
}

/// Async trait abstracting Discord REST v10 operations for testability and runtime injection.
#[async_trait]
pub trait DiscordApiClient: Send + Sync {
    async fn verify_bot_token(
        &self,
        token: &SecretToken,
    ) -> Result<DiscordBotIdentity, DiscordRestError>;

    async fn get_gateway_bot(
        &self,
        token: &SecretToken,
    ) -> Result<DiscordGatewayBotInfo, DiscordRestError>;

    async fn list_guild_channels(
        &self,
        token: &SecretToken,
        guild_id: &str,
    ) -> Result<Vec<ChannelScopeOption>, DiscordRestError>;

    async fn send_message(
        &self,
        token: &SecretToken,
        req: &DiscordSendMessageRequest,
    ) -> SendOutcome;

    async fn send_message_with_file(
        &self,
        token: &SecretToken,
        channel_id: &str,
        content: Option<&str>,
        reply_to_message_id: Option<&str>,
        file: &DiscordOutboundFile,
    ) -> SendOutcome;

    async fn send_interaction_followup_with_file(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: Option<&str>,
        file: &DiscordOutboundFile,
    ) -> SendOutcome;

    async fn ack_interaction_deferred(
        &self,
        _interaction_id: &str,
        _interaction_token: &str,
        _ephemeral: bool,
    ) -> Result<(), DiscordRestError> {
        Ok(())
    }

    async fn edit_interaction_original(
        &self,
        _application_id: &str,
        _interaction_token: &str,
        _content: &str,
    ) -> SendOutcome {
        SendOutcome::Permanent {
            status: 501,
            code: None,
            message: "interaction edit unsupported".into(),
        }
    }

    async fn send_interaction_followup(
        &self,
        _application_id: &str,
        _interaction_token: &str,
        _content: &str,
        _ephemeral: bool,
    ) -> SendOutcome {
        SendOutcome::Permanent {
            status: 501,
            code: None,
            message: "interaction followup unsupported".into(),
        }
    }

    async fn trigger_typing(
        &self,
        token: &SecretToken,
        channel_id: &str,
    ) -> Result<(), DiscordRestError>;

    async fn add_reaction(
        &self,
        token: &SecretToken,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), DiscordRestError>;

    async fn remove_own_reaction(
        &self,
        token: &SecretToken,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), DiscordRestError>;
}

/// Native Discord REST v10 HTTP client.
pub struct DiscordRestClient {
    pub(super) http: reqwest::Client,
    pub(super) base_url: String,
    pub(super) rate_limiter: Arc<DiscordRateLimiter>,
}

impl DiscordRestClient {
    pub fn new() -> Result<Self, DiscordRestError> {
        Self::with_base_url(DISCORD_API_BASE_URL)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self, DiscordRestError> {
        Self::with_base_url_and_limiter(base_url, Arc::new(DiscordRateLimiter::new()))
    }

    pub fn with_base_url_and_limiter(
        base_url: impl Into<String>,
        rate_limiter: Arc<DiscordRateLimiter>,
    ) -> Result<Self, DiscordRestError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            rate_limiter,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn rate_limiter(&self) -> &Arc<DiscordRateLimiter> {
        &self.rate_limiter
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        token: &SecretToken,
        route_key: &str,
        path: &str,
    ) -> Result<T, DiscordRestError> {
        let auth = token
            .bot_auth_header()
            .ok_or(DiscordRestError::InvalidToken)?;
        self.rate_limiter.acquire(route_key).await;
        let url = format!("{}{path}", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        self.handle_non_write_response(route_key, resp).await
    }

    async fn handle_non_write_response<T: for<'de> Deserialize<'de>>(
        &self,
        route_key: &str,
        resp: reqwest::Response,
    ) -> Result<T, DiscordRestError> {
        let status = resp.status();
        let headers = resp.headers().clone();
        self.rate_limiter.update_from_headers(route_key, &headers);
        let body = resp
            .text()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;

        if status == StatusCode::TOO_MANY_REQUESTS {
            let parsed = serde_json::from_str::<DiscordErrorBody>(&body).ok();
            let body_retry = parsed
                .as_ref()
                .and_then(|b| b.retry_after)
                .and_then(|s| parse_seconds_to_ms(&s.to_string()));
            let is_global = parsed.as_ref().and_then(|b| b.global).unwrap_or(false);
            let retry_after_ms = self
                .rate_limiter
                .record_429(route_key, &headers, body_retry, is_global);
            return Err(DiscordRestError::RateLimited { retry_after_ms });
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            let msg = extract_error_message(&body, status);
            return Err(DiscordRestError::Unauthorized {
                status: status.as_u16(),
                message: msg,
            });
        }
        if !status.is_success() {
            return Err(DiscordRestError::Http {
                status: status.as_u16(),
                message: extract_error_message(&body, status),
            });
        }

        serde_json::from_str(&body).map_err(|err| DiscordRestError::Parse(err.to_string()))
    }

    pub(super) async fn classify_send_response(
        &self,
        route_key: &str,
        result: Result<reqwest::Response, reqwest::Error>,
    ) -> SendOutcome {
        let resp = match result {
            Ok(resp) => resp,
            Err(err) => {
                // Network or timeout error after request dispatch: Discord may have committed it.
                return SendOutcome::Ambiguous {
                    message: format!("discord transport error: {}", err.without_url()),
                };
            }
        };

        let status = resp.status();
        let headers = resp.headers().clone();
        self.rate_limiter.update_from_headers(route_key, &headers);

        let body = match resp.text().await {
            Ok(text) => text,
            Err(err) => {
                return SendOutcome::Ambiguous {
                    message: format!("discord response read failed: {}", err.without_url()),
                };
            }
        };

        if status.is_success() {
            return match serde_json::from_str::<DiscordMessageAck>(&body) {
                Ok(ack) if !ack.id.trim().is_empty() => {
                    SendOutcome::Delivered { message_id: ack.id }
                }
                _ => SendOutcome::Ambiguous {
                    message: "discord returned 2xx without a message id".into(),
                },
            };
        }

        let err_body = serde_json::from_str::<DiscordErrorBody>(&body).ok();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let body_retry = err_body
                .as_ref()
                .and_then(|b| b.retry_after)
                .and_then(|s| parse_seconds_to_ms(&s.to_string()));
            let is_global = err_body.as_ref().and_then(|b| b.global).unwrap_or(false);
            let retry_after_ms = self
                .rate_limiter
                .record_429(route_key, &headers, body_retry, is_global);
            return SendOutcome::Retryable {
                message: extract_error_message(&body, status),
                retry_after_ms: retry_after_ms
                    .max(1)
                    .max(DISCORD_DEFAULT_RETRY_AFTER_MS.min(retry_after_ms)),
            };
        }

        if status.is_server_error() {
            return SendOutcome::Ambiguous {
                message: format!(
                    "discord server error {}: {}",
                    status.as_u16(),
                    extract_error_message(&body, status)
                ),
            };
        }

        SendOutcome::Permanent {
            status: status.as_u16(),
            code: err_body.and_then(|b| b.code),
            message: extract_error_message(&body, status),
        }
    }
}

#[async_trait]
pub trait DiscordToolApi: Send + Sync {
    async fn request(
        &self,
        token: &SecretToken,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, DiscordRestError>;
    async fn send(
        &self,
        token: &SecretToken,
        req: &DiscordSendMessageRequest,
        users: &[String],
    ) -> SendOutcome;
}

impl DiscordRestClient {
    async fn send_tool_message_inner(
        &self,
        token: &SecretToken,
        req: &DiscordSendMessageRequest,
        mentions: Value,
    ) -> SendOutcome {
        let channel_id = match validate_path_segment("channel_id", &req.channel_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let Some(auth) = token.bot_auth_header() else {
            return SendOutcome::Permanent {
                status: 401,
                code: None,
                message: "invalid bot authorization token".into(),
            };
        };

        let mut payload = json!({
            "content": req.content,
            "allowed_mentions": mentions,
        });
        if let Some(reply_id) = req
            .reply_to_message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            payload["message_reference"] = serde_json::to_value(MessageReference {
                message_id: reply_id,
                fail_if_not_exists: false,
            })
            .unwrap_or(Value::Null);
        }
        if let Some(components) = &req.components
            && !components.is_empty()
        {
            payload["components"] = Value::Array(components.clone());
        }

        let route_key = format!("POST /channels/{channel_id}/messages");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/channels/{channel_id}/messages", self.base_url);
        let result = self
            .http
            .post(&url)
            .header(AUTHORIZATION, auth)
            .json(&payload)
            .send()
            .await;
        self.classify_send_response(&route_key, result).await
    }
}

pub(super) fn tool_allowed_mentions(users: &[String]) -> Value {
    json!({"parse": [], "users": users, "replied_user": false})
}

#[async_trait]
impl DiscordToolApi for DiscordRestClient {
    async fn request(
        &self,
        token: &SecretToken,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, DiscordRestError> {
        let auth = token
            .bot_auth_header()
            .ok_or(DiscordRestError::InvalidToken)?;
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| DiscordRestError::Parse(e.to_string()))?;
        let route = format!("{} {}", method, path.split('?').next().unwrap_or(path));
        self.rate_limiter.acquire(&route).await;
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .header(AUTHORIZATION, auth);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let resp = request
            .send()
            .await
            .map_err(|e| DiscordRestError::Network(e.without_url().to_string()))?;
        if resp.status() == StatusCode::NO_CONTENT {
            self.rate_limiter
                .update_from_headers(&route, resp.headers());
            return Ok(Value::Null);
        }
        self.handle_non_write_response(&route, resp).await
    }
    async fn send(
        &self,
        token: &SecretToken,
        req: &DiscordSendMessageRequest,
        users: &[String],
    ) -> SendOutcome {
        self.send_tool_message_inner(token, req, tool_allowed_mentions(users))
            .await
    }
}

#[async_trait]
impl DiscordApiClient for DiscordRestClient {
    async fn verify_bot_token(
        &self,
        token: &SecretToken,
    ) -> Result<DiscordBotIdentity, DiscordRestError> {
        let user: DiscordUserPayload = self.get_json(token, "GET /users/@me", "/users/@me").await?;
        if user.id.trim().is_empty() || user.username.trim().is_empty() {
            return Err(DiscordRestError::Parse(
                "discord /users/@me missing id or username".into(),
            ));
        }
        Ok(DiscordBotIdentity {
            bot_user_id: user.id,
            username: user.username,
            discriminator: user.discriminator.filter(|d| !d.is_empty() && d != "0"),
            global_name: user.global_name.filter(|g| !g.trim().is_empty()),
        })
    }

    async fn get_gateway_bot(
        &self,
        token: &SecretToken,
    ) -> Result<DiscordGatewayBotInfo, DiscordRestError> {
        self.get_json(token, "GET /gateway/bot", "/gateway/bot")
            .await
    }

    async fn list_guild_channels(
        &self,
        token: &SecretToken,
        guild_id: &str,
    ) -> Result<Vec<ChannelScopeOption>, DiscordRestError> {
        let guild_id = validate_path_segment("guild_id", guild_id)?;
        let route_key = format!("GET /guilds/{guild_id}/channels");
        let path = format!("/guilds/{guild_id}/channels");
        let mut channels: Vec<DiscordChannelPayload> =
            self.get_json(token, &route_key, &path).await?;
        channels.sort_by_key(|c| c.position);

        let options = channels
            .into_iter()
            .filter_map(|ch| {
                let kind_label = match ch.kind {
                    0 => "text",
                    5 => "announcement",
                    10..=12 => "thread",
                    15 => "forum",
                    _ => return None,
                };
                let is_private = ch.kind == 12
                    || ch.permission_overwrites.iter().any(|ow| {
                        ow.get("id").and_then(Value::as_str) == Some(guild_id)
                            && ow
                                .get("deny")
                                .and_then(Value::as_str)
                                .and_then(|d| d.parse::<u64>().ok())
                                .is_some_and(|bits| (bits & (1 << 10)) != 0)
                    });
                Some(ChannelScopeOption {
                    id: ch.id,
                    name: ch.name.unwrap_or_else(|| "channel".to_owned()),
                    is_private,
                    is_member: true,
                    kind: Some(kind_label.to_owned()),
                })
            })
            .collect();
        Ok(options)
    }

    async fn send_message(
        &self,
        token: &SecretToken,
        req: &DiscordSendMessageRequest,
    ) -> SendOutcome {
        self.send_tool_message_inner(token, req, allowed_mentions_none())
            .await
    }

    async fn send_message_with_file(
        &self,
        token: &SecretToken,
        channel_id: &str,
        content: Option<&str>,
        reply_to_message_id: Option<&str>,
        file: &DiscordOutboundFile,
    ) -> SendOutcome {
        let channel_id = match validate_path_segment("channel_id", channel_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let Some(auth) = token.bot_auth_header() else {
            return SendOutcome::Permanent {
                status: 401,
                code: None,
                message: "invalid bot authorization token".into(),
            };
        };

        let payload_json = build_file_payload_json(content, reply_to_message_id, &file.filename);
        let multipart = build_multipart_form_data(
            &[MultipartField {
                name: "payload_json",
                value: &payload_json,
            }],
            &[MultipartFile {
                field_name: "files[0]",
                filename: &file.filename,
                content_type: &file.content_type,
                bytes: &file.bytes,
            }],
        );

        let route_key = format!("POST /channels/{channel_id}/messages");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/channels/{channel_id}/messages", self.base_url);
        let result = self
            .http
            .post(&url)
            .header(AUTHORIZATION, auth)
            .header(CONTENT_TYPE, multipart.content_type)
            .body(multipart.bytes)
            .send()
            .await;
        self.classify_send_response(&route_key, result).await
    }

    async fn send_interaction_followup_with_file(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: Option<&str>,
        file: &DiscordOutboundFile,
    ) -> SendOutcome {
        let app_id = match validate_path_segment("application_id", application_id) {
            Ok(id) => id,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };
        let token = match validate_path_segment("interaction_token", interaction_token) {
            Ok(tok) => tok,
            Err(err) => {
                return SendOutcome::Permanent {
                    status: 400,
                    code: None,
                    message: err.to_string(),
                };
            }
        };

        let payload_json = build_file_payload_json(content, None, &file.filename);
        let multipart = build_multipart_form_data(
            &[MultipartField {
                name: "payload_json",
                value: &payload_json,
            }],
            &[MultipartFile {
                field_name: "files[0]",
                filename: &file.filename,
                content_type: &file.content_type,
                bytes: &file.bytes,
            }],
        );

        // Token-free direct upload to Discord's scoped interaction webhook endpoint (zero bot token).
        let route_key = format!("POST /webhooks/{app_id}/interaction");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/webhooks/{app_id}/{token}", self.base_url);
        let result = self
            .http
            .post(&url)
            .header(CONTENT_TYPE, multipart.content_type)
            .body(multipart.bytes)
            .send()
            .await;
        self.classify_send_response(&route_key, result).await
    }

    async fn ack_interaction_deferred(
        &self,
        interaction_id: &str,
        interaction_token: &str,
        ephemeral: bool,
    ) -> Result<(), DiscordRestError> {
        self.ack_interaction_deferred_impl(interaction_id, interaction_token, ephemeral)
            .await
    }

    async fn edit_interaction_original(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: &str,
    ) -> SendOutcome {
        self.edit_interaction_original_impl(application_id, interaction_token, content)
            .await
    }

    async fn send_interaction_followup(
        &self,
        application_id: &str,
        interaction_token: &str,
        content: &str,
        ephemeral: bool,
    ) -> SendOutcome {
        self.send_interaction_followup_impl(application_id, interaction_token, content, ephemeral)
            .await
    }

    async fn trigger_typing(
        &self,
        token: &SecretToken,
        channel_id: &str,
    ) -> Result<(), DiscordRestError> {
        let channel_id = validate_path_segment("channel_id", channel_id)?;
        let auth = token
            .bot_auth_header()
            .ok_or(DiscordRestError::InvalidToken)?;
        let route_key = format!("POST /channels/{channel_id}/typing");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!("{}/channels/{channel_id}/typing", self.base_url);
        let resp = self
            .http
            .post(&url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        self.handle_empty_response(&route_key, resp).await
    }

    async fn add_reaction(
        &self,
        token: &SecretToken,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), DiscordRestError> {
        let channel_id = validate_path_segment("channel_id", channel_id)?;
        let message_id = validate_path_segment("message_id", message_id)?;
        let auth = token
            .bot_auth_header()
            .ok_or(DiscordRestError::InvalidToken)?;
        let encoded = encode_reaction_emoji(emoji);
        let route_key = format!("PUT /channels/{channel_id}/reactions");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!(
            "{}/channels/{channel_id}/messages/{message_id}/reactions/{encoded}/@me",
            self.base_url
        );
        let resp = self
            .http
            .put(&url)
            .header(AUTHORIZATION, auth)
            .header("Content-Length", "0")
            .send()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        self.handle_empty_response(&route_key, resp).await
    }

    async fn remove_own_reaction(
        &self,
        token: &SecretToken,
        channel_id: &str,
        message_id: &str,
        emoji: &str,
    ) -> Result<(), DiscordRestError> {
        let channel_id = validate_path_segment("channel_id", channel_id)?;
        let message_id = validate_path_segment("message_id", message_id)?;
        let auth = token
            .bot_auth_header()
            .ok_or(DiscordRestError::InvalidToken)?;
        let encoded = encode_reaction_emoji(emoji);
        let route_key = format!("DELETE /channels/{channel_id}/reactions");
        self.rate_limiter.acquire(&route_key).await;
        let url = format!(
            "{}/channels/{channel_id}/messages/{message_id}/reactions/{encoded}/@me",
            self.base_url
        );
        let resp = self
            .http
            .delete(&url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|err| DiscordRestError::Network(err.without_url().to_string()))?;
        self.handle_empty_response(&route_key, resp).await
    }
}

impl DiscordRestClient {
    pub(super) async fn handle_empty_response(
        &self,
        route_key: &str,
        resp: reqwest::Response,
    ) -> Result<(), DiscordRestError> {
        let status = resp.status();
        let headers = resp.headers().clone();
        self.rate_limiter.update_from_headers(route_key, &headers);
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let parsed = serde_json::from_str::<DiscordErrorBody>(&body).ok();
            let body_retry = parsed
                .as_ref()
                .and_then(|b| b.retry_after)
                .and_then(|s| parse_seconds_to_ms(&s.to_string()));
            let is_global = parsed.as_ref().and_then(|b| b.global).unwrap_or(false);
            let retry_after_ms = self
                .rate_limiter
                .record_429(route_key, &headers, body_retry, is_global);
            return Err(DiscordRestError::RateLimited { retry_after_ms });
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(DiscordRestError::Unauthorized {
                status: status.as_u16(),
                message: extract_error_message(&body, status),
            });
        }
        Err(DiscordRestError::Http {
            status: status.as_u16(),
            message: extract_error_message(&body, status),
        })
    }
}

fn build_file_payload_json(
    content: Option<&str>,
    reply_to_message_id: Option<&str>,
    filename: &str,
) -> String {
    let mut obj = json!({
        "allowed_mentions": allowed_mentions_none(),
        "attachments": [{ "id": 0, "filename": filename }],
    });
    if let Some(text) = content.filter(|t| !t.is_empty()) {
        obj["content"] = Value::String(text.to_owned());
    }
    if let Some(reply_id) = reply_to_message_id.map(str::trim).filter(|s| !s.is_empty()) {
        obj["message_reference"] = json!({
            "message_id": reply_id,
            "fail_if_not_exists": false,
        });
    }
    obj.to_string()
}

pub(super) fn validate_path_segment<'a>(
    label: &str,
    raw: &'a str,
) -> Result<&'a str, DiscordRestError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('%')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(DiscordRestError::InvalidSegment(label.to_owned()));
    }
    Ok(trimmed)
}

fn extract_error_message(body: &str, status: StatusCode) -> String {
    if let Ok(parsed) = serde_json::from_str::<DiscordErrorBody>(body)
        && let Some(msg) = parsed.message.filter(|m| !m.trim().is_empty())
    {
        return msg;
    }
    status
        .canonical_reason()
        .unwrap_or("discord api error")
        .to_owned()
}
