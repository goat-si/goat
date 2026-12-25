//! Provider-specific usage parsers for Gemini CLI, Antigravity, OpenCode (JSON + SQLite),
//! and Cursor logs.
//!
//! All parsers are strictly fail-safe: malformed records, missing tables, non-SQLite files,
//! and corrupt JSON never panic or abort scanning of other providers.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Map, Value};

use super::cursor::FileParserState;
use super::refused::{LoggedError, is_refused};
use super::scanner::{extract_cost_usd, non_empty_str, parse_timestamp, read_optional_u64_field};
use super::types::{TokenCounts, UsageEvent, UsageProvider};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 100;
const EPOCH_MILLIS_THRESHOLD: i64 = 1_000_000_000_000;

/// Parse a Gemini CLI chat/session `.json` document (either a chat transcript with
/// `messages[]` or a standalone usage JSON object).
pub fn parse_gemini_chat_json(
    value: &Value,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Vec<UsageEvent> {
    let mut events = Vec::new();
    let Some(root) = value.as_object() else {
        return events;
    };

    let session_id = extract_session_id(value)
        .unwrap_or(session_fallback)
        .to_owned();
    let session_model = root
        .get("model")
        .or_else(|| root.get("defaultModel"))
        .and_then(non_empty_str)
        .map(str::to_owned);
    let session_ts = root
        .get("lastUpdated")
        .or_else(|| root.get("timestamp"))
        .or_else(|| root.get("startTime"))
        .and_then(parse_timestamp)
        .or(fallback_mtime);

    if let Some(messages) = root.get("messages").and_then(Value::as_array) {
        for msg in messages {
            if let Some(role) = msg
                .get("role")
                .or_else(|| msg.get("type"))
                .and_then(Value::as_str)
                && matches!(role, "user" | "system")
            {
                continue;
            }
            if let Some(ev) =
                parse_gemini_record(msg, &session_id, session_model.as_deref(), session_ts)
            {
                events.push(ev);
            }
        }
        return events;
    }

    if let Some(ev) = parse_gemini_record(value, &session_id, session_model.as_deref(), session_ts)
    {
        events.push(ev);
    }

    events
}

/// Parse a single Gemini CLI `.jsonl` usage line.
pub fn parse_gemini_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    if let Some(sid) = extract_session_id(value) {
        parser.session_id = Some(sid.to_owned());
    }
    if let Some(model) = extract_model(value) {
        parser.last_model = Some(model.to_owned());
    }

    let session_id = extract_session_id(value)
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

    parse_gemini_record(
        value,
        &session_id,
        parser.last_model.as_deref(),
        fallback_mtime,
    )
}

fn parse_gemini_record(
    value: &Value,
    session_id: &str,
    default_model: Option<&str>,
    fallback_ts: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let payload = value.get("payload");
    let message = value.get("message");

    let (usage_obj, is_metadata_style) = find_gemini_usage_map(value, payload, message)?;
    let tokens = parse_gemini_tokens(usage_obj, is_metadata_style)?;
    if tokens.is_zero() {
        return None;
    }

    let model = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .or_else(|| message.and_then(extract_model))
        .or(default_model)
        .unwrap_or("unknown")
        .to_owned();

    let timestamp = extract_timestamp(value)
        .or_else(|| payload.and_then(extract_timestamp))
        .or_else(|| message.and_then(extract_timestamp))
        .or(fallback_ts);

    let msg_id = value
        .get("id")
        .or_else(|| value.get("messageId"))
        .or_else(|| value.get("message_id"))
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("request_id"))
        .or_else(|| payload.and_then(|p| p.get("id").or_else(|| p.get("messageId"))))
        .or_else(|| message.and_then(|m| m.get("id")))
        .and_then(non_empty_str);

    let dedup_key = msg_id.map(|id| format!("gemini:{session_id}:{id}"));

    let reported_cost_usd = extract_cost_usd(value)
        .or_else(|| payload.and_then(extract_cost_usd))
        .or_else(|| message.and_then(extract_cost_usd));

    Some(UsageEvent {
        provider: UsageProvider::Gemini,
        model,
        session_id: session_id.to_owned(),
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd,
        accepted: true,
        credential_header_id: None,
    })
}

