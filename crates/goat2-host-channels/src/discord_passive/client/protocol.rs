use goat2_secret_redaction::{redact_diagnostic, redact_exact_needles};
use reqwest::header::{HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use serde_json::Value;
use zeroize::Zeroizing;

use super::types::{DiscordPassiveError, DiscordPassiveMessage};

const DEFAULT_RETRY_AFTER_MS: u64 = 1_000;
const MAX_RETRY_AFTER_MS: u64 = 300_000;
const MAX_ERROR_SNIPPET_CHARS: usize = 240;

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
pub(super) struct RawDiscordMessage {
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
    pub(super) fn into_passive_message(self, requested_channel_id: &str) -> DiscordPassiveMessage {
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
pub(super) struct RawPostedMessage {
    #[serde(default)]
    pub(super) id: String,
    #[serde(default)]
    pub(super) channel_id: String,
    #[serde(default)]
    pub(super) timestamp: String,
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

pub(super) fn build_bot_auth_header(raw_token: &str) -> Result<HeaderValue, DiscordPassiveError> {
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

pub(super) fn sanitize_error_text(raw: &str, token: &str) -> String {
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

pub(super) fn classify_http_error(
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
