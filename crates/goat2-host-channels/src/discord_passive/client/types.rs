use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use goat2_secret_redaction::redact_diagnostic;
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::protocol::build_bot_auth_header;

/// Write-only secret key stored in `FileSecretStore` for passive Discord REST polling and
/// human-confirmed draft replies.
pub const DISCORD_PASSIVE_TOKEN_SECRET_KEY: &str = "discord-passive-bot-token";

pub const DISCORD_API_V10_BASE_URL: &str = "https://discord.com/api/v10";

pub const DISCORD_MAX_FETCH_LIMIT: u8 = 50;

pub const DISCORD_MAX_MESSAGE_CHARS: usize = 2_000;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_USER_AGENT: &str = "GOAT2-DiscordPassive (https://goat.si, 1.0)";
const MAX_SNOWFLAKE_LEN: usize = 32;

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

/// Confirmation returned by [`super::DiscordPassiveClient::post_confirmed_reply`] when Discord
/// accepts a human-confirmed message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordPostedMessage {
    pub id: String,
    pub channel_id: String,
    pub timestamp: String,
}

/// Errors returned by [`super::DiscordPassiveClient`].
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
