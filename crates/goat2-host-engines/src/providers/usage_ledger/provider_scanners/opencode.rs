use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::Value;

use super::super::refused::{LoggedError, is_refused};
use super::super::scanner::{non_empty_str, parse_timestamp};
use super::super::types::{TokenCounts, UsageEvent, UsageProvider};
use super::{EPOCH_MILLIS_THRESHOLD, SQLITE_BUSY_TIMEOUT_MS, read_u64_any};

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
