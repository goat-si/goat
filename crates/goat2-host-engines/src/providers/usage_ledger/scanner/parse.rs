//! Normalizes one Codex or Claude record into usage events, plus shared field readers.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use crate::providers::usage_ledger::cursor::{CodexCumulativeTotals, FileParserState};
use crate::providers::usage_ledger::refused::{LoggedError, is_refused};
use crate::providers::usage_ledger::types::{TokenCounts, UsageEvent, UsageProvider};

use super::{CODEX_FORK_BURST_WINDOW_MS, EPOCH_MILLIS_THRESHOLD};

pub(super) fn parse_codex_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let record_type = value.get("type").and_then(Value::as_str)?;
    let payload = value.get("payload");

    match record_type {
        "session_meta" => {
            if parser.saw_session_meta {
                // Ancestor session_meta copied into a forked/subagent rollout must not
                // overwrite the child rollout's session_id.
                if parser.last_model.is_none()
                    && let Some(model) = payload
                        .and_then(|p| p.get("model"))
                        .or_else(|| value.get("model"))
                        .and_then(non_empty_str)
                {
                    parser.last_model = Some(model.to_owned());
                }
                return None;
            }

            parser.saw_session_meta = true;
            if let Some(id) = payload
                .and_then(|p| p.get("id"))
                .or_else(|| value.get("id"))
                .and_then(non_empty_str)
            {
                parser.session_id = Some(id.to_owned());
            }
            if let Some(model) = payload
                .and_then(|p| p.get("model"))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
            {
                parser.last_model = Some(model.to_owned());
            }
            if is_codex_fork_or_subagent_meta(value, payload) {
                parser.suppress_fork_copies = true;
                parser.fork_copy_anchor_ms = extract_codex_timestamp_ms(value, payload);
            }
            None
        }
        "turn_context" => {
            if let Some(model) = payload
                .and_then(|p| p.get("model"))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
            {
                parser.last_model = Some(model.to_owned());
            }
            if parser.session_id.is_none()
                && let Some(sid) = payload
                    .and_then(get_session_id_field)
                    .or_else(|| get_session_id_field(value))
            {
                parser.session_id = Some(sid.to_owned());
            }
            None
        }
        "token_usage_record" => {
            if let Some(model) = payload
                .and_then(|p| p.get("model"))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
            {
                parser.last_model = Some(model.to_owned());
            }
            if parser.session_id.is_none()
                && let Some(sid) = payload
                    .and_then(|p| {
                        get_session_id_field(p).or_else(|| {
                            p.get("thread_id")
                                .or_else(|| p.get("threadId"))
                                .and_then(non_empty_str)
                        })
                    })
                    .or_else(|| get_session_id_field(value))
            {
                parser.session_id = Some(sid.to_owned());
            }
            // Paired with `event_msg:token_count` carrying cumulative totals; never double-count.
            None
        }
        "event_msg" | "token_count" => {
            let info = if record_type == "event_msg" {
                let p = payload?;
                if p.get("type").and_then(Value::as_str) != Some("token_count") {
                    return None;
                }
                p.get("info")?
            } else {
                value
                    .get("info")
                    .or_else(|| payload.and_then(|p| p.get("info")))?
            };

            let info_obj = info.as_object()?;

            let model = info_obj
                .get("model")
                .or_else(|| payload.and_then(|p| p.get("model")))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
                .map(|m| {
                    parser.last_model = Some(m.to_owned());
                    m.to_owned()
                })
                .or_else(|| parser.last_model.clone())
                .unwrap_or_else(|| "unknown".to_owned());

            let session_id = payload
                .and_then(get_session_id_field)
                .or_else(|| get_session_id_field(value))
                .map(|sid| {
                    if parser.session_id.is_none() {
                        parser.session_id = Some(sid.to_owned());
                    }
                    sid.to_owned()
                })
                .or_else(|| parser.session_id.clone())
                .unwrap_or_else(|| session_fallback.to_owned());

            let total_usage =
                parse_optional_codex_totals(info_obj, "total_token_usage", "totalTokenUsage")
                    .ok()?;
            let last_usage =
                parse_optional_codex_totals(info_obj, "last_token_usage", "lastTokenUsage").ok()?;

            let event_ts_ms = extract_codex_timestamp_ms(value, payload);
            if parser.suppress_fork_copies {
                let ended = match (parser.fork_copy_anchor_ms, event_ts_ms) {
                    (Some(anchor), Some(ev_ms)) => {
                        ev_ms.saturating_sub(anchor) >= CODEX_FORK_BURST_WINDOW_MS
                    }
                    _ => false,
                };
                if ended {
                    parser.suppress_fork_copies = false;
                    parser.fork_copy_anchor_ms = None;
                } else {
                    if let Some(ev_ms) = event_ts_ms {
                        parser.fork_copy_anchor_ms = Some(match parser.fork_copy_anchor_ms {
                            Some(anchor) => anchor.max(ev_ms),
                            None => ev_ms,
                        });
                    }
                    if let Some(total) = total_usage {
                        parser.last_codex_totals = Some(total);
                    }
                    return None;
                }
            }

            let delta = if let Some(total) = total_usage {
                let computed = match parser.last_codex_totals {
                    Some(prev) if prev == total => return None,
                    Some(prev)
                        if total.input_tokens >= prev.input_tokens
                            && total.cached_input_tokens >= prev.cached_input_tokens
                            && total.cache_write_input_tokens >= prev.cache_write_input_tokens
                            && total.output_tokens >= prev.output_tokens
                            && total.reasoning_output_tokens >= prev.reasoning_output_tokens =>
                    {
                        CodexCumulativeTotals {
                            input_tokens: total.input_tokens - prev.input_tokens,
                            cached_input_tokens: total.cached_input_tokens
                                - prev.cached_input_tokens,
                            cache_write_input_tokens: total.cache_write_input_tokens
                                - prev.cache_write_input_tokens,
                            output_tokens: total.output_tokens - prev.output_tokens,
                            reasoning_output_tokens: total.reasoning_output_tokens
                                - prev.reasoning_output_tokens,
                            total_tokens: total.total_tokens.saturating_sub(prev.total_tokens),
                        }
                    }
                    Some(_) => last_usage.unwrap_or(total),
                    None => total,
                };
                parser.last_codex_totals = Some(total);
                computed
            } else {
                last_usage?
            };

            let cache_read_tokens = delta.cached_input_tokens;
            let cache_write_tokens = delta.cache_write_input_tokens;
            let input_tokens = delta
                .input_tokens
                .saturating_sub(cache_read_tokens.saturating_add(cache_write_tokens));
            let (output_tokens, reasoning_tokens) = if delta.output_tokens
                >= delta.reasoning_output_tokens
                && (delta.total_tokens == 0
                    || delta.total_tokens <= delta.input_tokens.saturating_add(delta.output_tokens))
            {
                (
                    delta.output_tokens - delta.reasoning_output_tokens,
                    delta.reasoning_output_tokens,
                )
            } else {
                (delta.output_tokens, delta.reasoning_output_tokens)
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

            if tokens.is_zero() {
                return None;
            }

            let timestamp = value
                .get("timestamp")
                .and_then(parse_timestamp)
                .or_else(|| {
                    payload
                        .and_then(|p| p.get("timestamp"))
                        .and_then(parse_timestamp)
                })
                .or(fallback_mtime);

            let reported_cost_usd = payload
                .and_then(extract_cost_usd)
                .or_else(|| extract_cost_usd(info))
                .or_else(|| extract_cost_usd(value));

            // Deduplicate Codex rollouts copied between `sessions/` and `archived_sessions/`
            // (or re-scanned across profiles) using ordinal or cumulative totals + timestamp.
            let ordinal = value.get("ordinal").and_then(Value::as_u64);
            let dedup_key = if let Some(ord) = ordinal {
                Some(format!("codex:{session_id}:ord:{ord}"))
            } else if let Some(total) = total_usage {
                let ts_key = event_ts_ms.unwrap_or(0);
                Some(format!(
                    "codex:{session_id}:tot:{ts_key}:{}:{}:{}:{}:{}",
                    total.input_tokens,
                    total.cached_input_tokens,
                    total.cache_write_input_tokens,
                    total.output_tokens,
                    total.reasoning_output_tokens
                ))
            } else {
                None
            };

            Some(UsageEvent {
                provider: UsageProvider::Codex,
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
        _ => None,
    }
}

pub(super) fn parse_claude_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let line_session_id = get_session_id_field(value);
    if let Some(sid) = line_session_id {
        parser.session_id = Some(sid.to_owned());
    }

    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return None;
    }

    let message = value.get("message");
    let usage = message
        .and_then(|m| m.get("usage"))
        .or_else(|| value.get("usage"))?;
    let usage_map = usage.as_object()?;

    let model = message
        .and_then(|m| m.get("model"))
        .or_else(|| value.get("model"))
        .and_then(non_empty_str)
        .map(|m| {
            parser.last_model = Some(m.to_owned());
            m.to_owned()
        })
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    let input_tokens = read_u64_field(usage_map, "input_tokens", "inputTokens").ok()?;
    let cache_read_tokens =
        read_u64_field(usage_map, "cache_read_input_tokens", "cacheReadInputTokens").ok()?;
    let mut cache_write_tokens = read_u64_field(
        usage_map,
        "cache_creation_input_tokens",
        "cacheCreationInputTokens",
    )
    .ok()?;
    let output_tokens = read_u64_field(usage_map, "output_tokens", "outputTokens").ok()?;

    let (cache_write_5m_tokens, cache_write_1h_tokens) = match usage_map
        .get("cache_creation")
        .or_else(|| usage_map.get("cacheCreation"))
    {
        None | Some(Value::Null) => (None, None),
        Some(Value::Object(cc)) => {
            let w5 =
                read_optional_u64_field(cc, "ephemeral_5m_input_tokens", "ephemeral5mInputTokens")
                    .ok()?;
            let w1h =
                read_optional_u64_field(cc, "ephemeral_1h_input_tokens", "ephemeral1hInputTokens")
                    .ok()?;
            (w5, w1h)
        }
        Some(_) => return None,
    };

    if cache_write_tokens == 0
        && (cache_write_5m_tokens.is_some() || cache_write_1h_tokens.is_some())
    {
        cache_write_tokens = cache_write_5m_tokens
            .unwrap_or(0)
            .saturating_add(cache_write_1h_tokens.unwrap_or(0));
    }

    let reasoning_tokens =
        match read_optional_u64_field(usage_map, "reasoning_tokens", "reasoningTokens").ok()? {
            Some(v) => v,
            None => read_u64_field(usage_map, "thinking_tokens", "thinkingTokens").ok()?,
        };

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens,
        cache_write_1h_tokens,
        output_tokens,
        reasoning_tokens,
    };

    let reported_cost_usd = extract_cost_usd(value);
    // A synthetic line that stands for a request the API answered with an error.
    let error = (value.get("isApiErrorMessage") == Some(&Value::Bool(true))).then(|| LoggedError {
        status: ["apiErrorStatus", "api_error_status"]
            .into_iter()
            .find_map(|key| value.get(key).and_then(Value::as_u64)),
    });
    let refused = is_refused(error, &tokens, reported_cost_usd);
    if tokens.is_zero() && !refused {
        return None;
    }

    let message_id = message.and_then(|m| m.get("id")).and_then(non_empty_str);
    let request_id = value
        .get("requestId")
        .or_else(|| value.get("request_id"))
        .or_else(|| message.and_then(|m| m.get("requestId")))
        .or_else(|| message.and_then(|m| m.get("request_id")))
        .and_then(non_empty_str);

    let dedup_key = match (message_id, request_id) {
        (Some(mid), Some(rid)) => Some(format!("claude:{mid}:{rid}")),
        (Some(mid), None) => Some(format!("claude:{mid}")),
        (None, Some(rid)) => Some(format!("claude:req:{rid}")),
        (None, None) => None,
    };

    let timestamp = value
        .get("timestamp")
        .and_then(parse_timestamp)
        .or(fallback_mtime);

    let session_id = line_session_id
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

    Some(UsageEvent {
        provider: UsageProvider::Claude,
        model,
        session_id,
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd,
        accepted: !refused,
        credential_header_id: None,
    })
}