fn find_gemini_usage_map<'a>(
    value: &'a Value,
    payload: Option<&'a Value>,
    message: Option<&'a Value>,
) -> Option<(&'a Map<String, Value>, bool)> {
    let candidates: [Option<&'a Value>; 3] = [Some(value), payload, message];
    for container in candidates.into_iter().flatten() {
        if let Some(obj) = container
            .get("usageMetadata")
            .or_else(|| container.get("usage_metadata"))
            .and_then(Value::as_object)
        {
            return Some((obj, true));
        }
        if let Some(obj) = container
            .get("tokens")
            .or_else(|| container.get("usage"))
            .and_then(Value::as_object)
        {
            return Some((obj, false));
        }
    }
    None
}

fn parse_gemini_tokens(obj: &Map<String, Value>, is_metadata_style: bool) -> Option<TokenCounts> {
    let raw_input = read_u64_any(
        obj,
        &[
            "promptTokenCount",
            "prompt_token_count",
            "input",
            "inputTokens",
            "input_tokens",
        ],
    )?;
    let cached = read_u64_any(
        obj,
        &[
            "cachedContentTokenCount",
            "cached_content_token_count",
            "cached",
            "cachedTokens",
            "cached_tokens",
            "cacheReadTokens",
            "cache_read_tokens",
        ],
    )?;
    let cache_write = read_u64_any(
        obj,
        &[
            "cacheWriteTokens",
            "cache_write_tokens",
            "cacheCreationInputTokens",
            "cache_creation_input_tokens",
        ],
    )?;
    let output = read_u64_any(
        obj,
        &[
            "candidatesTokenCount",
            "candidates_token_count",
            "output",
            "outputTokens",
            "output_tokens",
        ],
    )?;
    let thoughts = read_u64_any(
        obj,
        &[
            "thoughtsTokenCount",
            "thoughts_token_count",
            "thoughts",
            "thoughtTokens",
            "thought_tokens",
            "reasoning",
            "reasoningTokens",
            "reasoning_tokens",
        ],
    )?;

    // Gemini CLI `tokens.input` and Gemini API `usageMetadata.promptTokenCount` include
    // cached prompt tokens. Normalize to non-overlapping fresh input tokens whenever
    // raw_input >= cached (including both `usageMetadata` and `tokens.{input, cached}`).
    let subtract_cached = is_metadata_style
        || obj.contains_key("promptTokenCount")
        || obj.contains_key("prompt_token_count")
        || obj.contains_key("cached")
        || obj.contains_key("cachedContentTokenCount")
        || obj.contains_key("cached_content_token_count");

    let input_tokens = if subtract_cached && raw_input >= cached {
        raw_input - cached
    } else {
        raw_input
    };

    Some(TokenCounts {
        input_tokens,
        cache_read_tokens: cached,
        cache_write_tokens: cache_write,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: output,
        reasoning_tokens: thoughts,
    })
}

/// Parse a single Antigravity `.jsonl` usage line.
pub fn parse_antigravity_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let payload = value.get("payload");
    let message = value.get("message");

    if let Some(sid) = extract_session_or_conversation_id(value)
        .or_else(|| payload.and_then(extract_session_or_conversation_id))
    {
        parser.session_id = Some(sid.to_owned());
    }
    if let Some(model) = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .or_else(|| message.and_then(extract_model))
    {
        parser.last_model = Some(model.to_owned());
    }

    let usage_obj = [Some(value), payload, message, value.get("response")]
        .into_iter()
        .flatten()
        .find_map(|c| {
            c.get("usage")
                .or_else(|| c.get("tokenUsage"))
                .or_else(|| c.get("token_usage"))
                .or_else(|| c.get("tokens"))
                .or_else(|| c.get("usageMetadata"))
                .or_else(|| c.get("usage_metadata"))
                .and_then(Value::as_object)
        })?;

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

    let reported_cost_usd = extract_cost_usd(value)
        .or_else(|| payload.and_then(extract_cost_usd))
        .or_else(|| message.and_then(extract_cost_usd));

    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }

    let model = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .or_else(|| message.and_then(extract_model))
        .map(str::to_owned)
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    let session_id = extract_session_or_conversation_id(value)
        .or_else(|| payload.and_then(extract_session_or_conversation_id))
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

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

    let timestamp = extract_timestamp(value)
        .or_else(|| payload.and_then(extract_timestamp))
        .or(fallback_mtime);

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

