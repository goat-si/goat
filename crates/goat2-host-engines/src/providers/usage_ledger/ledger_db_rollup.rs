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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, Duration, TimeZone, Utc};
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::aggregate::{
    RollupBucketRow, SnapshotAccumulator, WindowAccumulator, event_cost, usd_to_pico,
};
use super::ledger_db_query::{EVENT_COLUMNS, Grouping, read_event, visit_deduped_cancellable};
use super::pricing_catalog::PricingCatalog;
use super::scanner::is_cancelled;
use super::types::{
    UsageBucketReport, UsageEvent, UsageLedgerSnapshot, UsageProvider, UsageWindow,
};

/// Additive durable table storing collapsed `>90d` rollups after raw `events` and
/// `rollup_resolved_keys` have been pruned. Survives `rebuild_rollups` (e.g. pricing catalog
/// changes) and is strictly partitioned from live `events` / `rollup_session_buckets`.
pub(super) const SCHEMA_FROZEN_ROLLUPS: &str = "
CREATE TABLE IF NOT EXISTS rollup_frozen_buckets (
    bucket_30m INTEGER NOT NULL,
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL,
    model TEXT NOT NULL,
    first_seen_secs INTEGER,
    first_seen_nanos INTEGER,
    last_seen_secs INTEGER,
    last_seen_nanos INTEGER,
    event_count INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    estimated_cost_pico BLOB NOT NULL,
    reported_cost_pico BLOB NOT NULL,
    reported_event_count INTEGER NOT NULL,
    effective_cost_pico BLOB NOT NULL,
    priced_event_count INTEGER NOT NULL,
    unpriced_event_count INTEGER NOT NULL,
    PRIMARY KEY (bucket_30m, provider, session_id, model)
) WITHOUT ROWID;
";

/// Schema v2 additive DDL: timestamp index, materialized rollup tables, and dir mtime cache.
pub(super) const SCHEMA_V2: &str = "
CREATE INDEX IF NOT EXISTS idx_events_ts_provider ON events (ts_secs, provider);
CREATE TABLE IF NOT EXISTS rollup_session_buckets (
    bucket_30m INTEGER NOT NULL,
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL,
    model TEXT NOT NULL,
    first_seen_secs INTEGER,
    first_seen_nanos INTEGER,
    last_seen_secs INTEGER,
    last_seen_nanos INTEGER,
    event_count INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    estimated_cost_pico BLOB NOT NULL,
    reported_cost_pico BLOB NOT NULL,
    reported_event_count INTEGER NOT NULL,
    effective_cost_pico BLOB NOT NULL,
    priced_event_count INTEGER NOT NULL,
    unpriced_event_count INTEGER NOT NULL,
    PRIMARY KEY (bucket_30m, provider, session_id, model)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS rollup_frozen_buckets (
    bucket_30m INTEGER NOT NULL,
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL,
    model TEXT NOT NULL,
    first_seen_secs INTEGER,
    first_seen_nanos INTEGER,
    last_seen_secs INTEGER,
    last_seen_nanos INTEGER,
    event_count INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    estimated_cost_pico BLOB NOT NULL,
    reported_cost_pico BLOB NOT NULL,
    reported_event_count INTEGER NOT NULL,
    effective_cost_pico BLOB NOT NULL,
    priced_event_count INTEGER NOT NULL,
    unpriced_event_count INTEGER NOT NULL,
    PRIMARY KEY (bucket_30m, provider, session_id, model)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS rollup_resolved_keys (
    provider TEXT NOT NULL,
    dedup_key TEXT NOT NULL,
    bucket_30m INTEGER NOT NULL,
    model TEXT NOT NULL,
    session_id TEXT NOT NULL,
    ts_secs INTEGER,
    ts_nanos INTEGER,
    input_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    cache_write_5m_tokens INTEGER,
    cache_write_1h_tokens INTEGER,
    output_tokens INTEGER NOT NULL,
    reasoning_tokens INTEGER NOT NULL,
    reported_cost_usd REAL,
    PRIMARY KEY (provider, dedup_key)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rollup_resolved_keys_bucket ON rollup_resolved_keys (bucket_30m);
CREATE TABLE IF NOT EXISTS dir_mtimes (
    dir_path TEXT PRIMARY KEY,
    mtime_secs INTEGER NOT NULL,
    mtime_nanos INTEGER NOT NULL
) WITHOUT ROWID;
";

pub(super) const BUCKET_SECS: i64 = 1_800;
pub(super) const NO_TS_BUCKET: i64 = i64::MIN;

const META_ROLLUP_READY: &str = "rollup_ready";
const META_ROLLUP_PRICING_FP: &str = "rollup_pricing_fp";
const META_CACHED_WIRE_SNAPSHOT: &str = "cached_wire_snapshot";
const META_CACHED_WIRE_PRICING_FP: &str = "cached_wire_pricing_fp";
const META_ROLLUP_LAST_PRUNED_AT: &str = "rollup_last_pruned_at";
/// Minimum interval between completed `>90d` prune passes (6 hours).
pub(super) const PRUNE_COOLDOWN_SECS: i64 = 6 * 60 * 60;
/// Maximum raw event rows deleted per scan transaction so initial backlogs drain smoothly.
pub(super) const PRUNE_BATCH_EVENTS: usize = 50_000;
/// Maximum rows held in Rust heap per inner chunk during pruning (keeps peak heap O(1)).
const PRUNE_CHUNK_ROWS: usize = 512;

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

fn to_i64(v: u64) -> i64 {
    i64::from_ne_bytes(v.to_ne_bytes())
}

fn to_u64(v: i64) -> u64 {
    u64::from_ne_bytes(v.to_ne_bytes())
}

fn encode_i128(v: i128) -> [u8; 16] {
    v.to_le_bytes()
}

fn decode_i128(row: &Row<'_>, col: usize) -> rusqlite::Result<i128> {
    let bytes = row.get_ref(col)?.as_blob()?;
    let arr: [u8; 16] = bytes.try_into().map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            col,
            rusqlite::types::Type::Blob,
            "invalid 16-byte i128 pico-dollar blob".into(),
        )
    })?;
    Ok(i128::from_le_bytes(arr))
}

fn provider_from_str(raw: &str) -> Option<UsageProvider> {
    Some(match raw {
        "codex" => UsageProvider::Codex,
        "claude" => UsageProvider::Claude,
        "gemini" => UsageProvider::Gemini,
        "antigravity" => UsageProvider::Antigravity,
        "opencode" => UsageProvider::OpenCode,
        "cursor" => UsageProvider::Cursor,
        "grok" => UsageProvider::Grok,
        "pi" => UsageProvider::Pi,
        "omo" => UsageProvider::Omo,
        "other" => UsageProvider::Other,
        _ => return None,
    })
}

fn decode_ts(
    secs: Option<i64>,
    nanos: Option<i64>,
    col: usize,
) -> rusqlite::Result<Option<DateTime<Utc>>> {
    match secs {
        None => Ok(None),
        Some(secs) => {
            let nanos = u32::try_from(nanos.unwrap_or(0)).map_err(|_| {
                rusqlite::Error::FromSqlConversionFailure(
                    col,
                    rusqlite::types::Type::Integer,
                    "invalid rollup timestamp nanos".into(),
                )
            })?;
            DateTime::from_timestamp(secs, nanos)
                .map(Some)
                .ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        col,
                        rusqlite::types::Type::Integer,
                        "invalid rollup timestamp secs".into(),
                    )
                })
        }
    }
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

fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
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

#[derive(Debug, Clone, Default)]
struct StoredBucket {
    first_seen: Option<DateTime<Utc>>,
    last_seen: Option<DateTime<Utc>>,
    event_count: u64,
    input_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    estimated_cost_pico: i128,
    reported_cost_pico: i128,
    reported_event_count: u64,
    effective_cost_pico: i128,
    priced_event_count: u64,
    unpriced_event_count: u64,
}

impl StoredBucket {
    fn add_event(&mut self, ev: &UsageEvent, catalog: &PricingCatalog) {
        let cost = event_cost(ev, Some(catalog));
        if let Some(ts) = ev.timestamp {
            self.first_seen = Some(match self.first_seen {
                Some(prev) => prev.min(ts),
                None => ts,
            });
            self.last_seen = Some(match self.last_seen {
                Some(prev) => prev.max(ts),
                None => ts,
            });
        }
        self.event_count = self.event_count.saturating_add(1);
        self.input_tokens = self.input_tokens.saturating_add(ev.tokens.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(ev.tokens.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(ev.tokens.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(ev.tokens.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(ev.tokens.reasoning_tokens);
        if let Some(est) = cost.estimated_usd {
            self.estimated_cost_pico = self.estimated_cost_pico.saturating_add(usd_to_pico(est));
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_pico = self.reported_cost_pico.saturating_add(usd_to_pico(rep));
            self.reported_event_count = self.reported_event_count.saturating_add(1);
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_pico = self.effective_cost_pico.saturating_add(usd_to_pico(eff));
            self.priced_event_count = self.priced_event_count.saturating_add(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_add(1);
        }
    }

    /// Subtracts `ev` from this bucket. Returns `true` if the bucket must be recomputed from
    /// source rows (because a token counter was saturated at `u64::MAX` or `ev.timestamp` sat on
    /// `first_seen`/`last_seen`).
    fn sub_event(&mut self, ev: &UsageEvent, catalog: &PricingCatalog) -> bool {
        let saturated = self.input_tokens == u64::MAX
            || self.cache_read_tokens == u64::MAX
            || self.cache_write_tokens == u64::MAX
            || self.output_tokens == u64::MAX
            || self.reasoning_tokens == u64::MAX;
        let bound_hit = ev
            .timestamp
            .is_some_and(|ts| self.first_seen == Some(ts) || self.last_seen == Some(ts));

        let cost = event_cost(ev, Some(catalog));
        self.event_count = self.event_count.saturating_sub(1);
        self.input_tokens = self.input_tokens.saturating_sub(ev.tokens.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_sub(ev.tokens.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_sub(ev.tokens.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_sub(ev.tokens.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_sub(ev.tokens.reasoning_tokens);
        if let Some(est) = cost.estimated_usd {
            self.estimated_cost_pico = self.estimated_cost_pico.saturating_sub(usd_to_pico(est));
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_pico = self.reported_cost_pico.saturating_sub(usd_to_pico(rep));
            self.reported_event_count = self.reported_event_count.saturating_sub(1);
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_pico = self.effective_cost_pico.saturating_sub(usd_to_pico(eff));
            self.priced_event_count = self.priced_event_count.saturating_sub(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_sub(1);
        }
        if self.event_count == 0 {
            *self = Self::default();
            return false;
        }
        saturated || bound_hit
    }

    fn merge_from(&mut self, other: &Self) {
        if other.event_count == 0 {
            return;
        }
        if let Some(ts) = other.first_seen {
            self.first_seen = Some(match self.first_seen {
                Some(prev) => prev.min(ts),
                None => ts,
            });
        }
        if let Some(ts) = other.last_seen {
            self.last_seen = Some(match self.last_seen {
                Some(prev) => prev.max(ts),
                None => ts,
            });
        }
        self.event_count = self.event_count.saturating_add(other.event_count);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.estimated_cost_pico = self
            .estimated_cost_pico
            .saturating_add(other.estimated_cost_pico);
        self.reported_cost_pico = self
            .reported_cost_pico
            .saturating_add(other.reported_cost_pico);
        self.reported_event_count = self
            .reported_event_count
            .saturating_add(other.reported_event_count);
        self.effective_cost_pico = self
            .effective_cost_pico
            .saturating_add(other.effective_cost_pico);
        self.priced_event_count = self
            .priced_event_count
            .saturating_add(other.priced_event_count);
        self.unpriced_event_count = self
            .unpriced_event_count
            .saturating_add(other.unpriced_event_count);
    }
}

type BucketKey = (i64, UsageProvider, String, String);

fn upsert_resolved_key(conn: &Connection, ev: &UsageEvent) -> rusqlite::Result<()> {
    let Some(dedup_key) = ev.dedup_key.as_deref() else {
        return Ok(());
    };
    let t = &ev.tokens;
    conn.prepare_cached(
        "INSERT INTO rollup_resolved_keys (
             provider, dedup_key, bucket_30m, model, session_id, ts_secs, ts_nanos,
             input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
             cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(provider, dedup_key) DO UPDATE SET
             bucket_30m = excluded.bucket_30m,
             model = excluded.model,
             session_id = excluded.session_id,
             ts_secs = excluded.ts_secs,
             ts_nanos = excluded.ts_nanos,
             input_tokens = excluded.input_tokens,
             cache_read_tokens = excluded.cache_read_tokens,
             cache_write_tokens = excluded.cache_write_tokens,
             cache_write_5m_tokens = excluded.cache_write_5m_tokens,
             cache_write_1h_tokens = excluded.cache_write_1h_tokens,
             output_tokens = excluded.output_tokens,
             reasoning_tokens = excluded.reasoning_tokens,
             reported_cost_usd = excluded.reported_cost_usd",
    )?
    .execute(params![
        ev.provider.as_str(),
        dedup_key,
        bucket_for_ts(ev.timestamp),
        ev.model,
        ev.session_id,
        ev.timestamp.map(|ts| ts.timestamp()),
        ev.timestamp
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        to_i64(t.input_tokens),
        to_i64(t.cache_read_tokens),
        to_i64(t.cache_write_tokens),
        t.cache_write_5m_tokens.map(to_i64),
        t.cache_write_1h_tokens.map(to_i64),
        to_i64(t.output_tokens),
        to_i64(t.reasoning_tokens),
        ev.reported_cost_usd,
    ])?;
    Ok(())
}

fn upsert_bucket_row(
    conn: &Connection,
    key: &BucketKey,
    acc: &StoredBucket,
) -> rusqlite::Result<()> {
    let (bucket_30m, provider, session_id, model) = key;
    if acc.event_count == 0 {
        conn.prepare_cached(
            "DELETE FROM rollup_session_buckets \
             WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4",
        )?
        .execute(params![bucket_30m, provider.as_str(), session_id, model])?;
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO rollup_session_buckets (
             bucket_30m, provider, session_id, model,
             first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
             event_count, input_tokens, cache_read_tokens, cache_write_tokens,
             output_tokens, reasoning_tokens,
             estimated_cost_pico, reported_cost_pico, reported_event_count,
             effective_cost_pico, priced_event_count, unpriced_event_count
         ) VALUES (
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
             ?15, ?16, ?17, ?18, ?19, ?20
         )
         ON CONFLICT(bucket_30m, provider, session_id, model) DO UPDATE SET
             first_seen_secs = excluded.first_seen_secs,
             first_seen_nanos = excluded.first_seen_nanos,
             last_seen_secs = excluded.last_seen_secs,
             last_seen_nanos = excluded.last_seen_nanos,
             event_count = excluded.event_count,
             input_tokens = excluded.input_tokens,
             cache_read_tokens = excluded.cache_read_tokens,
             cache_write_tokens = excluded.cache_write_tokens,
             output_tokens = excluded.output_tokens,
             reasoning_tokens = excluded.reasoning_tokens,
             estimated_cost_pico = excluded.estimated_cost_pico,
             reported_cost_pico = excluded.reported_cost_pico,
             reported_event_count = excluded.reported_event_count,
             effective_cost_pico = excluded.effective_cost_pico,
             priced_event_count = excluded.priced_event_count,
             unpriced_event_count = excluded.unpriced_event_count",
    )?
    .execute(params![
        bucket_30m,
        provider.as_str(),
        session_id,
        model,
        acc.first_seen.map(|ts| ts.timestamp()),
        acc.first_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        acc.last_seen.map(|ts| ts.timestamp()),
        acc.last_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        to_i64(acc.event_count),
        to_i64(acc.input_tokens),
        to_i64(acc.cache_read_tokens),
        to_i64(acc.cache_write_tokens),
        to_i64(acc.output_tokens),
        to_i64(acc.reasoning_tokens),
        encode_i128(acc.estimated_cost_pico).as_slice(),
        encode_i128(acc.reported_cost_pico).as_slice(),
        to_i64(acc.reported_event_count),
        encode_i128(acc.effective_cost_pico).as_slice(),
        to_i64(acc.priced_event_count),
        to_i64(acc.unpriced_event_count),
    ])?;
    Ok(())
}

fn load_stored_bucket(
    conn: &Connection,
    key: &BucketKey,
) -> rusqlite::Result<Option<StoredBucket>> {
    let (bucket_30m, provider, session_id, model) = key;
    let mut stmt = conn.prepare_cached(
        "SELECT first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_session_buckets
         WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4",
    )?;
    stmt.query_row(
        params![bucket_30m, provider.as_str(), session_id, model],
        |row| {
            Ok(StoredBucket {
                first_seen: decode_ts(row.get(0)?, row.get(1)?, 0)?,
                last_seen: decode_ts(row.get(2)?, row.get(3)?, 2)?,
                event_count: to_u64(row.get(4)?),
                input_tokens: to_u64(row.get(5)?),
                cache_read_tokens: to_u64(row.get(6)?),
                cache_write_tokens: to_u64(row.get(7)?),
                output_tokens: to_u64(row.get(8)?),
                reasoning_tokens: to_u64(row.get(9)?),
                estimated_cost_pico: decode_i128(row, 10)?,
                reported_cost_pico: decode_i128(row, 11)?,
                reported_event_count: to_u64(row.get(12)?),
                effective_cost_pico: decode_i128(row, 13)?,
                priced_event_count: to_u64(row.get(14)?),
                unpriced_event_count: to_u64(row.get(15)?),
            })
        },
    )
    .optional()
}

const REBUILD_FLUSH_BUCKETS: usize = 512;

fn flush_buckets(
    conn: &Connection,
    buckets: &mut HashMap<BucketKey, StoredBucket>,
) -> rusqlite::Result<()> {
    for (key, acc) in buckets.drain() {
        if let Some(mut existing) = load_stored_bucket(conn, &key)? {
            existing.merge_from(&acc);
            upsert_bucket_row(conn, &key, &existing)?;
        } else {
            upsert_bucket_row(conn, &key, &acc)?;
        }
    }
    Ok(())
}

/// Rebuilds `rollup_resolved_keys` and `rollup_session_buckets` from scratch inside the caller's
/// write transaction with bounded Rust heap (flushing buckets in fixed-size chunks).
pub(super) fn rebuild_rollups(
    conn: &Connection,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<()> {
    if is_cancelled(cancel) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
            Some("usage ledger scan cancelled".to_owned()),
        ));
    }
    conn.execute_batch(
        "DELETE FROM rollup_session_buckets;
         DELETE FROM rollup_resolved_keys;",
    )?;

    let mut buckets: HashMap<BucketKey, StoredBucket> =
        HashMap::with_capacity(REBUILD_FLUSH_BUCKETS);
    let mut inner_err: Option<rusqlite::Error> = None;

    visit_deduped_cancellable(
        conn,
        None,
        &[],
        Grouping::ProviderAndKey,
        false,
        cancel,
        &mut |ev| {
            if inner_err.is_some() {
                return;
            }
            if is_cancelled(cancel) {
                inner_err = Some(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                    Some("usage ledger scan cancelled".to_owned()),
                ));
                return;
            }
            if ev.dedup_key.is_some()
                && let Err(err) = upsert_resolved_key(conn, ev)
            {
                inner_err = Some(err);
                return;
            }
            let key = (
                bucket_for_ts(ev.timestamp),
                ev.provider,
                ev.session_id.clone(),
                ev.model.clone(),
            );
            buckets.entry(key).or_default().add_event(ev, catalog);
            if buckets.len() >= REBUILD_FLUSH_BUCKETS
                && let Err(err) = flush_buckets(conn, &mut buckets)
            {
                inner_err = Some(err);
            }
        },
    )?;

    if let Some(err) = inner_err {
        return Err(err);
    }

    flush_buckets(conn, &mut buckets)?;

    meta_set(conn, META_ROLLUP_READY, "1")?;
    meta_set(conn, META_ROLLUP_PRICING_FP, &catalog.fingerprint())?;
    Ok(())
}

fn load_resolved_key(
    conn: &Connection,
    provider: UsageProvider,
    dedup_key: &str,
) -> rusqlite::Result<Option<UsageEvent>> {
    let mut stmt = conn.prepare_cached(
        "SELECT provider, model, session_id, dedup_key, ts_secs, ts_nanos,
                input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
                cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd, NULL
         FROM rollup_resolved_keys
         WHERE provider = ?1 AND dedup_key = ?2",
    )?;
    stmt.query_row(params![provider.as_str(), dedup_key], |row| {
        read_event(row, 0)
    })
    .optional()
}

fn resolve_key_from_events(
    conn: &Connection,
    provider: UsageProvider,
    dedup_key: &str,
) -> rusqlite::Result<Option<UsageEvent>> {
    let cols: String = EVENT_COLUMNS
        .split(',')
        .map(|c| format!("e.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {cols}
         FROM events e
         JOIN cursors c ON c.id = e.cursor_id
         WHERE e.dedup_key = ?1 AND e.provider = ?2
         ORDER BY c.active DESC, c.file_key, c.archived_ord, c.id, e.seq"
    ))?;
    let mut rows = stmt.query(params![dedup_key, provider.as_str()])?;
    let mut merged: Option<UsageEvent> = None;
    while let Some(row) = rows.next()? {
        let ev = read_event(row, 0)?;
        match merged.as_mut() {
            Some(existing) => existing.merge_duplicate(&ev),
            None => merged = Some(ev),
        }
    }
    // The resolved rows hold what is billed. The pin stays with the events, so it never makes two equal
    // rows look different.
    if let Some(event) = merged.as_mut() {
        event.credential_header_id = None;
    }
    Ok(merged)
}

fn recompute_single_bucket(
    conn: &Connection,
    key: &BucketKey,
    catalog: &PricingCatalog,
) -> rusqlite::Result<()> {
    let (bucket_30m, provider, session_id, model) = key;
    let mut acc = StoredBucket::default();

    // 1. Unkeyed events in this exact (bucket_30m, provider, session_id, model).
    if let Some((start, end)) = bucket_bounds_secs(*bucket_30m) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE ts_secs >= ?1 AND ts_secs < ?2
               AND provider = ?3 AND session_id = ?4 AND model = ?5
               AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query(params![start, end, provider.as_str(), session_id, model])?;
        while let Some(row) = rows.next()? {
            acc.add_event(&read_event(row, 0)?, catalog);
        }
    } else {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE ts_secs IS NULL
               AND provider = ?1 AND session_id = ?2 AND model = ?3
               AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query(params![provider.as_str(), session_id, model])?;
        while let Some(row) = rows.next()? {
            acc.add_event(&read_event(row, 0)?, catalog);
        }
    }

    // 2. Resolved keyed events in this exact (bucket_30m, provider, session_id, model).
    let mut stmt = conn.prepare_cached(
        "SELECT provider, model, session_id, dedup_key, ts_secs, ts_nanos,
                input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
                cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd, NULL
         FROM rollup_resolved_keys
         WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4",
    )?;
    let mut rows = stmt.query(params![bucket_30m, provider.as_str(), session_id, model])?;
    while let Some(row) = rows.next()? {
        acc.add_event(&read_event(row, 0)?, catalog);
    }

    upsert_bucket_row(conn, key, &acc)
}

/// Applies an O(delta) incremental update to `rollup_resolved_keys` and `rollup_session_buckets`
/// AFTER the corresponding rows in `events` and `cursors` have already been updated inside the
/// current write transaction.
pub(super) fn apply_cursor_delta(
    conn: &Connection,
    removed: &[UsageEvent],
    added: &[UsageEvent],
    rank_changed_keys: &[(UsageProvider, String)],
    catalog: &PricingCatalog,
) -> rusqlite::Result<()> {
    if removed.is_empty() && added.is_empty() && rank_changed_keys.is_empty() {
        return Ok(());
    }

    let mut touched_keys: BTreeSet<(UsageProvider, String)> = BTreeSet::new();
    let mut dirty_buckets: HashMap<BucketKey, StoredBucket> = HashMap::new();
    let mut recompute_buckets: HashSet<BucketKey> = HashSet::new();

    let bucket_key_for = |ev: &UsageEvent| -> BucketKey {
        (
            bucket_for_ts(ev.timestamp),
            ev.provider,
            ev.session_id.clone(),
            ev.model.clone(),
        )
    };

    let get_or_load =
        |dirty: &mut HashMap<BucketKey, StoredBucket>, key: &BucketKey| -> rusqlite::Result<()> {
            if !dirty.contains_key(key) {
                let loaded = load_stored_bucket(conn, key)?.unwrap_or_default();
                dirty.insert(key.clone(), loaded);
            }
            Ok(())
        };

    // 1. Unkeyed removals and additions.
    for ev in removed {
        if let Some(dk) = ev.dedup_key.as_deref() {
            touched_keys.insert((ev.provider, dk.to_owned()));
            continue;
        }
        let key = bucket_key_for(ev);
        get_or_load(&mut dirty_buckets, &key)?;
        let acc = dirty_buckets.get_mut(&key).expect("loaded");
        if acc.sub_event(ev, catalog) {
            recompute_buckets.insert(key);
        }
    }
    for ev in added {
        if let Some(dk) = ev.dedup_key.as_deref() {
            touched_keys.insert((ev.provider, dk.to_owned()));
            continue;
        }
        let key = bucket_key_for(ev);
        get_or_load(&mut dirty_buckets, &key)?;
        dirty_buckets
            .get_mut(&key)
            .expect("loaded")
            .add_event(ev, catalog);
    }

    for (provider, dk) in rank_changed_keys {
        touched_keys.insert((*provider, dk.clone()));
    }

    // 2. Re-resolve touched dedup keys against current `events` + `cursors` rank order.
    let mut del_key_stmt = conn.prepare_cached(
        "DELETE FROM rollup_resolved_keys WHERE provider = ?1 AND dedup_key = ?2",
    )?;
    for (provider, dk) in touched_keys {
        let old_resolved = load_resolved_key(conn, provider, &dk)?;
        let new_resolved = resolve_key_from_events(conn, provider, &dk)?;
        if old_resolved == new_resolved {
            continue;
        }
        if let Some(old_ev) = old_resolved {
            let key = bucket_key_for(&old_ev);
            get_or_load(&mut dirty_buckets, &key)?;
            let acc = dirty_buckets.get_mut(&key).expect("loaded");
            if acc.sub_event(&old_ev, catalog) {
                recompute_buckets.insert(key);
            }
            del_key_stmt.execute(params![provider.as_str(), dk])?;
        }
        if let Some(new_ev) = new_resolved {
            upsert_resolved_key(conn, &new_ev)?;
            let key = bucket_key_for(&new_ev);
            get_or_load(&mut dirty_buckets, &key)?;
            dirty_buckets
                .get_mut(&key)
                .expect("loaded")
                .add_event(&new_ev, catalog);
        }
    }
    drop(del_key_stmt);

    // 3. Flush dirty buckets that do NOT need recomputation; recompute the few that do.
    for (key, acc) in &dirty_buckets {
        if !recompute_buckets.contains(key) {
            upsert_bucket_row(conn, key, acc)?;
        }
    }
    for key in &recompute_buckets {
        recompute_single_bucket(conn, key, catalog)?;
    }
    Ok(())
}

/// Lists distinct `(provider, dedup_key)` pairs owned by `cursor_id` (used when a cursor's
/// placement/rank changes without changing its events).
pub(super) fn cursor_dedup_keys(
    conn: &Connection,
    cursor_id: i64,
) -> rusqlite::Result<Vec<(UsageProvider, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT provider, dedup_key FROM events
         WHERE cursor_id = ?1 AND dedup_key IS NOT NULL",
    )?;
    let rows = stmt.query_map([cursor_id], |row| {
        let provider_str: String = row.get(0)?;
        let key: String = row.get(1)?;
        let provider = provider_from_str(&provider_str).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                "invalid provider in events".into(),
            )
        })?;
        Ok((provider, key))
    })?;
    rows.collect()
}

fn read_rollup_row(row: &Row<'_>) -> rusqlite::Result<RollupBucketRow> {
    let provider_str: String = row.get(1)?;
    let provider = provider_from_str(&provider_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            "invalid provider in rollup_session_buckets".into(),
        )
    })?;
    let reported_count = to_u64(row.get(16)?);
    let reported_pico = decode_i128(row, 15)?;
    Ok(RollupBucketRow {
        bucket_30m: row.get(0)?,
        provider,
        session_id: row.get(2)?,
        model: row.get(3)?,
        first_seen: decode_ts(row.get(4)?, row.get(5)?, 4)?,
        last_seen: decode_ts(row.get(6)?, row.get(7)?, 6)?,
        event_count: to_u64(row.get(8)?),
        input_tokens: to_u64(row.get(9)?),
        cache_read_tokens: to_u64(row.get(10)?),
        cache_write_tokens: to_u64(row.get(11)?),
        output_tokens: to_u64(row.get(12)?),
        reasoning_tokens: to_u64(row.get(13)?),
        estimated_cost_pico: decode_i128(row, 14)?,
        reported_cost_pico: (reported_count > 0).then_some(reported_pico),
        effective_cost_pico: decode_i128(row, 17)?,
        priced_event_count: to_u64(row.get(18)?),
        unpriced_event_count: to_u64(row.get(19)?),
    })
}

