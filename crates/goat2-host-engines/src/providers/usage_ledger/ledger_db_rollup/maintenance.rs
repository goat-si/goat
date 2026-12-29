//! Full rebuild and O(delta) incremental maintenance of live materialized rollup tables.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use rusqlite::{Connection, OptionalExtension, params};

use super::bucket::{
    BucketKey, BucketTable, SELECT_RESOLVED_KEY_BY_PROVIDER_AND_KEY,
    SELECT_RESOLVED_KEYS_BY_BUCKET_KEY, StoredBucket, load_bucket, upsert_bucket_row,
    upsert_resolved_key,
};
use super::{META_ROLLUP_PRICING_FP, META_ROLLUP_READY, bucket_bounds_secs, bucket_key_for};
use crate::providers::usage_ledger::ledger_db::meta_set;
use crate::providers::usage_ledger::ledger_db_query::{
    EVENT_COLUMNS, Grouping, cancelled_sql_error, qualified_event_columns, read_event,
    visit_deduped_cancellable,
};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::scanner::is_cancelled;
use crate::providers::usage_ledger::types::{UsageEvent, UsageProvider};

const REBUILD_FLUSH_BUCKETS: usize = 512;

fn flush_buckets(
    conn: &Connection,
    buckets: &mut HashMap<BucketKey, StoredBucket>,
) -> rusqlite::Result<()> {
    for (key, acc) in buckets.drain() {
        if let Some(mut existing) = load_bucket(conn, BucketTable::Live, &key)? {
            existing.merge_from(&acc);
            upsert_bucket_row(conn, BucketTable::Live, &key, &existing)?;
        } else {
            upsert_bucket_row(conn, BucketTable::Live, &key, &acc)?;
        }
    }
    Ok(())
}

/// Rebuilds `rollup_resolved_keys` and `rollup_session_buckets` from scratch inside the caller's
/// write transaction with bounded Rust heap (flushing buckets in fixed-size chunks).
pub(in crate::providers::usage_ledger) fn rebuild_rollups(
    conn: &Connection,
    catalog: &PricingCatalog,
    cancel: &AtomicBool,
) -> rusqlite::Result<()> {
    if is_cancelled(cancel) {
        return Err(cancelled_sql_error());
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
                inner_err = Some(cancelled_sql_error());
                return;
            }
            if ev.dedup_key.is_some()
                && let Err(err) = upsert_resolved_key(conn, ev)
            {
                inner_err = Some(err);
                return;
            }
            buckets
                .entry(bucket_key_for(ev))
                .or_default()
                .add_event(ev, catalog);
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
    let mut stmt = conn.prepare_cached(SELECT_RESOLVED_KEY_BY_PROVIDER_AND_KEY)?;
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
    let cols = qualified_event_columns("e");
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

pub(super) fn recompute_single_bucket(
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
    let mut stmt = conn.prepare_cached(SELECT_RESOLVED_KEYS_BY_BUCKET_KEY)?;
    let mut rows = stmt.query(params![bucket_30m, provider.as_str(), session_id, model])?;
    while let Some(row) = rows.next()? {
        acc.add_event(&read_event(row, 0)?, catalog);
    }

    upsert_bucket_row(conn, BucketTable::Live, key, &acc)
}

fn dirty_bucket_mut<'a>(
    conn: &Connection,
    dirty: &'a mut HashMap<BucketKey, StoredBucket>,
    key: BucketKey,
) -> rusqlite::Result<&'a mut StoredBucket> {
    match dirty.entry(key) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(entry) => {
            let loaded = load_bucket(conn, BucketTable::Live, entry.key())?.unwrap_or_default();
            Ok(entry.insert(loaded))
        }
    }
}

/// Applies an O(delta) incremental update to `rollup_resolved_keys` and `rollup_session_buckets`
/// AFTER the corresponding rows in `events` and `cursors` have already been updated inside the
/// current write transaction.
pub(in crate::providers::usage_ledger) fn apply_cursor_delta(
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

    // 1. Unkeyed removals and additions.
    for ev in removed {
        if let Some(dk) = ev.dedup_key.as_deref() {
            touched_keys.insert((ev.provider, dk.to_owned()));
            continue;
        }
        if dirty_bucket_mut(conn, &mut dirty_buckets, bucket_key_for(ev))?.sub_event(ev, catalog) {
            recompute_buckets.insert(bucket_key_for(ev));
        }
    }
    for ev in added {
        if let Some(dk) = ev.dedup_key.as_deref() {
            touched_keys.insert((ev.provider, dk.to_owned()));
            continue;
        }
        dirty_bucket_mut(conn, &mut dirty_buckets, bucket_key_for(ev))?.add_event(ev, catalog);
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
            if dirty_bucket_mut(conn, &mut dirty_buckets, bucket_key_for(&old_ev))?
                .sub_event(&old_ev, catalog)
            {
                recompute_buckets.insert(bucket_key_for(&old_ev));
            }
            del_key_stmt.execute(params![provider.as_str(), dk])?;
        }
        if let Some(new_ev) = new_resolved {
            upsert_resolved_key(conn, &new_ev)?;
            dirty_bucket_mut(conn, &mut dirty_buckets, bucket_key_for(&new_ev))?
                .add_event(&new_ev, catalog);
        }
    }
    drop(del_key_stmt);

    // 3. Flush dirty buckets that do NOT need recomputation; recompute the few that do.
    for (key, acc) in &dirty_buckets {
        if !recompute_buckets.contains(key) {
            upsert_bucket_row(conn, BucketTable::Live, key, acc)?;
        }
    }
    for key in &recompute_buckets {
        recompute_single_bucket(conn, key, catalog)?;
    }
    Ok(())
}

/// Lists distinct `(provider, dedup_key)` pairs owned by `cursor_id` (used when a cursor's
/// placement/rank changes without changing its events).
pub(in crate::providers::usage_ledger) fn cursor_dedup_keys(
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
        let provider = UsageProvider::from_stored(&provider_str).ok_or_else(|| {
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