/// Parse a single Cursor `.jsonl` usage line.
pub fn parse_cursor_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let payload = value.get("payload");

    if let Some(sid) =
        extract_cursor_session_id(value).or_else(|| payload.and_then(extract_cursor_session_id))
    {
        parser.session_id = Some(sid.to_owned());
    }
    if let Some(model) = extract_model(value).or_else(|| payload.and_then(extract_model)) {
        parser.last_model = Some(model.to_owned());
    }

    // Cursor JSONL lines may carry token counts either directly at top-level or nested
    // inside `usage` / `tokens` / `tokenUsage`.
    let token_map = value
        .get("usage")
        .or_else(|| value.get("tokens"))
        .or_else(|| value.get("tokenUsage"))
        .or_else(|| value.get("token_usage"))
        .or_else(|| payload.and_then(|p| p.get("usage").or_else(|| p.get("tokens"))))
        .and_then(Value::as_object)
        .or_else(|| value.as_object())?;

    let input_tokens = read_u64_any(token_map, &["inputTokens", "input_tokens", "input"])?;
    let cache_read_tokens = read_u64_any(
        token_map,
        &[
            "cacheReadTokens",
            "cache_read_tokens",
            "cacheReadInputTokens",
            "cache_read_input_tokens",
            "cachedInputTokens",
            "cached_input_tokens",
        ],
    )?;
    let cache_write_tokens = read_u64_any(
        token_map,
        &[
            "cacheWriteTokens",
            "cache_write_tokens",
            "cacheWriteInputTokens",
            "cache_write_input_tokens",
            "cacheCreationInputTokens",
            "cache_creation_input_tokens",
        ],
    )?;
    let output_tokens = read_u64_any(token_map, &["outputTokens", "output_tokens", "output"])?;
    let reasoning_tokens = read_u64_any(
        token_map,
        &[
            "reasoningTokens",
            "reasoning_tokens",
            "thinkingTokens",
            "thinking_tokens",
        ],
    )?;

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens,
        reasoning_tokens,
    };

    let reported_cost_usd = extract_cost_usd(value).or_else(|| payload.and_then(extract_cost_usd));

    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }

    let model = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .map(str::to_owned)
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    let session_id = extract_cursor_session_id(value)
        .or_else(|| payload.and_then(extract_cursor_session_id))
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

    let id = value
        .get("id")
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("request_id"))
        .or_else(|| payload.and_then(|p| p.get("id").or_else(|| p.get("requestId"))))
        .and_then(non_empty_str);

    let dedup_key = id.map(|id| format!("cursor:{id}"));

    let timestamp = extract_timestamp(value)
        .or_else(|| payload.and_then(extract_timestamp))
        .or(fallback_mtime);

    Some(UsageEvent {
        provider: UsageProvider::Cursor,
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

/// Scan a Cursor `acp-sessions/*/store.db` SQLite database in read-only live-WAL mode.
///
/// Dynamically inspects tables and columns for either JSON payload columns containing
/// token usage objects or explicit token count columns. Completely fail-safe on missing
/// tables, unknown schemas, binary blobs, or corrupt files.
pub(crate) fn scan_cursor_sqlite_db_with_cancel(
    path: &Path,
    fallback_mtime: Option<DateTime<Utc>>,
    cancel: &AtomicBool,
) -> Result<Vec<UsageEvent>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".to_owned());
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| format!("failed to open cursor sqlite db: {err}"))?;
    let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));

    let tables = list_sqlite_tables(&conn)?;
    let session_fallback = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty() && *s != "acp-sessions")
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");

    let mut events = Vec::new();
    let mut sorted_tables: Vec<String> = tables.into_iter().collect();
    sorted_tables.sort();

    for table in sorted_tables {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        if !is_safe_sqlite_ident(&table) {
            continue;
        }
        let Ok(cols) = list_sqlite_columns(&conn, &table) else {
            continue;
        };

        // Strategy 1: explicit token columns in a structured usage/turns/messages table.
        let has_token_cols = (cols.contains("input_tokens") || cols.contains("inputTokens"))
            && (cols.contains("output_tokens") || cols.contains("outputTokens"));
        if has_token_cols {
            let input_col = if cols.contains("input_tokens") {
                "input_tokens"
            } else {
                "inputTokens"
            };
            let output_col = if cols.contains("output_tokens") {
                "output_tokens"
            } else {
                "outputTokens"
            };
            let cache_read_col = if cols.contains("cache_read_tokens") {
                "cache_read_tokens"
            } else if cols.contains("cacheReadTokens") {
                "cacheReadTokens"
            } else {
                "NULL"
            };
            let cache_write_col = if cols.contains("cache_write_tokens") {
                "cache_write_tokens"
            } else if cols.contains("cacheWriteTokens") {
                "cacheWriteTokens"
            } else {
                "NULL"
            };
            let reasoning_col = if cols.contains("reasoning_tokens") {
                "reasoning_tokens"
            } else if cols.contains("reasoningTokens") {
                "reasoningTokens"
            } else {
                "NULL"
            };
            let model_col = if cols.contains("model") {
                "model"
            } else {
                "NULL"
            };
            let id_col = if cols.contains("id") {
                "id"
            } else if cols.contains("request_id") {
                "request_id"
            } else {
                "NULL"
            };
            let ts_col = if cols.contains("timestamp") {
                "timestamp"
            } else if cols.contains("created_at") {
                "created_at"
            } else {
                "NULL"
            };
            let cost_col = if cols.contains("cost_usd") {
                "cost_usd"
            } else if cols.contains("costUsd") {
                "costUsd"
            } else {
                "NULL"
            };

            let sql = format!(
                "SELECT {id_col}, {model_col}, {ts_col}, {input_col}, {cache_read_col}, {cache_write_col}, {output_col}, {reasoning_col}, {cost_col} FROM \"{table}\""
            );
            if let Ok(mut stmt) = conn.prepare(&sql)
                && let Ok(mut rows) = stmt.query([])
            {
                while let Ok(Some(row)) = rows.next() {
                    if cancel.load(Ordering::Acquire) {
                        return Err("cancelled".to_owned());
                    }
                    let tokens = TokenCounts {
                        input_tokens: read_sqlite_u64(row.get_ref(3).ok()),
                        cache_read_tokens: read_sqlite_u64(row.get_ref(4).ok()),
                        cache_write_tokens: read_sqlite_u64(row.get_ref(5).ok()),
                        cache_write_5m_tokens: None,
                        cache_write_1h_tokens: None,
                        output_tokens: read_sqlite_u64(row.get_ref(6).ok()),
                        reasoning_tokens: read_sqlite_u64(row.get_ref(7).ok()),
                    };
                    let reported_cost_usd = read_sqlite_non_neg_f64(row.get_ref(8).ok());
                    if tokens.is_zero() && reported_cost_usd.is_none() {
                        continue;
                    }
                    let id = read_sqlite_text(row.get_ref(0).ok());
                    let model = read_sqlite_text(row.get_ref(1).ok())
                        .unwrap_or_else(|| "unknown".to_owned());
                    let timestamp = read_sqlite_timestamp(row.get_ref(2).ok()).or(fallback_mtime);
                    let dedup_key = id.map(|i| format!("cursor:{session_fallback}:{i}"));
                    events.push(UsageEvent {
                        provider: UsageProvider::Cursor,
                        model,
                        session_id: session_fallback.to_owned(),
                        dedup_key,
                        timestamp,
                        tokens,
                        reported_cost_usd,
                        accepted: true,
                        credential_header_id: None,
                    });
                }
            }
            continue;
        }

        // Strategy 2: JSON payload column (`data` / `payload` / `content` / `json` / `value`).
        let json_col = ["data", "payload", "content", "json", "value"]
            .into_iter()
            .find(|c| cols.contains(*c));
        let Some(json_col) = json_col else {
            continue;
        };
        let id_col = if cols.contains("id") { "id" } else { "NULL" };
        let ts_col = if cols.contains("created_at") {
            "created_at"
        } else if cols.contains("timestamp") {
            "timestamp"
        } else {
            "NULL"
        };
        let sql = format!("SELECT {id_col}, {ts_col}, {json_col} FROM \"{table}\"");
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let Ok(mut rows) = stmt.query([]) else {
            continue;
        };

        let mut parser = FileParserState::default();
        while let Ok(Some(row)) = rows.next() {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled".to_owned());
            }
            let row_id = read_sqlite_text(row.get_ref(0).ok());
            let row_ts = read_sqlite_timestamp(row.get_ref(1).ok()).or(fallback_mtime);
            let Some(raw_bytes) = read_sqlite_bytes(row.get_ref(2).ok()) else {
                continue;
            };
            let Ok(value) = serde_json::from_slice::<Value>(raw_bytes) else {
                continue;
            };
            if let Some(mut ev) = parse_cursor_line(&value, &mut parser, session_fallback, row_ts) {
                if ev.dedup_key.is_none()
                    && let Some(id) = row_id
                {
                    ev.dedup_key = Some(format!("cursor:{session_fallback}:{id}"));
                }
                events.push(ev);
            }
        }
    }

    Ok(events)
}

