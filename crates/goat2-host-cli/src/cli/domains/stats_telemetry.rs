//! WAL-safe chronological per-turn `promptTokens` SQLite telemetry reader with deterministic tie
//! guards.
//!
//! Opens SQLite databases strictly read-only without `immutable=1` so live uncheckpointed WAL
//! frames from an active writer are visible inside a single `BEGIN` read snapshot, while refusing
//! symlink targets and writing no WAL pragmas.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_usage::activity_stats::{TurnPromptTokenRecord, normalize_turn_telemetry};
use goat2_usage::time::parse_rfc3339_ms;
use rusqlite::{Connection, OpenFlags, Row, types::ValueRef};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Default cap on newest turns loaded from a single telemetry query to bound memory.
pub const MAX_TELEMETRY_ROWS: usize = 100_000;
const USAGE_LEDGER_SCHEMA_VERSION: i64 = 2;

/// Filter options for [`read_turn_prompt_tokens_sqlite`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnTelemetryQuery {
    /// Restrict results to a single `session_id` when set.
    pub session_id: Option<String>,
    /// Keep at most the latest `limit` chronological turns (after deterministic sorting and dedup).
    pub limit: Option<usize>,
    /// Maximum newest rows read from SQLite before returning (`None` uses [`MAX_TELEMETRY_ROWS`]).
    pub max_rows: Option<usize>,
}

/// Chronological turns read from SQLite along with truncation state when the row cap was hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTelemetryRead {
    pub turns: Vec<TurnPromptTokenRecord>,
    pub truncated: bool,
}

/// Errors returned when opening or reading a SQLite telemetry database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelemetryReadError {
    Missing,
    Unreadable(String),
    QueryFailed(String),
}

impl std::fmt::Display for TelemetryReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("SQLite database does not exist"),
            Self::Unreadable(detail) => write!(f, "SQLite database unreadable: {detail}"),
            Self::QueryFailed(detail) => write!(f, "SQLite telemetry query failed: {detail}"),
        }
    }
}