fn spans_local_day<Tz: TimeZone>(row: &RollupBucketRow, tz: &Tz) -> bool {
    match (row.first_seen, row.last_seen) {
        (Some(a), Some(b)) => a.with_timezone(tz).date_naive() != b.with_timezone(tz).date_naive(),
        _ => false,
    }
}

fn straddles_cutoff(row: &RollupBucketRow, cutoff: DateTime<Utc>) -> bool {
    match (row.first_seen, row.last_seen) {
        (Some(first), Some(last)) => first < cutoff && last >= cutoff,
        _ => false,
    }
}

fn visit_exact_bucket_events(
    conn: &Connection,
    bucket_30m: i64,
    f: &mut dyn FnMut(&UsageEvent),
) -> rusqlite::Result<()> {
    if let Some((start, end)) = bucket_bounds_secs(bucket_30m) {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events
             WHERE ts_secs >= ?1 AND ts_secs < ?2 AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query(params![start, end])?;
        while let Some(row) = rows.next()? {
            f(&read_event(row, 0)?);
        }
    } else {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {EVENT_COLUMNS} FROM events WHERE ts_secs IS NULL AND dedup_key IS NULL"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            f(&read_event(row, 0)?);
        }
    }

    let mut stmt = conn.prepare_cached(
        "SELECT provider, model, session_id, dedup_key, ts_secs, ts_nanos,
                input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
                cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd, NULL
         FROM rollup_resolved_keys
         WHERE bucket_30m = ?1",
    )?;
    let mut rows = stmt.query([bucket_30m])?;
    while let Some(row) = rows.next()? {
        f(&read_event(row, 0)?);
    }
    Ok(())
}