fn parse_optional_codex_totals(
    map: &Map<String, Value>,
    snake_key: &str,
    camel_key: &str,
) -> Result<Option<CodexCumulativeTotals>, ()> {
    match map.get(snake_key).or_else(|| map.get(camel_key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(obj)) => Ok(Some(CodexCumulativeTotals {
            input_tokens: read_u64_field(obj, "input_tokens", "inputTokens")?,
            cached_input_tokens: read_u64_field(obj, "cached_input_tokens", "cachedInputTokens")?,
            cache_write_input_tokens: match read_optional_u64_field(
                obj,
                "cache_write_input_tokens",
                "cacheWriteInputTokens",
            )? {
                Some(v) => v,
                None => read_u64_field(
                    obj,
                    "cache_creation_input_tokens",
                    "cacheCreationInputTokens",
                )?,
            },
            output_tokens: read_u64_field(obj, "output_tokens", "outputTokens")?,
            reasoning_output_tokens: read_u64_field(
                obj,
                "reasoning_output_tokens",
                "reasoningOutputTokens",
            )?,
            total_tokens: read_u64_field(obj, "total_tokens", "totalTokens")?,
        })),
        Some(_) => Err(()),
    }
}

fn read_u64_field(map: &Map<String, Value>, snake_key: &str, camel_key: &str) -> Result<u64, ()> {
    Ok(read_optional_u64_field(map, snake_key, camel_key)?.unwrap_or(0))
}