/// Open an existing SQLite database in live WAL-safe read-only mode.
///
/// Canonicalizes the parent folder so `SQLITE_OPEN_NOFOLLOW` succeeds under symlinked OS paths
/// (such as macOS `/var`), refuses non-regular or symlinked DB/WAL/SHM files, sets `busy_timeout`
/// and `PRAGMA temp_store = MEMORY`, and never sets `immutable=1` or WAL write pragmas.
pub(crate) fn open_sqlite_readonly_wal_safe(path: &Path) -> Result<Connection, TelemetryReadError> {
    let parent = path.parent().ok_or(TelemetryReadError::Missing)?;
    let canonical_parent = std::fs::canonicalize(parent).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            TelemetryReadError::Missing
        } else {
            TelemetryReadError::Unreadable(err.to_string())
        }
    })?;
    let file_name = path.file_name().ok_or(TelemetryReadError::Missing)?;
    let canonical_path = canonical_parent.join(file_name);

    match std::fs::symlink_metadata(&canonical_path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => {
            return Err(TelemetryReadError::Unreadable(
                "target path must be a regular file".to_owned(),
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(TelemetryReadError::Missing);
        }
        Err(err) => return Err(TelemetryReadError::Unreadable(err.to_string())),
    }

    for suffix in ["-wal", "-shm"] {
        let sidecar = sidecar_path(&canonical_path, suffix);
        if let Ok(meta) = std::fs::symlink_metadata(&sidecar)
            && !meta.file_type().is_file()
        {
            return Err(TelemetryReadError::Unreadable(format!(
                "SQLite {suffix} sidecar must be a regular file"
            )));
        }
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(&canonical_path, flags)
        .map_err(|err| TelemetryReadError::Unreadable(err.to_string()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|err| TelemetryReadError::Unreadable(err.to_string()))?;
    conn.execute_batch("PRAGMA temp_store = MEMORY")
        .map_err(|err| TelemetryReadError::Unreadable(err.to_string()))?;
    Ok(conn)
}

fn sidecar_path(base: &Path, suffix: &str) -> PathBuf {
    let mut os = base.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Read chronological per-turn `promptTokens` telemetry from a SQLite database in WAL-safe mode.
///
/// Supports both dedicated per-turn tables (`turn_telemetry`, `turns`) exposing `prompt_tokens` /
/// `promptTokens`, and GOAT 2's usage ledger `events` table (`input_tokens + cache_read_tokens +
/// cache_write_tokens`, excluding `archived-rollup` hourly aggregates). When a database exceeds
/// the row cap, the newest rows are retained and re-sorted into deterministic chronological order.
pub fn read_turn_prompt_tokens_sqlite(
    db_path: &Path,
    query: &TurnTelemetryQuery,
) -> Result<TurnTelemetryRead, TelemetryReadError> {
    let conn = open_sqlite_readonly_wal_safe(db_path)?;
    conn.execute_batch("BEGIN")
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;

    let result = read_turns_in_snapshot(&conn, query);
    let _ = conn.execute_batch("ROLLBACK");
    result
}

fn read_turns_in_snapshot(
    conn: &Connection,
    query: &TurnTelemetryQuery,
) -> Result<TurnTelemetryRead, TelemetryReadError> {
    let max_rows = query.max_rows.unwrap_or(MAX_TELEMETRY_ROWS).max(1);
    let tables = list_tables(conn)?;
    let (raw, truncated) = if tables.contains("turn_telemetry") {
        read_generic_turn_table(conn, "turn_telemetry", query, max_rows)?
    } else if tables.contains("turns") {
        read_generic_turn_table(conn, "turns", query, max_rows)?
    } else if tables.contains("events") {
        read_usage_ledger_events(conn, query, max_rows)?
    } else {
        return Ok(TurnTelemetryRead {
            turns: Vec::new(),
            truncated: false,
        });
    };

    let mut normalized = normalize_turn_telemetry(raw);
    if let Some(limit) = query.limit
        && normalized.len() > limit
    {
        let keep_from = normalized.len() - limit;
        normalized.drain(..keep_from);
    }
    Ok(TurnTelemetryRead {
        turns: normalized,
        truncated,
    })
}

fn list_tables(conn: &Connection) -> Result<HashSet<String>, TelemetryReadError> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type IN ('table', 'view')")
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;
    let mut tables = HashSet::new();
    for row in rows {
        tables.insert(row.map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?);
    }
    Ok(tables)
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, TelemetryReadError> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;
    let rows = stmt
        .query_map([table], |row| row.get::<_, String>(0))
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;
    let mut cols = HashSet::new();
    for row in rows {
        cols.insert(row.map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?);
    }
    Ok(cols)
}

fn pick_col<'a>(cols: &HashSet<String>, candidates: &[&'a str]) -> Option<&'a str> {
    candidates.iter().copied().find(|name| cols.contains(*name))
}

fn opt_expr(col: Option<&str>, fallback: &str) -> String {
    match col {
        Some(name) => format!("\"{name}\""),
        None => fallback.to_owned(),
    }
}

