use chrono::{DateTime, Utc};
use serde_json::Value;

use super::super::cursor::FileParserState;
use super::super::scanner::non_empty_str;
use super::super::types::{TokenCounts, UsageEvent, UsageProvider};
use super::{
    first_cost_usd, first_timestamp, first_usage_object, read_u64_any, resolve_session_and_model,
};

const ANTIGRAVITY_USAGE_KEYS: &[&str] = &[
    "usage",
    "tokenUsage",
    "token_usage",
    "tokens",
    "usageMetadata",
    "usage_metadata",
];

/// Parse a single Antigravity `.jsonl` usage line.
pub fn parse_antigravity_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let payload = value.get("payload");
    let message = value.get("message");
    let (session_id, model) = resolve_session_and_model(
        parser,
        &[Some(value), payload],
        &[Some(value), payload, message],
        session_fallback,
    );

    let usage_obj = first_usage_object(
        &[Some(value), payload, message, value.get("response")],
        ANTIGRAVITY_USAGE_KEYS,
    )?;

    let is_gemini_metadata = usage_obj.contains_key("promptTokenCount")
        || usage_obj.contains_key("prompt_token_count")
        || usage_obj.contains_key("cachedContentTokenCount");

    let raw_input = read_u64_any(
        usage_obj,
        &[
            "inputTokens",
            "input_tokens",
            "input",
            "promptTokens",
            "prompt_tokens",
            "promptTokenCount",
            "prompt_token_count",
        ],
    )?;
    let cache_read = read_u64_any(
        usage_obj,
        &[
            "cacheReadTokens",
            "cache_read_tokens",
            "cacheReadInputTokens",
            "cache_read_input_tokens",
            "cachedInputTokens",
            "cached_input_tokens",
            "cachedContentTokenCount",
            "cached_content_token_count",
            "cached",
        ],
    )?;
    let cache_write = read_u64_any(
        usage_obj,
        &[
            "cacheWriteTokens",
            "cache_write_tokens",
            "cacheCreationInputTokens",
            "cache_creation_input_tokens",
        ],
    )?;
    let output = read_u64_any(
        usage_obj,
        &[
            "outputTokens",
            "output_tokens",
            "output",
            "completionTokens",
            "completion_tokens",
            "candidatesTokenCount",
            "candidates_token_count",
        ],
    )?;
    let reasoning = read_u64_any(
        usage_obj,
        &[
            "reasoningTokens",
            "reasoning_tokens",
            "thoughtsTokenCount",
            "thoughts_token_count",
            "thoughts",
            "thinkingTokens",
            "thinking_tokens",
        ],
    )?;

    let input_tokens = if is_gemini_metadata && raw_input >= cache_read {
        raw_input - cache_read
    } else {
        raw_input
    };

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: output,
        reasoning_tokens: reasoning,
    };

    let reported_cost_usd = first_cost_usd(&[Some(value), payload, message]);
    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }

    let id = value
        .get("id")
        .or_else(|| value.get("eventId"))
        .or_else(|| value.get("event_id"))
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("request_id"))
        .or_else(|| value.get("messageId"))
        .or_else(|| payload.and_then(|p| p.get("id").or_else(|| p.get("requestId"))))
        .and_then(non_empty_str);

    let dedup_key = id.map(|id| format!("antigravity:{id}"));
    let timestamp = first_timestamp(&[Some(value), payload], fallback_mtime);

    Some(UsageEvent {
        provider: UsageProvider::Antigravity,
        model,
        session_id,
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd,
        accepted: true,
        credential_header_id: None,
    })
}