/// Grok reports turn costs in `costUsdTicks` where `10_000_000_000` ticks = $1.00 USD
/// (matching v1 `packages/provider-grok/src/server/usage.ts`).
const GROK_COST_USD_TICKS_PER_DOLLAR: f64 = 10_000_000_000.0;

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

fn read_grok_turn_totals(obj: &Map<String, Value>) -> GrokTurnTotals {
    GrokTurnTotals {
        input_tokens: pi_token_count(obj.get("inputTokens").or_else(|| obj.get("input_tokens"))),
        output_tokens: pi_token_count(obj.get("outputTokens").or_else(|| obj.get("output_tokens"))),
        cached_read_tokens: pi_token_count(
            obj.get("cachedReadTokens")
                .or_else(|| obj.get("cached_read_tokens")),
        ),
        cache_creation_tokens: pi_token_count(
            obj.get("cacheCreationTokens")
                .or_else(|| obj.get("cache_creation_tokens")),
        ),
        reasoning_tokens: pi_token_count(
            obj.get("reasoningTokens")
                .or_else(|| obj.get("reasoning_tokens")),
        ),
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

    if let Some(sid) = extract_session_or_conversation_id(value)
        .or_else(|| payload.and_then(extract_session_or_conversation_id))
    {
        parser.session_id = Some(sid.to_owned());
    }
    if let Some(model) = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .or_else(|| response.and_then(extract_model))
    {
        parser.last_model = Some(model.to_owned());
    }

    let usage_obj = [Some(value), payload, response]
        .into_iter()
        .flatten()
        .find_map(|c| {
            c.get("usage")
                .or_else(|| c.get("tokenUsage"))
                .or_else(|| c.get("token_usage"))
                .or_else(|| c.get("tokens"))
                .and_then(Value::as_object)
        })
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

    let reported_cost_usd = extract_cost_usd(value)
        .or_else(|| payload.and_then(extract_cost_usd))
        .or_else(|| response.and_then(extract_cost_usd));

    if tokens.is_zero() && reported_cost_usd.is_none() {
        return None;
    }

    let model = extract_model(value)
        .or_else(|| payload.and_then(extract_model))
        .or_else(|| response.and_then(extract_model))
        .map(str::to_owned)
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    let session_id = extract_session_or_conversation_id(value)
        .or_else(|| payload.and_then(extract_session_or_conversation_id))
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

    let id = value
        .get("id")
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("request_id"))
        .or_else(|| payload.and_then(|p| p.get("id").or_else(|| p.get("requestId"))))
        .and_then(non_empty_str);
    let dedup_key = id.map(|id| format!("grok:{id}"));

    let timestamp = extract_timestamp(value)
        .or_else(|| payload.and_then(extract_timestamp))
        .or(fallback_mtime);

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

fn is_safe_sqlite_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn read_sqlite_bytes<'a>(val: Option<ValueRef<'a>>) -> Option<&'a [u8]> {
    match val? {
        ValueRef::Text(b) | ValueRef::Blob(b) if !b.is_empty() => Some(b),
        _ => None,
    }
}