fn read_generic_turn_table(
    conn: &Connection,
    table: &str,
    query: &TurnTelemetryQuery,
    max_rows: usize,
) -> Result<(Vec<TurnPromptTokenRecord>, bool), TelemetryReadError> {
    let cols = table_columns(conn, table)?;
    let prompt_col = pick_col(&cols, &["prompt_tokens", "promptTokens"]);
    let input_col = pick_col(&cols, &["input_tokens", "inputTokens"]);
    if prompt_col.is_none() && input_col.is_none() {
        return Ok((Vec::new(), false));
    }

    let has_rowid = conn
        .prepare(&format!("SELECT rowid FROM \"{table}\" LIMIT 0"))
        .is_ok();
    let rowid_expr = if has_rowid { "rowid" } else { "NULL" };

    let session_col = pick_col(&cols, &["session_id", "sessionId", "thread_id", "threadId"]);
    let turn_id_col = pick_col(&cols, &["turn_id", "turnId", "id"]);
    let provider_col = pick_col(&cols, &["provider"]);
    let model_col = pick_col(&cols, &["model"]);
    let dedup_col = pick_col(&cols, &["dedup_key", "dedupKey"]);
    let seq_col = pick_col(&cols, &["turn_seq", "turnSeq", "seq", "turn_index", "idx"]);
    let ts_ms_col = pick_col(&cols, &["timestamp_ms", "timestampMs"]);
    let ts_secs_col = pick_col(&cols, &["ts_secs", "timestamp_secs"]);
    let ts_nanos_col = pick_col(
        &cols,
        &["timestamp_subms_nanos", "ts_nanos", "timestamp_nanos"],
    );
    let ts_text_col = pick_col(&cols, &["created_at", "createdAt", "timestamp"]);
    let cache_read_col = pick_col(&cols, &["cache_read_tokens", "cacheReadTokens"]);
    let cache_write_col = pick_col(&cols, &["cache_write_tokens", "cacheWriteTokens"]);
    let output_col = pick_col(&cols, &["output_tokens", "outputTokens"]);
    let reasoning_col = pick_col(&cols, &["reasoning_tokens", "reasoningTokens"]);

    let prompt_expr = opt_expr(prompt_col.or(input_col), "0");
    let input_expr = opt_expr(input_col.or(prompt_col), "0");

    let where_clause = match (&query.session_id, session_col) {
        (Some(_), Some(col)) => format!(" WHERE \"{col}\" = ?1"),
        (Some(_), None) => return Ok((Vec::new(), false)),
        (None, _) => String::new(),
    };

    // Order newest-first so applying the row cap keeps the newest turns rather than the oldest.
    let mut order_terms: Vec<String> = Vec::new();
    if let Some(col) = ts_ms_col {
        order_terms.push(format!("(\"{col}\" IS NULL) ASC, \"{col}\" DESC"));
    } else if let Some(col) = ts_secs_col {
        order_terms.push(format!("(\"{col}\" IS NULL) ASC, \"{col}\" DESC"));
    } else if let Some(col) = ts_text_col {
        order_terms.push(format!("(\"{col}\" IS NULL) ASC, \"{col}\" DESC"));
    }
    if let Some(col) = ts_nanos_col {
        order_terms.push(format!("COALESCE(\"{col}\", 0) DESC"));
    }
    if let Some(col) = seq_col {
        order_terms.push(format!("\"{col}\" DESC"));
    }
    if let Some(col) = session_col {
        order_terms.push(format!("\"{col}\" DESC"));
    }
    if let Some(col) = turn_id_col {
        order_terms.push(format!("\"{col}\" DESC"));
    }
    if has_rowid {
        order_terms.push("rowid DESC".to_owned());
    }
    let order_clause = if order_terms.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", order_terms.join(", "))
    };
    let fetch_limit = max_rows.saturating_add(1);

    let sql = format!(
        "SELECT \
            {session}, {turn_id}, {provider}, {model}, {dedup}, \
            {seq}, {rowid_expr}, \
            {ts_ms}, {ts_secs}, {ts_nanos}, {ts_text}, \
            {prompt_expr}, {input_expr}, {cache_read}, {cache_write}, {output}, {reasoning} \
         FROM \"{table}\"{where_clause}{order_clause} \
         LIMIT {fetch_limit}",
        session = opt_expr(session_col, "''"),
        turn_id = opt_expr(turn_id_col, "''"),
        provider = opt_expr(provider_col, "NULL"),
        model = opt_expr(model_col, "NULL"),
        dedup = opt_expr(dedup_col, "NULL"),
        seq = opt_expr(seq_col, rowid_expr),
        ts_ms = opt_expr(ts_ms_col, "NULL"),
        ts_secs = opt_expr(ts_secs_col, "NULL"),
        ts_nanos = opt_expr(ts_nanos_col, "0"),
        ts_text = opt_expr(ts_text_col, "NULL"),
        cache_read = opt_expr(cache_read_col, "0"),
        cache_write = opt_expr(cache_write_col, "0"),
        output = opt_expr(output_col, "0"),
        reasoning = opt_expr(reasoning_col, "0"),
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;

    let mut rows = match (&query.session_id, session_col) {
        (Some(session), Some(_)) => stmt.query([session.as_str()]),
        _ => stmt.query([]),
    }
    .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;

    let mut out = Vec::new();
    let mut row_ordinal: i64 = 0;
    let mut truncated = false;
    while let Some(row) = rows
        .next()
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?
    {
        if out.len() >= max_rows {
            truncated = true;
            break;
        }
        row_ordinal += 1;
        out.push(decode_generic_row(row, row_ordinal)?);
    }
    Ok((out, truncated))
}

