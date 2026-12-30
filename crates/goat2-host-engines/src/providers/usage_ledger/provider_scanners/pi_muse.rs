use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::super::cursor::FileParserState;
use super::super::scanner::{non_empty_str, parse_timestamp};
use super::super::types::{TokenCounts, UsageEvent, UsageProvider};
use super::pi_token_count;

/// Parse one Pi or OMO session JSONL line, as GOAT 1 does (v1 packages/provider-pi/src/server/usage.ts:28-120 @
/// 916b5ccc1b2): a `session` line names the session; assistant messages and `usage` lines count under
/// `<provider>/<model>` (the response model when Pi recorded one); tool results, compactions and branch summaries
/// count under "Tools/summaries". Pi's input and cache counters are disjoint and reasoning is part of output. A
/// positive `cost.total` is the reported cost. Forks keep record ids and timestamps, so the key includes both.
pub fn parse_pi_line(
    value: &Value,
    parser: &mut FileParserState,
    provider: UsageProvider,
    session_fallback: &str,
) -> Option<UsageEvent> {
    let obj = value.as_object()?;
    let kind = obj.get("type")?.as_str()?;
    if kind == "session" {
        if let Some(id) = obj.get("id").and_then(non_empty_str) {
            parser.session_id = Some(id.to_owned());
        }
        return None;
    }
    let id = obj.get("id").and_then(non_empty_str)?;
    let timestamp_raw = obj.get("timestamp")?.as_str()?;
    let timestamp = parse_timestamp(obj.get("timestamp")?)?;
    let attributed = |source: &Map<String, Value>, rate: Option<&str>| -> Option<String> {
        let model_provider = source.get("provider").and_then(non_empty_str)?;
        let model = source.get("model").and_then(non_empty_str)?;
        Some(format!("{model_provider}/{}", rate.unwrap_or(model)))
    };
    let (source, model) = match kind {
        "message" => {
            let message = obj.get("message")?.as_object()?;
            match message.get("role")?.as_str()? {
                "assistant" => {
                    let rate = message.get("responseModel").and_then(non_empty_str);
                    (message, attributed(message, rate)?)
                }
                "toolResult" => (message, "Tools/summaries".to_owned()),
                _ => return None,
            }
        }
        "usage" => (obj, attributed(obj, None)?),
        "compaction" | "branch_summary" => (obj, "Tools/summaries".to_owned()),
        _ => return None,
    };
    let usage = source.get("usage")?.as_object()?;
    let output = pi_token_count(usage.get("output"));
    let reasoning = output.min(pi_token_count(usage.get("reasoning")));
    let tokens = TokenCounts {
        input_tokens: pi_token_count(usage.get("input")),
        cache_read_tokens: pi_token_count(usage.get("cacheRead")),
        cache_write_tokens: pi_token_count(usage.get("cacheWrite")),
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: output - reasoning,
        reasoning_tokens: reasoning,
    };
    let reported_cost_usd = usage
        .get("cost")
        .and_then(|cost| cost.get("total"))
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost > 0.0);
    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }
    let session_id = parser
        .session_id
        .clone()
        .unwrap_or_else(|| session_fallback.to_owned());
    Some(UsageEvent {
        provider,
        dedup_key: Some(format!(
            "{}:{id}:{timestamp_raw}:{model}",
            provider.as_str()
        )),
        model,
        session_id,
        timestamp: Some(timestamp),
        tokens,
        reported_cost_usd,
        accepted: true,
        credential_header_id: None,
    })
}

/// Parse one Muse `session.jsonl` runtime event (`model_completed` / `automated_review_completed`)
/// matching v1 `packages/provider-muse/src/server/usage.ts`.
pub fn parse_muse_line(
    value: &Value,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let obj = value.as_object()?;
    if obj.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    if obj.get("record_type").and_then(Value::as_str) != Some("event") {
        return None;
    }
    if obj.get("payload_type").and_then(Value::as_str) != Some("runtime.session") {
        return None;
    }
    if !matches!(
        obj.get("payload_schema_version").and_then(Value::as_u64),
        Some(1 | 3)
    ) {
        return None;
    }
    let id = obj.get("id").and_then(non_empty_str)?;
    let recorded_at_us = obj.get("recorded_at").and_then(Value::as_i64)?;
    if recorded_at_us < 0 {
        return None;
    }
    let stream = obj.get("stream")?.as_object()?;
    if stream.get("kind").and_then(Value::as_str) != Some("session") {
        return None;
    }
    let session_id = stream
        .get("id")
        .and_then(non_empty_str)
        .unwrap_or(session_fallback)
        .to_owned();
    let payload = obj.get("payload")?.as_object()?;
    let event = payload.get("event")?.as_object()?;
    if !matches!(
        event.get("kind").and_then(Value::as_str),
        Some("model_completed" | "automated_review_completed")
    ) {
        return None;
    }
    let model = event
        .get("model")
        .and_then(non_empty_str)
        .or_else(|| {
            event
                .get("model")
                .and_then(Value::as_object)
                .and_then(|m| m.get("model_id"))
                .and_then(non_empty_str)
        })?
        .to_owned();
    let usage = event.get("usage")?.as_object()?;

    let raw_input = pi_token_count(usage.get("input_tokens"));
    let cache_read_raw = pi_token_count(
        usage
            .get("cache_read_tokens")
            .or_else(|| usage.get("cached_input_tokens"))
            .or_else(|| usage.get("cached_tokens")),
    );
    let cache_read_tokens = raw_input.min(cache_read_raw);
    let cache_write_tokens = raw_input
        .saturating_sub(cache_read_tokens)
        .min(pi_token_count(usage.get("cache_write_tokens")));
    let input_tokens = raw_input
        .saturating_sub(cache_read_tokens)
        .saturating_sub(cache_write_tokens);
    let raw_output = pi_token_count(usage.get("output_tokens"));
    let reasoning_tokens = raw_output.min(pi_token_count(usage.get("reasoning_tokens")));
    let output_tokens = raw_output.saturating_sub(reasoning_tokens);

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens,
        reasoning_tokens,
    };
    if tokens.is_zero() {
        return None;
    }
    let timestamp = DateTime::from_timestamp_millis(recorded_at_us / 1_000).or(fallback_mtime);
    let dedup_id = payload
        .get("source_run_record_id")
        .and_then(non_empty_str)
        .unwrap_or(id);

    Some(UsageEvent {
        provider: UsageProvider::Other,
        model,
        session_id,
        dedup_key: Some(format!("muse:{dedup_id}")),
        timestamp,
        tokens,
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    })
}
