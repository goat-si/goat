//! Materialized 30-minute rollups, directory mtime cache, and persisted wire snapshot cache
//! for the SQLite usage ledger.
//!
//! Instead of scanning and deduplicating hundreds of thousands of raw `events` rows on every
//! snapshot query, this module maintains two small materialized tables inside the same write
//! transaction as `events`:
//! - `rollup_resolved_keys`: one deduplicated row per `(provider, dedup_key)` (exact merge order).
//! - `rollup_session_buckets`: pre-aggregated `(bucket_30m, provider, session_id, model)` slices.
//!
//! Snapshot queries scan `rollup_session_buckets` (typically a few hundred to a few thousand rows)
//! and fall back to exact row lookups via `idx_events_ts_provider` and `rollup_resolved_keys_bucket`
//! ONLY for the at-most-4 boundary 30-minute buckets that straddle a window cutoff or local day flip.

mod bucket;
mod maintenance;
mod prune;
mod query;

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;
use rusqlite::{Connection, params};

use super::ledger_db::{meta_get, meta_set};
use super::pricing_catalog::PricingCatalog;
use super::types::UsageEvent;

pub(super) use maintenance::{apply_cursor_delta, cursor_dedup_keys, rebuild_rollups};
pub(super) use prune::{PRUNE_BATCH_EVENTS, PRUNE_COOLDOWN_SECS, prune_old_raw_events};
pub(super) use query::{
    fold_frozen_into_bucket, fold_frozen_into_snapshot, query_bucket_from_rollups,
    query_snapshot_from_rollups, visit_frozen_buckets_for_window,
};

macro_rules! rollup_bucket_table_ddl {
    ($table:literal) => {
        concat!(
            "CREATE TABLE IF NOT EXISTS ",
            $table,
            " (\n\
    bucket_30m INTEGER NOT NULL,\n\
    provider TEXT NOT NULL,\n\
    session_id TEXT NOT NULL,\n\
    model TEXT NOT NULL,\n\
    first_seen_secs INTEGER,\n\
    first_seen_nanos INTEGER,\n\
    last_seen_secs INTEGER,\n\
    last_seen_nanos INTEGER,\n\
    event_count INTEGER NOT NULL,\n\
    input_tokens INTEGER NOT NULL,\n\
    cache_read_tokens INTEGER NOT NULL,\n\
    cache_write_tokens INTEGER NOT NULL,\n\
    output_tokens INTEGER NOT NULL,\n\
    reasoning_tokens INTEGER NOT NULL,\n\
    estimated_cost_pico BLOB NOT NULL,\n\
    reported_cost_pico BLOB NOT NULL,\n\
    reported_event_count INTEGER NOT NULL,\n\
    effective_cost_pico BLOB NOT NULL,\n\
    priced_event_count INTEGER NOT NULL,\n\
    unpriced_event_count INTEGER NOT NULL,\n\
    PRIMARY KEY (bucket_30m, provider, session_id, model)\n\
) WITHOUT ROWID;\n"
        )
    };
}

/// Additive durable table storing collapsed `>90d` rollups after raw `events` and
/// `rollup_resolved_keys` have been pruned. Survives `rebuild_rollups` (e.g. pricing catalog
/// changes) and is strictly partitioned from live `events` / `rollup_session_buckets`.
pub(super) const SCHEMA_FROZEN_ROLLUPS: &str = rollup_bucket_table_ddl!("rollup_frozen_buckets");

/// Schema v2 additive DDL: timestamp index, materialized rollup tables, and dir mtime cache.
pub(super) const SCHEMA_V2: &str = concat!(
    "CREATE INDEX IF NOT EXISTS idx_events_ts_provider ON events (ts_secs, provider);\n",
    rollup_bucket_table_ddl!("rollup_session_buckets"),
    rollup_bucket_table_ddl!("rollup_frozen_buckets"),
    "CREATE TABLE IF NOT EXISTS rollup_resolved_keys (\n\
    provider TEXT NOT NULL,\n\
    dedup_key TEXT NOT NULL,\n\
    bucket_30m INTEGER NOT NULL,\n\
    model TEXT NOT NULL,\n\
    session_id TEXT NOT NULL,\n\
    ts_secs INTEGER,\n\
    ts_nanos INTEGER,\n\
    input_tokens INTEGER NOT NULL,\n\
    cache_read_tokens INTEGER NOT NULL,\n\
    cache_write_tokens INTEGER NOT NULL,\n\
    cache_write_5m_tokens INTEGER,\n\
    cache_write_1h_tokens INTEGER,\n\
    output_tokens INTEGER NOT NULL,\n\
    reasoning_tokens INTEGER NOT NULL,\n\
    reported_cost_usd REAL,\n\
    PRIMARY KEY (provider, dedup_key)\n\
) WITHOUT ROWID;\n\
CREATE INDEX IF NOT EXISTS rollup_resolved_keys_bucket ON rollup_resolved_keys (bucket_30m);\n\
CREATE TABLE IF NOT EXISTS dir_mtimes (\n\
    dir_path TEXT PRIMARY KEY,\n\
    mtime_secs INTEGER NOT NULL,\n\
    mtime_nanos INTEGER NOT NULL\n\
) WITHOUT ROWID;\n"
);

pub(super) const BUCKET_SECS: i64 = 1_800;
pub(super) const NO_TS_BUCKET: i64 = i64::MIN;