fn decode_generic_row(
    row: &Row<'_>,
    fallback_ordinal: i64,
) -> Result<TurnPromptTokenRecord, TelemetryReadError> {
    let session_id = read_string_lossy(row, 0);
    let raw_turn_id = read_string_lossy(row, 1);
    let provider = read_opt_string(row, 2);
    let model = read_opt_string(row, 3);
    let dedup_key = read_opt_string(row, 4);
    let turn_seq = read_i64(row, 5).unwrap_or(fallback_ordinal);
    let source_rowid = read_i64(row, 6).unwrap_or(fallback_ordinal);
    let turn_id = if raw_turn_id.is_empty() {
        format!("turn-{source_rowid}")
    } else {
        raw_turn_id
    };

    let ts_ms_direct = read_i64(row, 7);
    let ts_secs = read_i64(row, 8);
    let raw_nanos = read_i64(row, 9).unwrap_or(0).max(0) as u64;

    let (timestamp_ms, timestamp_subms_nanos) = if let Some(ms) = ts_ms_direct {
        (Some(ms), (raw_nanos % 1_000_000) as u32)
    } else if let Some(secs) = ts_secs {
        let clamped_nanos = raw_nanos.min(999_999_999);
        let ms = secs
            .saturating_mul(1000)
            .saturating_add((clamped_nanos / 1_000_000) as i64);
        (Some(ms), (clamped_nanos % 1_000_000) as u32)
    } else {
        (
            read_flexible_timestamp_ms(row, 10),
            (raw_nanos % 1_000_000) as u32,
        )
    };

    Ok(TurnPromptTokenRecord {
        session_id,
        turn_id,
        provider,
        model,
        timestamp_ms,
        timestamp_subms_nanos,
        turn_seq,
        source_rowid,
        dedup_key,
        prompt_tokens: read_u64_clamped(row, 11),
        input_tokens: read_u64_clamped(row, 12),
        cache_read_tokens: read_u64_clamped(row, 13),
        cache_write_tokens: read_u64_clamped(row, 14),
        output_tokens: read_u64_clamped(row, 15),
        reasoning_tokens: read_u64_clamped(row, 16),
    })
}

fn read_flexible_timestamp_ms(row: &Row<'_>, idx: usize) -> Option<i64> {
    match row.get_ref(idx).ok()? {
        ValueRef::Integer(v) => Some(epoch_int_to_ms(v)),
        ValueRef::Real(v) if v.is_finite() => Some(epoch_int_to_ms(v as i64)),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).ok()?.trim();
            if let Some(ms) = parse_rfc3339_ms(text) {
                return Some(ms);
            }
            text.parse::<i64>().ok().map(epoch_int_to_ms)
        }
        _ => None,
    }
}

fn epoch_int_to_ms(raw: i64) -> i64 {
    if raw.abs() >= 1_000_000_000_000 {
        raw
    } else {
        raw.saturating_mul(1000)
    }
}

