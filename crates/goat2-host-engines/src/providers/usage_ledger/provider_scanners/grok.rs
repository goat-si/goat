use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::super::cursor::FileParserState;
use super::super::scanner::{non_empty_str, parse_timestamp};
use super::super::types::{TokenCounts, UsageEvent, UsageProvider};
use super::{
    first_cost_usd, first_timestamp, first_usage_object, pi_token_count, read_u64_any,
    resolve_session_and_model,
};

/// Grok reports turn costs in `costUsdTicks` where `10_000_000_000` ticks = $1.00 USD
/// (matching v1 `packages/provider-grok/src/server/usage.ts`).
const GROK_COST_USD_TICKS_PER_DOLLAR: f64 = 10_000_000_000.0;

const GROK_USAGE_KEYS: &[&str] = &["usage", "tokenUsage", "token_usage", "tokens"];

fn grok_cost_ticks_to_usd(value: Option<&Value>) -> Option<f64> {
    let ticks = value.and_then(Value::as_f64)?;
    (ticks.is_finite() && ticks >= 0.0).then_some(ticks / GROK_COST_USD_TICKS_PER_DOLLAR)
}

#[derive(Debug, Clone, Copy)]
struct GrokTurnTotals {
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    cache_creation_tokens: u64,
    reasoning_tokens: u64,
    cost_usd_ticks: Option<f64>,
}

fn read_camel_or_snake_tokens(obj: &Map<String, Value>, camel: &str, snake: &str) -> u64 {
    pi_token_count(obj.get(camel).or_else(|| obj.get(snake)))
}

fn read_grok_turn_totals(obj: &Map<String, Value>) -> GrokTurnTotals {
    GrokTurnTotals {
        input_tokens: read_camel_or_snake_tokens(obj, "inputTokens", "input_tokens"),
        output_tokens: read_camel_or_snake_tokens(obj, "outputTokens", "output_tokens"),
        cached_read_tokens: read_camel_or_snake_tokens(
            obj,
            "cachedReadTokens",
            "cached_read_tokens",
        ),
        cache_creation_tokens: read_camel_or_snake_tokens(
            obj,
            "cacheCreationTokens",
            "cache_creation_tokens",
        ),
        reasoning_tokens: read_camel_or_snake_tokens(obj, "reasoningTokens", "reasoning_tokens"),
        cost_usd_ticks: obj
            .get("costUsdTicks")
            .or_else(|| obj.get("cost_usd_ticks"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0),
    }
}

fn grok_turn_totals_to_counts(totals: GrokTurnTotals) -> TokenCounts {
    let cache_read_tokens = totals.cached_read_tokens;
    let cache_write_tokens = totals.cache_creation_tokens;
    // Grok reports `inputTokens` inclusive of cached portions, and `outputTokens` inclusive of reasoning.
    let input_tokens = totals
        .input_tokens
        .saturating_sub(cache_read_tokens.saturating_add(cache_write_tokens));
    let reasoning_tokens = totals.output_tokens.min(totals.reasoning_tokens);
    let output_tokens = totals.output_tokens.saturating_sub(reasoning_tokens);
    TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens,
        reasoning_tokens,
    }
}