const META_ROLLUP_READY: &str = "rollup_ready";
const META_ROLLUP_PRICING_FP: &str = "rollup_pricing_fp";
const META_CACHED_WIRE_SNAPSHOT: &str = "cached_wire_snapshot";
const META_CACHED_WIRE_PRICING_FP: &str = "cached_wire_pricing_fp";
const META_ROLLUP_LAST_PRUNED_AT: &str = "rollup_last_pruned_at";

/// Ensures `rollup_frozen_buckets` exists on pre-existing v2 databases without bumping schema version.
pub(super) fn ensure_frozen_rollup_table(conn: &Connection) -> rusqlite::Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'rollup_frozen_buckets')",
        [],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(());
    }
    conn.execute_batch(SCHEMA_FROZEN_ROLLUPS)
}

/// Clears durable frozen rollups (used only on a full legacy checkpoint re-import).
pub(super) fn clear_frozen_rollups(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM rollup_frozen_buckets;
         DELETE FROM meta WHERE key = 'rollup_last_pruned_at';",
    )
}

pub(super) fn bucket_for_ts(ts: Option<DateTime<Utc>>) -> i64 {
    ts.map_or(NO_TS_BUCKET, |t| t.timestamp().div_euclid(BUCKET_SECS))
}

fn bucket_bounds_secs(bucket: i64) -> Option<(i64, i64)> {
    if bucket == NO_TS_BUCKET {
        return None;
    }
    let start = bucket.saturating_mul(BUCKET_SECS);
    let end = bucket.saturating_add(1).saturating_mul(BUCKET_SECS);
    Some((start, end))
}

fn bucket_key_for(ev: &UsageEvent) -> bucket::BucketKey {
    (
        bucket_for_ts(ev.timestamp),
        ev.provider,
        ev.session_id.clone(),
        ev.model.clone(),
    )
}

/// True when materialized rollups exist and match the active pricing catalog fingerprint.
pub(super) fn is_rollup_valid(
    conn: &Connection,
    catalog: &PricingCatalog,
) -> rusqlite::Result<bool> {
    if meta_get(conn, META_ROLLUP_READY)?.as_deref() != Some("1") {
        return Ok(false);
    }
    let fp = catalog.fingerprint();
    Ok(meta_get(conn, META_ROLLUP_PRICING_FP)?.as_deref() == Some(fp.as_str()))
}

/// Clears materialized rollups and cached wire snapshot inside the caller's transaction.
pub(super) fn invalidate_rollups(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM rollup_session_buckets;
         DELETE FROM rollup_resolved_keys;
         DELETE FROM meta WHERE key IN (
             'rollup_ready', 'rollup_pricing_fp',
             'cached_wire_snapshot', 'cached_wire_pricing_fp'
         );",
    )
}

/// Removes only the persisted wire snapshot cache (e.g. after pricing overrides change).
pub(super) fn clear_cached_wire_snapshot(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DELETE FROM meta WHERE key IN ('cached_wire_snapshot', 'cached_wire_pricing_fp');",
    )
}

/// Reads the persisted wire snapshot if present and matching `catalog`.
pub(super) fn read_cached_wire_snapshot(
    conn: &Connection,
    catalog: &PricingCatalog,
) -> rusqlite::Result<Option<WireSnapshot>> {
    let fp = catalog.fingerprint();
    if meta_get(conn, META_CACHED_WIRE_PRICING_FP)?.as_deref() != Some(fp.as_str()) {
        return Ok(None);
    }
    let Some(raw) = meta_get(conn, META_CACHED_WIRE_SNAPSHOT)? else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<WireSnapshot>(&raw).ok())
}

/// Persists `wire` alongside `catalog`'s fingerprint for 0ms first paint on restart.
pub(super) fn write_cached_wire_snapshot(
    conn: &Connection,
    wire: &WireSnapshot,
    catalog: &PricingCatalog,
) -> rusqlite::Result<()> {
    let raw = serde_json::to_string(wire)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let fp = catalog.fingerprint();
    meta_set(conn, META_CACHED_WIRE_SNAPSHOT, &raw)?;
    meta_set(conn, META_CACHED_WIRE_PRICING_FP, &fp)?;
    Ok(())
}

/// Loads cached directory mtimes used to skip unchanged historical log subdirectories.
pub(super) fn load_dir_mtimes(conn: &Connection) -> rusqlite::Result<HashMap<String, (i64, u32)>> {
    let mut stmt =
        conn.prepare_cached("SELECT dir_path, mtime_secs, mtime_nanos FROM dir_mtimes")?;
    let rows = stmt.query_map([], |row| {
        let path: String = row.get(0)?;
        let secs: i64 = row.get(1)?;
        let nanos: i64 = row.get(2)?;
        Ok((path, (secs, u32::try_from(nanos).unwrap_or(0))))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (path, mtime) = row?;
        out.insert(path, mtime);
    }
    Ok(out)
}

/// Persists updated directory mtimes inside the caller's transaction.
pub(super) fn save_dir_mtimes(
    conn: &Connection,
    mtimes: &HashMap<String, (i64, u32)>,
) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM dir_mtimes", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO dir_mtimes (dir_path, mtime_secs, mtime_nanos) VALUES (?1, ?2, ?3)",
    )?;
    for (path, (secs, nanos)) in mtimes {
        stmt.execute(params![path, secs, i64::from(*nanos)])?;
    }
    Ok(())
}
