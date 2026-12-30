//! Bounded retention pruning that collapses `>90d` raw events into durable `rollup_frozen_buckets`.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, params};

use super::bucket::{BucketKey, BucketTable, StoredBucket, load_bucket, upsert_bucket_row};
use super::maintenance::recompute_single_bucket;
use super::{BUCKET_SECS, META_ROLLUP_LAST_PRUNED_AT, NO_TS_BUCKET, bucket_for_ts, bucket_key_for};
use crate::providers::usage_ledger::ledger_db::{meta_get, meta_set};
use crate::providers::usage_ledger::ledger_db_query::{
    cancelled_sql_error, qualified_event_columns, read_event,
};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::scanner::is_cancelled;
use crate::providers::usage_ledger::types::UsageEvent;

/// Minimum interval between completed `>90d` prune passes (6 hours).
pub(in crate::providers::usage_ledger) const PRUNE_COOLDOWN_SECS: i64 = 6 * 60 * 60;
/// Maximum raw event rows deleted per scan transaction so initial backlogs drain smoothly.
pub(in crate::providers::usage_ledger) const PRUNE_BATCH_EVENTS: usize = 50_000;
/// Maximum rows held in Rust heap per inner chunk during pruning (keeps peak heap O(1)).
const PRUNE_CHUNK_ROWS: usize = 512;

/// Result of one bounded `>retention_days` raw-event collapse pass.
#[derive(Debug, Default)]
pub(in crate::providers::usage_ledger) struct PruneOutcome {
    pub(in crate::providers::usage_ledger) deleted_raw_events: usize,
    pub(in crate::providers::usage_ledger) deleted_resolved_keys: usize,
    /// Per cursor id whose events were pruned: `(remaining_stored_events, safe_pruned_before_secs)`.
    pub(in crate::providers::usage_ledger) touched_cursors: HashMap<i64, (u64, Option<i64>)>,
}

fn flush_frozen_delta(
    conn: &Connection,
    frozen_delta: &mut HashMap<BucketKey, StoredBucket>,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<()> {
    for (idx, (key, delta)) in frozen_delta.drain().enumerate() {
        if (idx & 63) == 0 && is_cancelled(cancel) {
            return Err(cancelled_sql_error());
        }
        let mut combined = load_bucket(conn, BucketTable::Frozen, &key)?.unwrap_or_default();
        combined.merge_from(&delta);
        upsert_bucket_row(conn, BucketTable::Frozen, &key, &combined)?;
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
pub(in crate::providers::usage_ledger) fn prune_old_raw_events(
    conn: &Connection,
    now: DateTime<Utc>,
    retention_days: u32,
    cooldown_secs: i64,
    batch_limit: usize,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<PruneOutcome> {
    if is_cancelled(cancel) {
        return Err(cancelled_sql_error());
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

    // 1. Prune eligible unkeyed raw events in bounded O(1)-heap chunks (oldest-first, SQL-filtered before LIMIT).
    let unkeyed_sql = {
        let cols = qualified_event_columns("e");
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
                    return Err(cancelled_sql_error());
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
                    return Err(cancelled_sql_error());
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
                    return Err(cancelled_sql_error());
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
                    return Err(cancelled_sql_error());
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