/// Fast snapshot query backed by `rollup_session_buckets` (typically < 2ms even on 250k+ events).
/// Caller must ensure `is_rollup_valid(conn, catalog)` is true and `direct` contains no keyed
/// events (keyed direct events fall back to `visit_deduped`).
pub(super) fn query_snapshot_from_rollups<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &Tz,
    catalog: &PricingCatalog,
    direct: &[UsageEvent],
) -> rusqlite::Result<UsageLedgerSnapshot> {
    let mut acc = SnapshotAccumulator::new(now, today_start, tz, Some(catalog));
    let (today_cutoff, week_cutoff, month_cutoff, quarter_cutoff) = acc.cutoffs();

    let mut stmt = conn.prepare_cached(
        "SELECT bucket_30m, provider, session_id, model,
                first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_session_buckets
         ORDER BY bucket_30m",
    )?;

    let mut exact_buckets: Vec<i64> = Vec::new();
    let mut cur_bucket: Option<i64> = None;
    let mut cur_rows: Vec<RollupBucketRow> = Vec::new();
    let mut cur_needs_exact = false;

    let flush_bucket = |bucket_id: i64,
                        rows: &mut Vec<RollupBucketRow>,
                        needs_exact: bool,
                        exact_buckets: &mut Vec<i64>,
                        acc: &mut SnapshotAccumulator<'_, Tz>| {
        if needs_exact {
            exact_buckets.push(bucket_id);
            rows.clear();
            return;
        }
        for row in rows.drain(..) {
            acc.add_rollup_to_window(UsageWindow::All, &row);
            if let Some(first) = row.first_seen {
                if first >= today_cutoff {
                    acc.add_rollup_to_window(UsageWindow::Today, &row);
                }
                if first >= week_cutoff {
                    acc.add_rollup_to_window(UsageWindow::Week7d, &row);
                }
                if first >= month_cutoff {
                    acc.add_rollup_to_window(UsageWindow::Month30d, &row);
                }
                if first >= quarter_cutoff {
                    acc.add_rollup_to_window(UsageWindow::Quarter90d, &row);
                }
            }
        }
    };

    let mut rows = stmt.query([])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw)?;
        if cur_bucket != Some(row.bucket_30m) {
            if let Some(prev) = cur_bucket {
                flush_bucket(
                    prev,
                    &mut cur_rows,
                    cur_needs_exact,
                    &mut exact_buckets,
                    &mut acc,
                );
            }
            cur_bucket = Some(row.bucket_30m);
            cur_needs_exact = false;
        }
        if !cur_needs_exact {
            let needs_exact = spans_local_day(&row, acc.tz())
                || straddles_cutoff(&row, today_cutoff)
                || straddles_cutoff(&row, week_cutoff)
                || straddles_cutoff(&row, month_cutoff)
                || straddles_cutoff(&row, quarter_cutoff);
            if needs_exact {
                cur_needs_exact = true;
                cur_rows.clear();
            } else {
                cur_rows.push(row);
            }
        }
    }
    if let Some(prev) = cur_bucket {
        flush_bucket(
            prev,
            &mut cur_rows,
            cur_needs_exact,
            &mut exact_buckets,
            &mut acc,
        );
    }
    drop(rows);
    drop(stmt);

    for bucket_30m in exact_buckets {
        visit_exact_bucket_events(conn, bucket_30m, &mut |ev| acc.add(ev))?;
    }
    fold_frozen_into_snapshot(conn, &mut acc)?;
    for ev in direct {
        acc.add(ev);
    }
    Ok(acc.finish())
}