fn read_usage_ledger_events(
    conn: &Connection,
    query: &TurnTelemetryQuery,
    max_rows: usize,
) -> Result<(Vec<TurnPromptTokenRecord>, bool), TelemetryReadError> {
    let version = conn
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map_err(|err| TelemetryReadError::Unreadable(err.to_string()))?;
    if version != 0 && version != USAGE_LEDGER_SCHEMA_VERSION {
        return Err(TelemetryReadError::Unreadable(format!(
            "unsupported usage ledger schema version {version}"
        )));
    }

    let cols = table_columns(conn, "events")?;
    for required in [
        "cursor_id",
        "seq",
        "provider",
        "model",
        "session_id",
        "input_tokens",
    ] {
        if !cols.contains(required) {
            return Ok((Vec::new(), false));
        }
    }

    // Exclude hourly archived-rollup aggregate rows so per-turn averages/maxes stay accurate.
    let session_filter = if query.session_id.is_some() {
        " AND session_id = ?1"
    } else {
        ""
    };
    let fetch_limit = max_rows.saturating_add(1);
    let sql = format!(
        "SELECT \
            cursor_id, seq, provider, model, session_id, dedup_key, \
            ts_secs, ts_nanos, input_tokens, cache_read_tokens, cache_write_tokens, \
            output_tokens, reasoning_tokens \
         FROM events \
         WHERE session_id != 'archived-rollup' \
           AND (dedup_key IS NULL OR dedup_key NOT LIKE 'archived-rollup:%'){session_filter} \
         ORDER BY (ts_secs IS NULL) ASC, ts_secs DESC, COALESCE(ts_nanos, 0) DESC, \
                  seq DESC, session_id DESC, cursor_id DESC \
         LIMIT {fetch_limit}"
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;
    let mut rows = match query.session_id.as_deref() {
        Some(session) => stmt.query([session]),
        None => stmt.query([]),
    }
    .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?;

    let mut out = Vec::new();
    let mut truncated = false;
    while let Some(row) = rows
        .next()
        .map_err(|err| TelemetryReadError::QueryFailed(err.to_string()))?
    {
        if out.len() >= max_rows {
            truncated = true;
            break;
        }
        let cursor_id = read_i64(row, 0).unwrap_or(0);
        let seq = read_i64(row, 1).unwrap_or(0);
        let provider = read_opt_string(row, 2);
        let model = read_opt_string(row, 3);
        let session_id = read_string_lossy(row, 4);
        let dedup_key = read_opt_string(row, 5);
        let ts_secs = read_i64(row, 6);
        let ts_nanos = read_i64(row, 7).unwrap_or(0).clamp(0, 999_999_999) as u64;
        let (timestamp_ms, timestamp_subms_nanos) = match ts_secs {
            Some(secs) => (
                Some(
                    secs.saturating_mul(1000)
                        .saturating_add((ts_nanos / 1_000_000) as i64),
                ),
                (ts_nanos % 1_000_000) as u32,
            ),
            None => (None, 0),
        };
        let input_tokens = read_u64_clamped(row, 8);
        let cache_read_tokens = read_u64_clamped(row, 9);
        let cache_write_tokens = read_u64_clamped(row, 10);
        let prompt_tokens = input_tokens
            .saturating_add(cache_read_tokens)
            .saturating_add(cache_write_tokens);
        let output_tokens = read_u64_clamped(row, 11);
        let reasoning_tokens = read_u64_clamped(row, 12);

        out.push(TurnPromptTokenRecord {
            session_id,
            turn_id: format!("{cursor_id}:{seq}"),
            provider,
            model,
            timestamp_ms,
            timestamp_subms_nanos,
            turn_seq: seq,
            source_rowid: cursor_id.saturating_mul(1_000_000).saturating_add(seq),
            dedup_key,
            prompt_tokens,
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            reasoning_tokens,
        });
    }
    Ok((out, truncated))
}

fn read_i64(row: &Row<'_>, idx: usize) -> Option<i64> {
    match row.get_ref(idx).ok()? {
        ValueRef::Integer(v) => Some(v),
        ValueRef::Real(v) if v.is_finite() => Some(v as i64),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok()?.trim().parse().ok(),
        _ => None,
    }
}

fn read_u64_clamped(row: &Row<'_>, idx: usize) -> u64 {
    read_i64(row, idx)
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(0)
}

fn read_opt_string(row: &Row<'_>, idx: usize) -> Option<String> {
    match row.get_ref(idx).ok()? {
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).ok()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        ValueRef::Integer(v) => Some(v.to_string()),
        _ => None,
    }
}

fn read_string_lossy(row: &Row<'_>, idx: usize) -> String {
    read_opt_string(row, idx).unwrap_or_default()
}

#[cfg(test)]
#[path = "stats_telemetry_tests.rs"]
mod tests;