fn read_sqlite_u64(val: Option<ValueRef<'_>>) -> u64 {
    match val {
        Some(ValueRef::Integer(n)) if n > 0 => n as u64,
        Some(ValueRef::Real(n)) if n.is_finite() && n > 0.0 => n.trunc() as u64,
        _ => 0,
    }
}

fn read_sqlite_non_neg_f64(val: Option<ValueRef<'_>>) -> Option<f64> {
    match val? {
        ValueRef::Real(n) if n.is_finite() && n >= 0.0 => Some(n),
        ValueRef::Integer(n) if n >= 0 => Some(n as f64),
        _ => None,
    }
}

/// Parse an OpenCode legacy JSON message file (`<opencode_dir>/storage/message/**/*.json`).
pub fn parse_opencode_message_file(
    value: &Value,
    file_stem_id: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Vec<UsageEvent> {
    parse_opencode_message_value(value, Some(file_stem_id), None, None, fallback_mtime)
        .into_iter()
        .collect()
}

/// Parse an OpenCode SQLite database (`opencode*.db`) in read-only mode.
///
/// Returns `Ok(events)` when the database opened and at least one recognized message table
/// (`message` or `session_message`) was queried, or `Err` on non-SQLite / corrupt / locked DBs.
pub(crate) fn scan_opencode_sqlite_db_with_cancel(
    path: &Path,
    fallback_mtime: Option<DateTime<Utc>>,
    cancel: &AtomicBool,
) -> Result<Vec<UsageEvent>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".to_owned());
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| format!("failed to open sqlite db: {err}"))?;
    let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));

    let tables = list_sqlite_tables(&conn)?;
    if !tables.contains("message") && !tables.contains("session_message") {
        return Err("opencode sqlite db missing message table".to_owned());
    }

    let mut events = Vec::new();
    for table in ["message", "session_message"] {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".to_owned());
        }
        if !tables.contains(table) {
            continue;
        }
        let cols = list_sqlite_columns(&conn, table)?;
        if !cols.contains("data") {
            continue;
        }

        let id_expr = if cols.contains("id") { "id" } else { "NULL" };
        let session_expr = if cols.contains("session_id") {
            "session_id"
        } else {
            "NULL"
        };
        let time_expr = if cols.contains("time_created") {
            "time_created"
        } else {
            "NULL"
        };
        let sql = format!("SELECT {id_expr}, {session_expr}, {time_expr}, data FROM {table}");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|err| format!("failed to prepare opencode query on {table}: {err}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|err| format!("failed to query opencode {table}: {err}"))?;

        while let Ok(Some(row)) = rows.next() {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled".to_owned());
            }
            let row_id = read_sqlite_text(row.get_ref(0).ok());
            let row_session = read_sqlite_text(row.get_ref(1).ok());
            let row_ts = read_sqlite_timestamp(row.get_ref(2).ok());
            let Some(data_str) = read_sqlite_text(row.get_ref(3).ok()) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&data_str) else {
                continue;
            };
            if let Some(ev) = parse_opencode_message_value(
                &value,
                row_id.as_deref(),
                row_session.as_deref(),
                row_ts,
                fallback_mtime,
            ) {
                events.push(ev);
            }
        }
    }

    Ok(events)
}