/// Fast single-window query backed by `rollup_session_buckets`.
pub(super) fn query_bucket_from_rollups<Tz: TimeZone>(
    conn: &Connection,
    window: UsageWindow,
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    tz: &Tz,
    catalog: &PricingCatalog,
    direct: &[UsageEvent],
) -> rusqlite::Result<UsageBucketReport> {
    let mut acc = WindowAccumulator::new(window, now, today_start, tz, Some(catalog));
    let cutoff: Option<DateTime<Utc>> = match window {
        UsageWindow::All => None,
        UsageWindow::Today => Some(today_start),
        UsageWindow::Week7d => Some(now - Duration::days(7)),
        UsageWindow::Month30d => Some(now - Duration::days(30)),
        UsageWindow::Quarter90d => Some(now - Duration::days(90)),
    };
    let min_bucket = cutoff.map_or(NO_TS_BUCKET, |c| bucket_for_ts(Some(c)));

    let mut stmt = conn.prepare_cached(
        "SELECT bucket_30m, provider, session_id, model,
                first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_session_buckets
         WHERE bucket_30m >= ?1
         ORDER BY bucket_30m",
    )?;

    let mut exact_buckets: Vec<i64> = Vec::new();
    let mut cur_bucket: Option<i64> = None;
    let mut cur_rows: Vec<RollupBucketRow> = Vec::new();
    let mut cur_needs_exact = false;

    let flush_bucket = |bucket_id: i64,
                        rows: &mut Vec<RollupBucketRow>,
                        needs_exact: bool,
                        exact_buckets: &mut Vec<i64>,
                        acc: &mut WindowAccumulator<'_, Tz>| {
        if needs_exact {
            exact_buckets.push(bucket_id);
            rows.clear();
            return;
        }
        for row in rows.drain(..) {
            let include = match cutoff {
                None => true,
                Some(c) => row.first_seen.is_some_and(|first| first >= c),
            };
            if include {
                acc.add_rollup(&row);
            }
        }
    };

    let mut rows = stmt.query([min_bucket])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw)?;
        if cur_bucket != Some(row.bucket_30m) {
            if let Some(prev) = cur_bucket {
                flush_bucket(
                    prev,
                    &mut cur_rows,
                    cur_needs_exact,
                    &mut exact_buckets,
                    &mut acc,
                );
            }
            cur_bucket = Some(row.bucket_30m);
            cur_needs_exact = false;
        }
        if !cur_needs_exact {
            let needs_exact = spans_local_day(&row, acc.tz())
                || cutoff.is_some_and(|c| straddles_cutoff(&row, c));
            if needs_exact {
                cur_needs_exact = true;
                cur_rows.clear();
            } else {
                cur_rows.push(row);
            }
        }
    }
    if let Some(prev) = cur_bucket {
        flush_bucket(
            prev,
            &mut cur_rows,
            cur_needs_exact,
            &mut exact_buckets,
            &mut acc,
        );
    }
    drop(rows);
    drop(stmt);

    for bucket_30m in exact_buckets {
        visit_exact_bucket_events(conn, bucket_30m, &mut |ev| acc.add(ev))?;
    }
    fold_frozen_into_bucket(conn, cutoff, &mut acc)?;
    for ev in direct {
        acc.add(ev);
    }
    Ok(acc.finish())
}

