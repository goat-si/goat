//! Provider-specific usage parsers for Antigravity, OpenCode (JSON + SQLite), Grok, Pi
//! and Muse logs.
//!
//! All parsers are strictly fail-safe: malformed records, missing tables, non-SQLite files,
//! and corrupt JSON never panic or abort scanning of other providers.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::cursor::FileParserState;
use super::scanner::{extract_cost_usd, non_empty_str, parse_timestamp, read_optional_u64_field};

mod antigravity;
mod grok;
mod opencode;
mod pi_muse;

pub use antigravity::parse_antigravity_line;
pub use grok::parse_grok_line_events;
pub use opencode::parse_opencode_message_file;
#[cfg(test)]
pub use opencode::parse_opencode_message_value;
pub(crate) use opencode::scan_opencode_sqlite_db_with_cancel;
pub use pi_muse::{parse_muse_line, parse_pi_line};

const SQLITE_BUSY_TIMEOUT_MS: u64 = 100;
const EPOCH_MILLIS_THRESHOLD: i64 = 1_000_000_000_000;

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

fn resolve_session_and_model(
    parser: &mut FileParserState,
    session_sources: &[Option<&Value>],
    model_sources: &[Option<&Value>],
    session_fallback: &str,
) -> (String, String) {
    let found_sid = session_sources
        .iter()
        .flatten()
        .find_map(|v| extract_session_or_conversation_id(v));
    if let Some(sid) = found_sid {
        parser.session_id = Some(sid.to_owned());
    }
    let found_model = model_sources
        .iter()
        .flatten()
        .find_map(|v| extract_model(v));
    if let Some(model) = found_model {
        parser.last_model = Some(model.to_owned());
    }
    let model = found_model
        .map(str::to_owned)
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());
    let session_id = found_sid
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());
    (session_id, model)
}

fn first_usage_object<'a>(
    sources: &[Option<&'a Value>],
    keys: &[&str],
) -> Option<&'a Map<String, Value>> {
    sources.iter().flatten().find_map(|c| {
        keys.iter()
            .find_map(|k| c.get(*k))
            .and_then(Value::as_object)
    })
}

fn first_cost_usd(sources: &[Option<&Value>]) -> Option<f64> {
    sources.iter().flatten().find_map(|v| extract_cost_usd(v))
}

fn first_timestamp(
    sources: &[Option<&Value>],
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    sources
        .iter()
        .flatten()
        .find_map(|v| extract_timestamp(v))
        .or(fallback_mtime)
}