fn list_sqlite_tables(conn: &Connection) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|err| format!("failed to inspect sqlite_master: {err}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| format!("failed to read sqlite_master: {err}"))?;
    let mut out = HashSet::new();
    while let Ok(Some(row)) = rows.next() {
        if let Ok(name) = row.get::<_, String>(0) {
            out.insert(name);
        }
    }
    Ok(out)
}

fn list_sqlite_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| format!("failed to inspect table_info({table}): {err}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|err| format!("failed to read table_info({table}): {err}"))?;
    let mut out = HashSet::new();
    while let Ok(Some(row)) = rows.next() {
        if let Ok(name) = row.get::<_, String>(1) {
            out.insert(name);
        }
    }
    Ok(out)
}

fn read_sqlite_text(val: Option<ValueRef<'_>>) -> Option<String> {
    match val? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        ValueRef::Integer(n) => Some(n.to_string()),
        _ => None,
    }
}

fn read_sqlite_timestamp(val: Option<ValueRef<'_>>) -> Option<DateTime<Utc>> {
    match val? {
        ValueRef::Integer(raw) => {
            if raw.unsigned_abs() >= EPOCH_MILLIS_THRESHOLD as u64 {
                DateTime::from_timestamp_millis(raw)
            } else {
                DateTime::from_timestamp(raw, 0)
            }
        }
        ValueRef::Real(raw) if raw.is_finite() => {
            if raw.abs() >= EPOCH_MILLIS_THRESHOLD as f64 {
                DateTime::from_timestamp_millis(raw.trunc() as i64)
            } else {
                DateTime::from_timestamp(raw.floor() as i64, 0)
            }
        }
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| DateTime::parse_from_rfc3339(s.trim()).ok())
            .map(|dt| dt.with_timezone(&Utc)),
        _ => None,
    }
}