/// Folds durable `rollup_frozen_buckets` into a multi-window [`SnapshotAccumulator`] using exact
/// window cutoff checks (never invoking `visit_exact_bucket_events`, because frozen rows have no
/// underlying raw `events` rows).
pub(super) fn fold_frozen_into_snapshot<Tz: TimeZone>(
    conn: &Connection,
    acc: &mut SnapshotAccumulator<'_, Tz>,
) -> rusqlite::Result<()> {
    let (today_cutoff, week_cutoff, month_cutoff, quarter_cutoff) = acc.cutoffs();
    let mut stmt = conn.prepare_cached(
        "SELECT bucket_30m, provider, session_id, model,
                first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_frozen_buckets
         ORDER BY bucket_30m",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw)?;
        acc.add_rollup_to_window(UsageWindow::All, &row);
        if let Some(first) = row.first_seen {
            if first >= today_cutoff {
                acc.add_rollup_to_window(UsageWindow::Today, &row);
            }
            if first >= week_cutoff {
                acc.add_rollup_to_window(UsageWindow::Week7d, &row);
            }
            if first >= month_cutoff {
                acc.add_rollup_to_window(UsageWindow::Month30d, &row);
            }
            if first >= quarter_cutoff {
                acc.add_rollup_to_window(UsageWindow::Quarter90d, &row);
            }
        }
    }
    Ok(())
}

/// Folds durable `rollup_frozen_buckets` matching `cutoff` into a single-window [`WindowAccumulator`].
pub(super) fn fold_frozen_into_bucket<Tz: TimeZone>(
    conn: &Connection,
    cutoff: Option<DateTime<Utc>>,
    acc: &mut WindowAccumulator<'_, Tz>,
) -> rusqlite::Result<()> {
    visit_frozen_buckets_for_window(conn, cutoff, &mut |row| acc.add_rollup(row))
}

/// Visits every `rollup_frozen_buckets` row included in a window with `cutoff` (`None` = `All`).
pub(super) fn visit_frozen_buckets_for_window(
    conn: &Connection,
    cutoff: Option<DateTime<Utc>>,
    f: &mut dyn FnMut(&RollupBucketRow),
) -> rusqlite::Result<()> {
    let min_bucket = cutoff.map_or(NO_TS_BUCKET, |c| bucket_for_ts(Some(c)));
    let mut stmt = conn.prepare_cached(
        "SELECT bucket_30m, provider, session_id, model,
                first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_frozen_buckets
         WHERE bucket_30m >= ?1
         ORDER BY bucket_30m",
    )?;
    let mut rows = stmt.query([min_bucket])?;
    while let Some(raw) = rows.next()? {
        let row = read_rollup_row(raw)?;
        let include = match cutoff {
            None => true,
            Some(c) => row.first_seen.is_some_and(|first| first >= c),
        };
        if include {
            f(&row);
        }
    }
    Ok(())
}

fn load_frozen_bucket(
    conn: &Connection,
    key: &BucketKey,
) -> rusqlite::Result<Option<StoredBucket>> {
    let (bucket_30m, provider, session_id, model) = key;
    let mut stmt = conn.prepare_cached(
        "SELECT first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
                event_count, input_tokens, cache_read_tokens, cache_write_tokens,
                output_tokens, reasoning_tokens,
                estimated_cost_pico, reported_cost_pico, reported_event_count,
                effective_cost_pico, priced_event_count, unpriced_event_count
         FROM rollup_frozen_buckets
         WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4",
    )?;
    stmt.query_row(
        params![bucket_30m, provider.as_str(), session_id, model],
        |row| {
            Ok(StoredBucket {
                first_seen: decode_ts(row.get(0)?, row.get(1)?, 0)?,
                last_seen: decode_ts(row.get(2)?, row.get(3)?, 2)?,
                event_count: to_u64(row.get(4)?),
                input_tokens: to_u64(row.get(5)?),
                cache_read_tokens: to_u64(row.get(6)?),
                cache_write_tokens: to_u64(row.get(7)?),
                output_tokens: to_u64(row.get(8)?),
                reasoning_tokens: to_u64(row.get(9)?),
                estimated_cost_pico: decode_i128(row, 10)?,
                reported_cost_pico: decode_i128(row, 11)?,
                reported_event_count: to_u64(row.get(12)?),
                effective_cost_pico: decode_i128(row, 13)?,
                priced_event_count: to_u64(row.get(14)?),
                unpriced_event_count: to_u64(row.get(15)?),
            })
        },
    )
    .optional()
}