pub fn read_optional_u64_field(
    map: &Map<String, Value>,
    snake_key: &str,
    camel_key: &str,
) -> Result<Option<u64>, ()> {
    match map.get(snake_key).or_else(|| map.get(camel_key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => num.as_u64().map(Some).ok_or(()),
        Some(_) => Err(()),
    }
}

fn get_session_id_field(value: &Value) -> Option<&str> {
    value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .and_then(non_empty_str)
}

pub fn non_empty_str(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub fn extract_cost_usd(value: &Value) -> Option<f64> {
    let keys = [
        "costUSD",
        "costUsd",
        "cost_usd",
        "reportedCostUsd",
        "reported_cost_usd",
        "total_cost_usd",
        "totalCostUsd",
    ];
    for key in keys {
        if let Some(cost) = value.get(key).and_then(Value::as_f64)
            && cost.is_finite()
            && cost >= 0.0
        {
            return Some(cost);
        }
    }
    None
}

pub fn parse_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    match value {
        Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc)),
        Value::Number(num) => {
            if let Some(raw) = num.as_i64() {
                if raw.unsigned_abs() >= EPOCH_MILLIS_THRESHOLD as u64 {
                    DateTime::from_timestamp_millis(raw)
                } else {
                    DateTime::from_timestamp(raw, 0)
                }
            } else if let Some(raw) = num.as_f64()
                && raw.is_finite()
            {
                if raw.abs() >= EPOCH_MILLIS_THRESHOLD as f64 {
                    DateTime::from_timestamp_millis(raw.trunc() as i64)
                } else {
                    let secs = raw.floor() as i64;
                    let nanos =
                        ((raw - secs as f64) * 1_000_000_000.0).clamp(0.0, 999_999_999.0) as u32;
                    DateTime::from_timestamp(secs, nanos)
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_codex_fork_or_subagent_meta(value: &Value, payload: Option<&Value>) -> bool {
    let has_fork_id = |obj: &Value| {
        obj.get("forked_from_id")
            .or_else(|| obj.get("forkedFromId"))
            .and_then(non_empty_str)
            .is_some()
    };
    if has_fork_id(value) || payload.is_some_and(has_fork_id) {
        return true;
    }

    let has_subagent_parent = |obj: &Value| {
        let Some(subagent) = obj.get("source").and_then(|s| s.get("subagent")) else {
            return false;
        };
        subagent
            .get("thread_spawn")
            .or_else(|| subagent.get("threadSpawn"))
            .and_then(|ts| {
                ts.get("parent_thread_id")
                    .or_else(|| ts.get("parentThreadId"))
            })
            .or_else(|| {
                subagent
                    .get("parent_thread_id")
                    .or_else(|| subagent.get("parentThreadId"))
            })
            .and_then(non_empty_str)
            .is_some()
    };

    has_subagent_parent(value) || payload.is_some_and(has_subagent_parent)
}

fn extract_codex_timestamp_ms(value: &Value, payload: Option<&Value>) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(parse_timestamp)
        .or_else(|| {
            payload
                .and_then(|p| p.get("timestamp"))
                .and_then(parse_timestamp)
        })
        .map(|dt| dt.timestamp_millis())
}