/// Parse an OpenCode assistant message payload into a normalized [`UsageEvent`].
pub fn parse_opencode_message_value(
    value: &Value,
    fallback_id: Option<&str>,
    fallback_session_id: Option<&str>,
    fallback_timestamp: Option<DateTime<Utc>>,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let msg = value.as_object()?;
    if let Some(role) = msg.get("role").and_then(Value::as_str)
        && role != "assistant"
    {
        return None;
    }

    let tokens_obj = msg.get("tokens").and_then(Value::as_object)?;
    let cache_obj = tokens_obj.get("cache").and_then(Value::as_object);

    let model_ref = msg.get("model").and_then(Value::as_object);
    let model = model_ref
        .and_then(|m| m.get("id").or_else(|| m.get("modelID")))
        .and_then(non_empty_str)
        .or_else(|| msg.get("modelID").and_then(non_empty_str))
        .or_else(|| msg.get("model").and_then(non_empty_str))?;

    let provider_id = model_ref
        .and_then(|m| m.get("providerID"))
        .and_then(non_empty_str)
        .or_else(|| msg.get("providerID").and_then(non_empty_str));

    let timestamp = msg
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(parse_timestamp)
        .or(fallback_timestamp)
        .or(fallback_mtime);

    let input_tokens = read_u64_any(tokens_obj, &["input"])?;
    let output_tokens = read_u64_any(tokens_obj, &["output"])?;
    let reasoning_tokens = read_u64_any(tokens_obj, &["reasoning"])?;
    let cache_read_tokens = match cache_obj {
        Some(c) => read_u64_any(c, &["read"])?,
        None => 0,
    };
    let cache_write_tokens = match cache_obj {
        Some(c) => read_u64_any(c, &["write"])?,
        None => 0,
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

    // OpenCode records 0 cost for unknown rates and subscriptions alike, so only free models
    // on OpenCode's own gateways (`opencode` / `opencode-go` ending in `-free`) retain a 0.0
    // reported cost when tokens are non-zero; every other zero falls back to catalog pricing
    // estimation. Positive-cost zero-token records are retained so paid spend is never dropped.
    let is_free_gateway_model =
        matches!(provider_id, Some("opencode" | "opencode-go")) && model.ends_with("-free");
    let reported_cost_usd = msg.get("cost").and_then(Value::as_f64).filter(|c| {
        c.is_finite() && (*c > 0.0 || (!tokens.is_zero() && is_free_gateway_model && *c == 0.0))
    });
    let error = msg
        .get("error")
        .filter(|error| error.is_object())
        .map(|error| LoggedError {
            status: error.pointer("/data/statusCode").and_then(Value::as_u64),
        });
    let refused = is_refused(error, &tokens, reported_cost_usd);
    if tokens.is_zero() && reported_cost_usd.is_none() && !refused {
        return None;
    }

    let id = fallback_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| msg.get("id").and_then(non_empty_str));
    let dedup_key = id.map(|id| format!("opencode:{id}"));

    let session_id = fallback_session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| msg.get("sessionID").and_then(non_empty_str))
        .or_else(|| msg.get("session_id").and_then(non_empty_str))
        .unwrap_or("unknown")
        .to_owned();

    Some(UsageEvent {
        provider: UsageProvider::OpenCode,
        model: model.to_owned(),
        session_id,
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd,
        accepted: !refused,
        credential_header_id: None,
    })
}