/// Parse Grok CLI `updates.jsonl` `_x.ai/session/update` `turn_completed` envelopes into
/// per-model [`UsageEvent`]s (matching v1 `packages/provider-grok/src/server/usage.ts`).
fn parse_grok_turn_completed_events(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<Vec<UsageEvent>> {
    let params = value.get("params")?.as_object()?;
    let update = params.get("update")?.as_object()?;
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("turn_completed") {
        return None;
    }
    let usage = update.get("usage")?.as_object()?;

    if let Some(sid) = params.get("sessionId").and_then(non_empty_str) {
        parser.session_id = Some(sid.to_owned());
    }
    let session_id = params
        .get("sessionId")
        .and_then(non_empty_str)
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());
    let prompt_id = update.get("prompt_id").and_then(non_empty_str);

    let timestamp = params
        .get("_meta")
        .and_then(|m| m.get("agentTimestampMs"))
        .and_then(parse_timestamp)
        .or_else(|| value.get("timestamp").and_then(parse_timestamp))
        .or(fallback_mtime);
    let ts_ms = timestamp.map(|dt| dt.timestamp_millis()).unwrap_or(0);

    let top_level = read_grok_turn_totals(usage);
    let mut model_entries: Vec<(String, GrokTurnTotals)> = Vec::new();
    if let Some(model_usage) = usage.get("modelUsage").and_then(Value::as_object) {
        for (model, raw) in model_usage {
            let trimmed = model.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(obj) = raw.as_object() {
                model_entries.push((trimmed.to_owned(), read_grok_turn_totals(obj)));
            }
        }
        model_entries.sort_by(|a, b| a.0.cmp(&b.0));
    }

    if model_entries.is_empty() {
        let tokens = grok_turn_totals_to_counts(top_level);
        let reported_cost_usd = grok_cost_ticks_to_usd(
            usage
                .get("costUsdTicks")
                .or_else(|| usage.get("cost_usd_ticks")),
        );
        if tokens.is_zero() && reported_cost_usd.is_none() {
            return Some(Vec::new());
        }
        let model = parser
            .last_model
            .clone()
            .unwrap_or_else(|| "grok".to_owned());
        let dedup_key = prompt_id.map(|pid| format!("grok:{session_id}:{pid}:{ts_ms}:{model}"));
        return Some(vec![UsageEvent {
            provider: UsageProvider::Grok,
            model,
            session_id,
            dedup_key,
            timestamp,
            tokens,
            reported_cost_usd,
            accepted: true,
            credential_header_id: None,
        }]);
    }

    let top_level_cost = top_level
        .cost_usd_ticks
        .map(|t| t / GROK_COST_USD_TICKS_PER_DOLLAR);
    let mut used_ticked_cost = 0.0f64;
    let mut unticked_tokens: u64 = 0;
    for (_, entry_totals) in &model_entries {
        let counts = grok_turn_totals_to_counts(*entry_totals);
        let total = counts.total_tokens();
        if total == 0 {
            continue;
        }
        if let Some(ticks) = entry_totals.cost_usd_ticks {
            used_ticked_cost += ticks / GROK_COST_USD_TICKS_PER_DOLLAR;
        } else {
            unticked_tokens = unticked_tokens.saturating_add(total);
        }
    }
    let remaining_cost = top_level_cost.map(|c| (c - used_ticked_cost).max(0.0));

    let mut out = Vec::with_capacity(model_entries.len());
    for (model, entry_totals) in model_entries {
        let tokens = grok_turn_totals_to_counts(entry_totals);
        let total = tokens.total_tokens();
        if total == 0 && entry_totals.cost_usd_ticks.is_none() {
            continue;
        }
        let mut reported_cost_usd = entry_totals
            .cost_usd_ticks
            .map(|t| t / GROK_COST_USD_TICKS_PER_DOLLAR);
        if reported_cost_usd.is_none()
            && let Some(rem) = remaining_cost
            && unticked_tokens > 0
        {
            reported_cost_usd = Some(rem * (total as f64 / unticked_tokens as f64));
        }
        let dedup_key = prompt_id.map(|pid| format!("grok:{session_id}:{pid}:{ts_ms}:{model}"));
        out.push(UsageEvent {
            provider: UsageProvider::Grok,
            model,
            session_id: session_id.clone(),
            dedup_key,
            timestamp,
            tokens,
            reported_cost_usd,
            accepted: true,
            credential_header_id: None,
        });
    }
    Some(out)
}