fn upsert_frozen_bucket_row(
    conn: &Connection,
    key: &BucketKey,
    acc: &StoredBucket,
) -> rusqlite::Result<()> {
    let (bucket_30m, provider, session_id, model) = key;
    if acc.event_count == 0 {
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO rollup_frozen_buckets (
             bucket_30m, provider, session_id, model,
             first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos,
             event_count, input_tokens, cache_read_tokens, cache_write_tokens,
             output_tokens, reasoning_tokens,
             estimated_cost_pico, reported_cost_pico, reported_event_count,
             effective_cost_pico, priced_event_count, unpriced_event_count
         ) VALUES (
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
             ?15, ?16, ?17, ?18, ?19, ?20
         )
         ON CONFLICT(bucket_30m, provider, session_id, model) DO UPDATE SET
             first_seen_secs = excluded.first_seen_secs,
             first_seen_nanos = excluded.first_seen_nanos,
             last_seen_secs = excluded.last_seen_secs,
             last_seen_nanos = excluded.last_seen_nanos,
             event_count = excluded.event_count,
             input_tokens = excluded.input_tokens,
             cache_read_tokens = excluded.cache_read_tokens,
             cache_write_tokens = excluded.cache_write_tokens,
             output_tokens = excluded.output_tokens,
             reasoning_tokens = excluded.reasoning_tokens,
             estimated_cost_pico = excluded.estimated_cost_pico,
             reported_cost_pico = excluded.reported_cost_pico,
             reported_event_count = excluded.reported_event_count,
             effective_cost_pico = excluded.effective_cost_pico,
             priced_event_count = excluded.priced_event_count,
             unpriced_event_count = excluded.unpriced_event_count",
    )?
    .execute(params![
        bucket_30m,
        provider.as_str(),
        session_id,
        model,
        acc.first_seen.map(|ts| ts.timestamp()),
        acc.first_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        acc.last_seen.map(|ts| ts.timestamp()),
        acc.last_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        to_i64(acc.event_count),
        to_i64(acc.input_tokens),
        to_i64(acc.cache_read_tokens),
        to_i64(acc.cache_write_tokens),
        to_i64(acc.output_tokens),
        to_i64(acc.reasoning_tokens),
        encode_i128(acc.estimated_cost_pico).as_slice(),
        encode_i128(acc.reported_cost_pico).as_slice(),
        to_i64(acc.reported_event_count),
        encode_i128(acc.effective_cost_pico).as_slice(),
        to_i64(acc.priced_event_count),
        to_i64(acc.unpriced_event_count),
    ])?;
    Ok(())
}

/// Result of one bounded `>retention_days` raw-event collapse pass.
#[derive(Debug, Default)]
pub(super) struct PruneOutcome {
    pub(super) deleted_raw_events: usize,
    pub(super) deleted_resolved_keys: usize,
    /// Per cursor id whose events were pruned: `(remaining_stored_events, safe_pruned_before_secs)`.
    pub(super) touched_cursors: HashMap<i64, (u64, Option<i64>)>,
}

fn flush_frozen_delta(
    conn: &Connection,
    frozen_delta: &mut HashMap<BucketKey, StoredBucket>,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<()> {
    for (idx, (key, delta)) in frozen_delta.drain().enumerate() {
        if (idx & 63) == 0 && is_cancelled(cancel) {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                Some("usage ledger scan cancelled".to_owned()),
            ));
        }
        let mut combined = load_frozen_bucket(conn, &key)?.unwrap_or_default();
        combined.merge_from(&delta);
        upsert_frozen_bucket_row(conn, &key, &combined)?;
        recompute_single_bucket(conn, &key, catalog)?;
    }
    Ok(())
}