fn read_u64_any(map: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for &key in keys {
        match read_optional_u64_field(map, key, key) {
            Ok(Some(v)) => return Some(v),
            Ok(None) => continue,
            Err(()) => return None,
        }
    }
    Some(0)
}

fn extract_model(value: &Value) -> Option<&str> {
    value
        .get("model")
        .and_then(non_empty_str)
        .or_else(|| value.get("modelId").and_then(non_empty_str))
        .or_else(|| value.get("model_id").and_then(non_empty_str))
        .or_else(|| {
            value
                .get("model")
                .and_then(Value::as_object)
                .and_then(|m| m.get("id").or_else(|| m.get("modelID")))
                .and_then(non_empty_str)
        })
}

fn extract_session_id(value: &Value) -> Option<&str> {
    value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .and_then(non_empty_str)
}

fn extract_session_or_conversation_id(value: &Value) -> Option<&str> {
    extract_session_id(value).or_else(|| {
        value
            .get("conversationId")
            .or_else(|| value.get("conversation_id"))
            .and_then(non_empty_str)
    })
}

fn extract_cursor_session_id(value: &Value) -> Option<&str> {
    extract_session_id(value).or_else(|| {
        value
            .get("composerId")
            .or_else(|| value.get("composer_id"))
            .or_else(|| value.get("conversationId"))
            .and_then(non_empty_str)
    })
}

fn extract_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    value
        .get("timestamp")
        .or_else(|| value.get("createdAt"))
        .or_else(|| value.get("created_at"))
        .or_else(|| value.get("time"))
        .and_then(parse_timestamp)
}

/// Pi's token counters: a positive finite number, truncated; anything else is 0 (v1
/// packages/provider-core/src/server/usage.ts:47-49 @ 916b5ccc1b2).
fn pi_token_count(value: Option<&Value>) -> u64 {
    match value.and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v > 0.0 => v.trunc() as u64,
        _ => 0,
    }
}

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