/// Parse a single Grok CLI `.jsonl` line into zero, one, or multiple normalized [`UsageEvent`]s
/// (supporting both `updates.jsonl` `_x.ai/session/update` `turn_completed` records with
/// multi-model `modelUsage` and flat JSONL usage records).
pub fn parse_grok_line_events(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Vec<UsageEvent> {
    if let Some(events) =
        parse_grok_turn_completed_events(value, parser, session_fallback, fallback_mtime)
    {
        return events;
    }
    parse_grok_line(value, parser, session_fallback, fallback_mtime)
        .into_iter()
        .collect()
}

/// Parse a single Grok CLI `.jsonl` usage line into a normalized [`UsageEvent`].
pub fn parse_grok_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    if let Some(events) =
        parse_grok_turn_completed_events(value, parser, session_fallback, fallback_mtime)
    {
        return events.into_iter().next();
    }
    let payload = value.get("payload");
    let response = value.get("response");
    let (session_id, model) = resolve_session_and_model(
        parser,
        &[Some(value), payload],
        &[Some(value), payload, response],
        session_fallback,
    );

    let usage_obj = first_usage_object(&[Some(value), payload, response], GROK_USAGE_KEYS)
        .or_else(|| value.as_object())?;

    let prompt_details = usage_obj
        .get("prompt_tokens_details")
        .or_else(|| usage_obj.get("promptTokensDetails"))
        .and_then(Value::as_object);
    let completion_details = usage_obj
        .get("completion_tokens_details")
        .or_else(|| usage_obj.get("completionTokensDetails"))
        .and_then(Value::as_object);

    let has_prompt_key =
        usage_obj.contains_key("prompt_tokens") || usage_obj.contains_key("promptTokens");
    let raw_input = read_u64_any(
        usage_obj,
        &[
            "prompt_tokens",
            "promptTokens",
            "input_tokens",
            "inputTokens",
            "input",
        ],
    )?;
    let cache_read_direct = read_u64_any(
        usage_obj,
        &[
            "cached_prompt_tokens",
            "cachedPromptTokens",
            "cache_read_tokens",
            "cacheReadTokens",
            "cached_input_tokens",
            "cachedInputTokens",
        ],
    )?;
    let cache_read_details = match prompt_details {
        Some(d) => read_u64_any(d, &["cached_tokens", "cachedTokens"])?,
        None => 0,
    };
    let cache_read_tokens = if cache_read_direct > 0 {
        cache_read_direct
    } else {
        cache_read_details
    };

    let cache_write_tokens = read_u64_any(
        usage_obj,
        &[
            "cache_write_tokens",
            "cacheWriteTokens",
            "cache_creation_input_tokens",
        ],
    )?;

    let raw_output = read_u64_any(
        usage_obj,
        &[
            "completion_tokens",
            "completionTokens",
            "output_tokens",
            "outputTokens",
            "output",
        ],
    )?;
    let reasoning_direct = read_u64_any(
        usage_obj,
        &[
            "reasoning_tokens",
            "reasoningTokens",
            "thinking_tokens",
            "thinkingTokens",
        ],
    )?;
    let reasoning_details = match completion_details {
        Some(d) => read_u64_any(d, &["reasoning_tokens", "reasoningTokens"])?,
        None => 0,
    };
    let reasoning_tokens = if reasoning_direct > 0 {
        reasoning_direct
    } else {
        reasoning_details
    };

    let input_tokens =
        if (has_prompt_key || cache_read_details > 0) && raw_input >= cache_read_tokens {
            raw_input - cache_read_tokens
        } else {
            raw_input
        };
    let total_reported = read_u64_any(usage_obj, &["total_tokens", "totalTokens"])?;
    let output_tokens = if reasoning_details > 0
        && raw_output >= reasoning_tokens
        && (total_reported == 0 || total_reported <= raw_input.saturating_add(raw_output))
    {
        raw_output - reasoning_tokens
    } else {
        raw_output
    };

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens,
        reasoning_tokens,
    };

    let reported_cost_usd = first_cost_usd(&[Some(value), payload, response]);
    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }

    let id = value
        .get("id")
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("request_id"))
        .or_else(|| payload.and_then(|p| p.get("id").or_else(|| p.get("requestId"))))
        .and_then(non_empty_str);
    let dedup_key = id.map(|id| format!("grok:{id}"));
    let timestamp = first_timestamp(&[Some(value), payload], fallback_mtime);

    Some(UsageEvent {
        provider: UsageProvider::Grok,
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
