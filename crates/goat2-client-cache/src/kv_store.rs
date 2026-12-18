//! Bounded key-value metadata store (`kv_entries`) inside `goat2-client-cache`.
//!
//! Stores lightweight shell/boot metadata (last route, active machine, cursors, drafts) with versioning and
//! optional TTL expiration, sharing the same WAL bounds and suspension lifecycle as conversation baselines.

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::CacheError;
use crate::model::{KvEntry, MAX_KV_LIST_LIMIT};

pub(crate) const KV_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS kv_entries (
    key TEXT PRIMARY KEY NOT NULL,
    value BLOB NOT NULL,
    version INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_kv_entries_expires
    ON kv_entries (expires_at_ms)
    WHERE expires_at_ms IS NOT NULL;
";

pub(crate) fn put_kv(
    conn: &Connection,
    key: &str,
    value: &[u8],
    version: u64,
    updated_at_ms: i64,
    expires_at_ms: Option<i64>,
) -> Result<(), CacheError> {
    let version_sql = i64::try_from(version).unwrap_or(i64::MAX);
    // Skip writing when the stored row is already identical so idempotent flushes add 0 WAL frames.
    let unchanged: Option<i64> = conn
        .prepare_cached(
            "SELECT 1 FROM kv_entries
             WHERE key = ?1 AND value = ?2 AND version = ?3 AND updated_at_ms = ?4 AND expires_at_ms IS ?5",
        )?
        .query_row(
            params![key, value, version_sql, updated_at_ms, expires_at_ms],
            |row| row.get(0),
        )
        .optional()?;
    if unchanged.is_some() {
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO kv_entries (key, value, version, updated_at_ms, expires_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(key) DO UPDATE SET
             value = excluded.value,
             version = excluded.version,
             updated_at_ms = excluded.updated_at_ms,
             expires_at_ms = excluded.expires_at_ms",
    )?
    .execute(params![
        key,
        value,
        version_sql,
        updated_at_ms,
        expires_at_ms
    ])?;
    Ok(())
}

pub(crate) fn delete_kv(conn: &Connection, key: &str) -> Result<(), CacheError> {
    conn.prepare_cached("DELETE FROM kv_entries WHERE key = ?1")?
        .execute(params![key])?;
    Ok(())
}

pub(crate) fn prune_expired_kv(conn: &Connection, now_ms: i64) -> Result<(), CacheError> {
    conn.prepare_cached(
        "DELETE FROM kv_entries WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?1",
    )?
    .execute(params![now_ms])?;
    Ok(())
}

pub(crate) fn clear_kv_prefix(conn: &Connection, prefix: &str) -> Result<(), CacheError> {
    match prefix_upper_bound(prefix) {
        Some(upper) => {
            conn.prepare_cached("DELETE FROM kv_entries WHERE key >= ?1 AND key < ?2")?
                .execute(params![prefix, upper])?;
        }
        None => {
            conn.prepare_cached("DELETE FROM kv_entries WHERE key >= ?1")?
                .execute(params![prefix])?;
        }
    }
    Ok(())
}

pub(crate) fn clear_all_kv(conn: &Connection) -> Result<(), CacheError> {
    conn.prepare_cached("DELETE FROM kv_entries")?.execute([])?;
    Ok(())
}

pub(crate) fn get_kv(
    conn: &Connection,
    key: &str,
    now_ms: Option<i64>,
) -> Result<Option<KvEntry>, CacheError> {
    let row = conn
        .prepare_cached(
            "SELECT key, value, version, updated_at_ms, expires_at_ms FROM kv_entries WHERE key = ?1",
        )?
        .query_row(params![key], decode_kv_row)
        .optional()?;
    Ok(row.filter(|entry| is_live(entry, now_ms)))
}

pub(crate) fn get_kv_batch(
    conn: &Connection,
    keys: &[String],
    now_ms: Option<i64>,
) -> Result<Vec<KvEntry>, CacheError> {
    if keys.len() > MAX_KV_LIST_LIMIT as usize {
        return Err(CacheError::InvalidInput(format!(
            "{} keys in get_kv_batch (max {MAX_KV_LIST_LIMIT})",
            keys.len()
        )));
    }
    let mut out = Vec::with_capacity(keys.len());
    let mut stmt = conn.prepare_cached(
        "SELECT key, value, version, updated_at_ms, expires_at_ms FROM kv_entries WHERE key = ?1",
    )?;
    for key in keys {
        if let Some(entry) = stmt.query_row(params![key], decode_kv_row).optional()?
            && is_live(&entry, now_ms)
        {
            out.push(entry);
        }
    }
    Ok(out)
}

pub(crate) fn list_kv_prefix(
    conn: &Connection,
    prefix: &str,
    after_key: Option<&str>,
    now_ms: Option<i64>,
    limit: u32,
) -> Result<Vec<KvEntry>, CacheError> {
    let capped = i64::from(limit.clamp(1, MAX_KV_LIST_LIMIT));
    let mut out = Vec::new();
    match (prefix_upper_bound(prefix), after_key) {
        (Some(upper), Some(after)) => {
            let mut stmt = conn.prepare_cached(
                "SELECT key, value, version, updated_at_ms, expires_at_ms
                 FROM kv_entries
                 WHERE key >= ?1 AND key < ?2 AND key > ?3
                   AND (?4 IS NULL OR expires_at_ms IS NULL OR expires_at_ms > ?4)
                 ORDER BY key ASC
                 LIMIT ?5",
            )?;
            let rows =
                stmt.query_map(params![prefix, upper, after, now_ms, capped], decode_kv_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        (Some(upper), None) => {
            let mut stmt = conn.prepare_cached(
                "SELECT key, value, version, updated_at_ms, expires_at_ms
                 FROM kv_entries
                 WHERE key >= ?1 AND key < ?2
                   AND (?3 IS NULL OR expires_at_ms IS NULL OR expires_at_ms > ?3)
                 ORDER BY key ASC
                 LIMIT ?4",
            )?;
            let rows = stmt.query_map(params![prefix, upper, now_ms, capped], decode_kv_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        (None, Some(after)) => {
            let mut stmt = conn.prepare_cached(
                "SELECT key, value, version, updated_at_ms, expires_at_ms
                 FROM kv_entries
                 WHERE key >= ?1 AND key > ?2
                   AND (?3 IS NULL OR expires_at_ms IS NULL OR expires_at_ms > ?3)
                 ORDER BY key ASC
                 LIMIT ?4",
            )?;
            let rows = stmt.query_map(params![prefix, after, now_ms, capped], decode_kv_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        (None, None) => {
            let mut stmt = conn.prepare_cached(
                "SELECT key, value, version, updated_at_ms, expires_at_ms
                 FROM kv_entries
                 WHERE key >= ?1
                   AND (?2 IS NULL OR expires_at_ms IS NULL OR expires_at_ms > ?2)
                 ORDER BY key ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![prefix, now_ms, capped], decode_kv_row)?;
            for row in rows {
                out.push(row?);
            }
        }
    }
    Ok(out)
}

fn decode_kv_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<KvEntry> {
    let version: i64 = row.get(2)?;
    Ok(KvEntry {
        key: row.get(0)?,
        value: row.get(1)?,
        version: u64::try_from(version).unwrap_or(0),
        updated_at_ms: row.get(3)?,
        expires_at_ms: row.get(4)?,
    })
}

fn is_live(entry: &KvEntry, now_ms: Option<i64>) -> bool {
    match (entry.expires_at_ms, now_ms) {
        (Some(expires), Some(now)) => expires > now,
        _ => true,
    }
}

/// Computes the smallest string strictly greater than every string starting with `prefix` in UTF-8 binary
/// order (SQLite's default BINARY collation), so prefix scans use the primary key B-tree directly.
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return None;
    }
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(ch) = chars.pop() {
        if let Some(next) = next_valid_char(ch) {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

fn next_valid_char(ch: char) -> Option<char> {
    let mut code = u32::from(ch).checked_add(1)?;
    while code <= u32::from(char::MAX) {
        if let Some(next) = char::from_u32(code) {
            return Some(next);
        }
        code = code.checked_add(1)?;
    }
    None
}