/// Collapses eligible raw events older than `retention_days` (plus a 1-hour bucket safety margin
/// so active `Quarter90d` boundary buckets are never touched) from `events` and
/// `rollup_resolved_keys` into durable `rollup_frozen_buckets`, preserving exact totals, session
/// counts, and idempotency.
///
/// Processes rows in fixed [`PRUNE_CHUNK_ROWS`] chunks so Rust heap stays O(1) even when pruning
/// tens of thousands of historical events.
///
/// Must run inside the caller's write transaction while `is_rollup_valid(conn, catalog)` is true.
/// Excludes `active = -1` (persisted direct events) and active whole-file/SQLite cursors
/// (`gemini`, `opencode`, `antigravity`, `cursor`) whose scanners re-parse the entire file on edit.
pub(super) fn prune_old_raw_events(
    conn: &Connection,
    now: DateTime<Utc>,
    retention_days: u32,
    cooldown_secs: i64,
    batch_limit: usize,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<PruneOutcome> {
    if is_cancelled(cancel) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
            Some("usage ledger scan cancelled".to_owned()),
        ));
    }
    let now_secs = now.timestamp();
    if cooldown_secs > 0
        && let Some(last) =
            meta_get(conn, META_ROLLUP_LAST_PRUNED_AT)?.and_then(|v| v.parse::<i64>().ok())
        && now_secs.saturating_sub(last) < cooldown_secs
    {
        return Ok(PruneOutcome::default());
    }

    let cutoff_bucket = bucket_for_ts(Some(now - Duration::days(i64::from(retention_days)))) - 2;
    let cutoff_secs = cutoff_bucket.saturating_mul(BUCKET_SECS);
    let batch_limit = batch_limit.max(1);

    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS prune_eligible_cursors (id INTEGER PRIMARY KEY);
         DELETE FROM temp.prune_eligible_cursors;
         INSERT INTO temp.prune_eligible_cursors (id)
         SELECT id FROM cursors
         WHERE active = 0
            OR (active = 1 AND json_extract(state, '$.provider') IN (
                'codex', 'claude', 'grok', 'pi', 'omo', 'other'
            ));",
    )?;

    let mut frozen_delta: HashMap<BucketKey, StoredBucket> =
        HashMap::with_capacity(PRUNE_CHUNK_ROWS);
    let mut touched_cursor_max_ts: HashMap<i64, i64> = HashMap::new();
    let mut deleted_raw_events = 0usize;
    let mut deleted_resolved_keys = 0usize;
    let mut hit_batch_limit = false;

    let bucket_key_for = |ev: &UsageEvent| -> BucketKey {
        (
            bucket_for_ts(ev.timestamp),
            ev.provider,
            ev.session_id.clone(),
            ev.model.clone(),
        )
    };

    // 1. Prune eligible unkeyed raw events in bounded O(1)-heap chunks (oldest-first, SQL-filtered before LIMIT).
    let unkeyed_sql = {
        let cols: String = EVENT_COLUMNS
            .split(',')
            .map(|c| format!("e.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "SELECT e.cursor_id, e.seq, {cols}
             FROM events e
             JOIN temp.prune_eligible_cursors c ON c.id = e.cursor_id
             WHERE e.ts_secs IS NOT NULL AND e.ts_secs < ?1 AND e.dedup_key IS NULL
             ORDER BY e.ts_secs ASC, e.cursor_id ASC, e.seq ASC
             LIMIT ?2"
        )
    };
    while deleted_raw_events < batch_limit {
        let chunk_cap = (batch_limit - deleted_raw_events).min(PRUNE_CHUNK_ROWS);
        let chunk_i64 = i64::try_from(chunk_cap).unwrap_or(i64::MAX);
        let unkeyed_chunk: Vec<(i64, i64, UsageEvent)> = {
            let mut stmt = conn.prepare_cached(&unkeyed_sql)?;
            let mut rows = stmt.query(params![cutoff_secs, chunk_i64])?;
            let mut out = Vec::with_capacity(chunk_cap);
            while let Some(row) = rows.next()? {
                if (out.len() & 127) == 0 && is_cancelled(cancel) {
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                        Some("usage ledger scan cancelled".to_owned()),
                    ));
                }
                out.push((row.get(0)?, row.get(1)?, read_event(row, 2)?));
            }
            out
        };
        if unkeyed_chunk.is_empty() {
            break;
        }
        {
            let mut del_ev =
                conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1 AND seq = ?2")?;
            for (cursor_id, seq, ev) in unkeyed_chunk {
                if (deleted_raw_events & 127) == 0 && is_cancelled(cancel) {
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                        Some("usage ledger scan cancelled".to_owned()),
                    ));
                }
                if let Some(ts) = ev.timestamp {
                    let ts_s = ts.timestamp();
                    touched_cursor_max_ts
                        .entry(cursor_id)
                        .and_modify(|m| *m = (*m).max(ts_s))
                        .or_insert(ts_s);
                }
                frozen_delta
                    .entry(bucket_key_for(&ev))
                    .or_default()
                    .add_event(&ev, catalog);
                del_ev.execute(params![cursor_id, seq])?;
                deleted_raw_events += 1;
            }
        }
        flush_frozen_delta(conn, &mut frozen_delta, catalog, cancel)?;
    }
    if deleted_raw_events >= batch_limit {
        hit_batch_limit = true;
    }

    // 2. Prune eligible keyed groups in bounded O(1)-heap chunks whose resolved bucket AND every
    //    raw occurrence in `events` are strictly older than cutoff and belong to eligible cursors.
    while !hit_batch_limit && deleted_raw_events < batch_limit {
        let chunk_cap = (batch_limit - deleted_raw_events).min(PRUNE_CHUNK_ROWS);
        let chunk_i64 = i64::try_from(chunk_cap).unwrap_or(i64::MAX);
        let keyed_chunk: Vec<UsageEvent> = {
            let mut stmt = conn.prepare_cached(
                "SELECT rk.provider, rk.model, rk.session_id, rk.dedup_key, rk.ts_secs, rk.ts_nanos,
                        rk.input_tokens, rk.cache_read_tokens, rk.cache_write_tokens,
                        rk.cache_write_5m_tokens, rk.cache_write_1h_tokens, rk.output_tokens,
                        rk.reasoning_tokens, rk.reported_cost_usd, NULL
                 FROM rollup_resolved_keys rk
                 WHERE rk.bucket_30m != ?1 AND rk.bucket_30m < ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM events e
                       WHERE e.dedup_key = rk.dedup_key
                         AND e.provider = rk.provider
                         AND (
                             e.ts_secs IS NULL
                             OR e.ts_secs >= ?3
                             OR e.cursor_id NOT IN (SELECT id FROM temp.prune_eligible_cursors)
                         )
                   )
                 ORDER BY rk.bucket_30m ASC
                 LIMIT ?4",
            )?;
            let mut rows =
                stmt.query(params![NO_TS_BUCKET, cutoff_bucket, cutoff_secs, chunk_i64])?;
            let mut out = Vec::with_capacity(chunk_cap);
            while let Some(row) = rows.next()? {
                if (out.len() & 127) == 0 && is_cancelled(cancel) {
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                        Some("usage ledger scan cancelled".to_owned()),
                    ));
                }
                out.push(read_event(row, 0)?);
            }
            out
        };
        if keyed_chunk.is_empty() {
            break;
        }
        {
            let mut raw_occ_stmt = conn.prepare_cached(
                "SELECT cursor_id, ts_secs FROM events WHERE dedup_key = ?1 AND provider = ?2",
            )?;
            let mut del_raw_stmt =
                conn.prepare_cached("DELETE FROM events WHERE dedup_key = ?1 AND provider = ?2")?;
            let mut del_key_stmt = conn.prepare_cached(
                "DELETE FROM rollup_resolved_keys WHERE provider = ?1 AND dedup_key = ?2",
            )?;
            for ev in keyed_chunk {
                if (deleted_resolved_keys & 127) == 0 && is_cancelled(cancel) {
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                        Some("usage ledger scan cancelled".to_owned()),
                    ));
                }
                let Some(dk) = ev.dedup_key.as_deref() else {
                    continue;
                };
                {
                    let mut occ_rows = raw_occ_stmt.query(params![dk, ev.provider.as_str()])?;
                    while let Some(row) = occ_rows.next()? {
                        let cid: i64 = row.get(0)?;
                        let ts_s: Option<i64> = row.get(1)?;
                        if let Some(ts_s) = ts_s {
                            touched_cursor_max_ts
                                .entry(cid)
                                .and_modify(|m| *m = (*m).max(ts_s))
                                .or_insert(ts_s);
                        }
                    }
                }
                let raw_del = del_raw_stmt.execute(params![dk, ev.provider.as_str()])?;
                del_key_stmt.execute(params![ev.provider.as_str(), dk])?;
                frozen_delta
                    .entry(bucket_key_for(&ev))
                    .or_default()
                    .add_event(&ev, catalog);
                deleted_raw_events += raw_del;
                deleted_resolved_keys += 1;
                if deleted_raw_events >= batch_limit {
                    hit_batch_limit = true;
                    break;
                }
            }
        }
        flush_frozen_delta(conn, &mut frozen_delta, catalog, cancel)?;
    }

    // 3. Compute safe `pruned_before_secs` watermarks and updated stored_events counts per cursor.
    let mut touched_cursors = HashMap::with_capacity(touched_cursor_max_ts.len());
    {
        let mut cursor_stat_stmt = conn.prepare_cached(
            "SELECT COUNT(*), MIN(CASE WHEN ts_secs IS NOT NULL AND ts_secs < ?2 THEN ts_secs END)
             FROM events WHERE cursor_id = ?1",
        )?;
        for (cid, max_deleted_ts) in touched_cursor_max_ts {
            let (remaining, min_rem_old): (i64, Option<i64>) = cursor_stat_stmt
                .query_row(params![cid, cutoff_secs], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            let safe_watermark = match min_rem_old {
                None => Some(cutoff_secs),
                Some(min_rem) if min_rem > max_deleted_ts => Some(min_rem),
                Some(_) => None,
            };
            touched_cursors.insert(cid, (u64::try_from(remaining).unwrap_or(0), safe_watermark));
        }
    }

    conn.execute("DELETE FROM temp.prune_eligible_cursors", [])?;

    if !hit_batch_limit {
        meta_set(conn, META_ROLLUP_LAST_PRUNED_AT, &now_secs.to_string())?;
    }

    Ok(PruneOutcome {
        deleted_raw_events,
        deleted_resolved_keys,
        touched_cursors,
    })
}
