//! Low-level SQLite queries, schema migrations, eviction, and tombstone helpers for [`super::RemoteCardCache`].

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    CacheError, MAX_TOMBSTONES_PER_MACHINE, RemoteCardCache, Result, SCHEMA_VERSION,
    SavedRemoteCursor,
};
use crate::contract::{ThreadCard, ThreadId, ThreadStatus};

pub(super) fn ensure_additive_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_cache_meta (
             key TEXT PRIMARY KEY NOT NULL,
             value TEXT NOT NULL
         ) WITHOUT ROWID;",
    )?;
    let has_tier: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('remote_cards') WHERE name = 'eviction_tier')",
        [],
        |row| row.get(0),
    )?;
    if !has_tier {
        conn.execute_batch(
            "ALTER TABLE remote_cards ADD COLUMN eviction_tier INTEGER NOT NULL DEFAULT 0;
             UPDATE remote_cards SET eviction_tier = CASE
                 WHEN status = 'needs_you'
                   OR json_extract(card_json, '$.needsYou') IS NOT NULL
                   OR coalesce(json_extract(card_json, '$.openAsks'), 0) > 0
                   OR coalesce(json_extract(card_json, '$.openResends'), 0) > 0
                 THEN 2
                 WHEN status NOT IN ('idle', 'failed')
                   OR json_extract(card_json, '$.activeRunId') IS NOT NULL
                 THEN 1
                 ELSE 0
             END;",
        )?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_remote_cards_evict
         ON remote_cards(node_id, pinned, eviction_tier, updated_at_ms ASC, thread_id DESC);",
    )?;
    Ok(())
}

pub(super) fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT value FROM remote_cache_meta WHERE key = ?1",
        [key],
        |row| row.get(0),
    )
    .optional()
}

pub(super) fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO remote_cache_meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value
         WHERE remote_cache_meta.value IS NOT excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub(super) fn eviction_tier(card: &ThreadCard) -> i64 {
    if card.status == ThreadStatus::NeedsYou
        || card.needs_you.is_some()
        || card.open_asks > 0
        || card.open_resends.unwrap_or(0) > 0
    {
        2
    } else if !matches!(card.status, ThreadStatus::Idle | ThreadStatus::Failed)
        || card.active_run_id.is_some()
    {
        1
    } else {
        0
    }
}

pub(super) fn finish_peer(
    conn: &Connection,
    node_id: &str,
    name: &str,
    max_cards: usize,
) -> Result<()> {
    if conn.execute(
        "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
        params![node_id, name],
    )? == 0
    {
        return Err(CacheError::UnknownMachine);
    }
    evict_cards(
        conn,
        node_id,
        max_cards,
        max_cards.saturating_add(RemoteCardCache::MAX_PROTECTED_OVERFLOW),
    )?;
    Ok(())
}

pub(super) fn evict_cards(
    conn: &Connection,
    node_id: &str,
    max_cards: usize,
    max_protected: usize,
) -> Result<usize> {
    let max_cards_i64 = i64::try_from(max_cards)?;
    let max_protected_i64 = i64::try_from(max_protected.max(max_cards))?;
    let total: i64 = conn.query_row(
        "SELECT count(*) FROM remote_cards WHERE node_id = ?1",
        [node_id],
        |row| row.get(0),
    )?;
    if total <= max_cards_i64 {
        return Ok(0);
    }
    let quiet_excess = total - max_cards_i64;
    let mut evicted = conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id IN (
            SELECT thread_id FROM remote_cards INDEXED BY idx_remote_cards_evict
            WHERE node_id = ?1 AND pinned = 0 AND eviction_tier = 0
            ORDER BY updated_at_ms ASC, thread_id DESC
            LIMIT ?2
         )",
        params![node_id, quiet_excess],
    )?;
    // Hard ceiling on non-pinned protected rows: evict non-inbox active cards first, then
    // oldest inbox cards only if still above `max_protected`.
    if total.saturating_sub(evicted as i64) > max_protected_i64 {
        let non_pinned: i64 = conn.query_row(
            "SELECT count(*) FROM remote_cards WHERE node_id = ?1 AND pinned = 0",
            [node_id],
            |row| row.get(0),
        )?;
        if non_pinned > max_protected_i64 {
            let protected_excess = non_pinned - max_protected_i64;
            evicted += conn.execute(
                "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id IN (
                    SELECT thread_id FROM remote_cards INDEXED BY idx_remote_cards_evict
                    WHERE node_id = ?1 AND pinned = 0
                    ORDER BY eviction_tier ASC, updated_at_ms ASC, thread_id DESC
                    LIMIT ?2
                 )",
                params![node_id, protected_excess],
            )?;
        }
    }
    if evicted > 0 {
        let prev: Option<String> = conn
            .query_row(
                "SELECT counts_json FROM remote_machines WHERE node_id = ?1",
                [node_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let next_omitted = parse_omitted_count(prev.as_deref()).saturating_add(evicted as u64);
        let encoded = format!("{{\"omitted\":{next_omitted}}}");
        conn.execute(
            "UPDATE remote_machines SET counts_json = ?2 WHERE node_id = ?1",
            params![node_id, encoded],
        )?;
    }
    bump_revision(conn, node_id, evicted != 0)?;
    Ok(evicted)
}

pub(super) fn schema_version(conn: &Connection) -> Result<i64> {
    let version = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match version {
        0 | SCHEMA_VERSION => Ok(version),
        other => Err(CacheError::SchemaVersion(other)),
    }
}

pub(super) fn now_ms() -> i64 {
    // A real clock timestamp in milliseconds fits within SQLite's signed INTEGER range.
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub(super) fn read_seq(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let seq = row.get::<_, i64>(column)?;
    u64::try_from(seq).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, seq))
}

pub(super) fn parse_omitted_count(counts_json: Option<&str>) -> u64 {
    let Some(raw) = counts_json else {
        return 0;
    };
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|v| v.get("omitted").and_then(|n| n.as_u64()))
        .unwrap_or(0)
}

pub(super) fn load_cursor(conn: &Connection, node_id: &str) -> Result<Option<SavedRemoteCursor>> {
    Ok(conn
        .query_row(
            "SELECT generation, remote_epoch, remote_seq, local_seq, last_synced_at_ms,
                detached, detached_at_ms, counts_json FROM remote_machines WHERE node_id = ?1",
            [node_id],
            |row| {
                let counts_json: Option<String> = row.get(7)?;
                Ok(SavedRemoteCursor {
                    generation: row.get(0)?,
                    remote_epoch: row.get(1)?,
                    remote_seq: read_seq(row, 2)?,
                    local_seq: read_seq(row, 3)?,
                    last_synced_at_ms: row.get(4)?,
                    detached: row.get(5)?,
                    detached_at_ms: row.get(6)?,
                    omitted_count: parse_omitted_count(counts_json.as_deref()),
                })
            },
        )
        .optional()?)
}

pub(super) fn save_cursor(
    conn: &Connection,
    node_id: &str,
    generation: Option<&str>,
    epoch: &str,
    seq: u64,
    at_ms: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO remote_machines(node_id, generation, remote_epoch, remote_seq, last_synced_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(node_id) DO UPDATE SET
             generation = coalesce(excluded.generation, remote_machines.generation),
             remote_epoch = excluded.remote_epoch, remote_seq = excluded.remote_seq,
             last_synced_at_ms = excluded.last_synced_at_ms, detached = 0, detached_at_ms = NULL
         WHERE remote_machines.generation IS NOT coalesce(excluded.generation, remote_machines.generation)
            OR remote_machines.remote_epoch IS NOT excluded.remote_epoch
            OR remote_machines.remote_seq IS NOT excluded.remote_seq
            OR remote_machines.last_synced_at_ms IS NOT excluded.last_synced_at_ms
            OR remote_machines.detached IS NOT 0
            OR remote_machines.detached_at_ms IS NOT NULL",
        params![node_id, generation, epoch, i64::try_from(seq)?, at_ms],
    )?;
    Ok(())
}

pub(super) fn update_name(conn: &Connection, node_id: &str, cards: &[ThreadCard]) -> Result<()> {
    if let Some(machine) = cards
        .iter()
        .filter_map(|card| card.machine.as_ref())
        .find(|machine| machine.node_id == node_id)
    {
        conn.execute(
            "UPDATE remote_machines SET name = ?2 WHERE node_id = ?1",
            params![node_id, machine.name],
        )?;
    }
    Ok(())
}

pub(super) fn bump_revision(conn: &Connection, node_id: &str, changed: bool) -> Result<()> {
    if changed {
        conn.execute(
            "UPDATE remote_machines SET local_seq = local_seq + 1 WHERE node_id = ?1",
            [node_id],
        )?;
    }
    Ok(())
}

pub(super) fn cached_card(card: &ThreadCard) -> ThreadCard {
    let mut card = card.clone();
    // Origin is keyed by the authenticated node, outside the serialized card.
    card.machine = None;
    card
}

pub(super) fn write_card(
    conn: &Connection,
    node: &str,
    card: &ThreadCard,
    json: &str,
) -> Result<()> {
    let timestamp = OffsetDateTime::parse(&card.updated_at, &Rfc3339)?;
    let updated_at_ms = i64::try_from(timestamp.unix_timestamp_nanos().div_euclid(1_000_000))?;
    conn.execute(
        "INSERT INTO remote_cards(node_id, thread_id, status, updated_at_ms, card_seq, pinned, eviction_tier, card_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(node_id, thread_id) DO UPDATE SET status = excluded.status,
           updated_at_ms = excluded.updated_at_ms, card_seq = excluded.card_seq,
           pinned = excluded.pinned, eviction_tier = excluded.eviction_tier,
           card_json = excluded.card_json
         WHERE remote_cards.status IS NOT excluded.status
            OR remote_cards.updated_at_ms IS NOT excluded.updated_at_ms
            OR remote_cards.card_seq IS NOT excluded.card_seq
            OR remote_cards.pinned IS NOT excluded.pinned
            OR remote_cards.eviction_tier IS NOT excluded.eviction_tier
            OR remote_cards.card_json IS NOT excluded.card_json",
        params![
            node,
            card.id.as_str(),
            card.status.as_str(),
            updated_at_ms,
            i64::try_from(card.card_seq)?,
            card.pinned_at.is_some(),
            eviction_tier(card),
            json
        ],
    )?;
    Ok(())
}

pub(super) fn upsert_card(conn: &Connection, node: &str, card: &ThreadCard) -> Result<bool> {
    let id = card.id.as_str();
    let existing: Option<(u64, String)> = conn
        .query_row(
            "SELECT card_seq, card_json FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2",
            params![node, id],
            |row| Ok((read_seq(row, 0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((seq, _)) = existing.as_ref() {
        if *seq > card.card_seq {
            return Ok(false);
        }
    } else {
        let (behind_floor, deleted): (bool, bool) = conn.query_row(
            "SELECT coalesce(tombstone_floor >= ?3, 0), EXISTS (
                SELECT 1 FROM remote_tombstones
                WHERE node_id = ?1 AND thread_id = ?2 AND deleted_at_seq >= ?3
             ) FROM remote_machines WHERE node_id = ?1",
            params![node, id, i64::try_from(card.card_seq)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if deleted {
            return Ok(false);
        }
        if behind_floor {
            // Once a tombstone has been pruned, only a snapshot can distinguish a replay
            // from a still-live card first seen below the floor.
            return Err(CacheError::SnapshotRequired);
        }
    }
    let card = cached_card(card);
    let json = serde_json::to_string(&card)?;
    if existing.is_some_and(|(_, old)| old == json) {
        return Ok(false);
    }
    write_card(conn, node, &card, &json)?;
    Ok(true)
}

pub(super) fn remove_card(
    conn: &Connection,
    node: &str,
    id: &ThreadId,
    seq: u64,
    at_ms: i64,
) -> Result<bool> {
    let seq = i64::try_from(seq)?;
    let deleted = conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2 AND card_seq <= ?3",
        params![node, id.as_str(), seq],
    )?;
    let recorded = conn.execute(
        "INSERT INTO remote_tombstones(node_id, thread_id, deleted_at_seq, deleted_at_ms)
         SELECT ?1, ?2, ?3, ?4 FROM remote_machines WHERE node_id = ?1
           AND (tombstone_floor IS NULL OR tombstone_floor < ?3)
           AND NOT EXISTS (SELECT 1 FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2)
         ON CONFLICT(node_id, thread_id) DO UPDATE SET
           deleted_at_seq = excluded.deleted_at_seq, deleted_at_ms = excluded.deleted_at_ms
         WHERE excluded.deleted_at_seq > remote_tombstones.deleted_at_seq",
        params![node, id.as_str(), seq, at_ms],
    )?;
    Ok(deleted != 0 || recorded != 0)
}

pub(super) fn delete_card(conn: &Connection, node: &str, id: &ThreadId) -> Result<()> {
    conn.execute(
        "DELETE FROM remote_cards WHERE node_id = ?1 AND thread_id = ?2",
        params![node, id.as_str()],
    )?;
    Ok(())
}

pub(super) fn prune_tombstones(conn: &Connection, node: &str) -> Result<()> {
    // Keep a fence at the highest pruned sequence so replay cannot resurrect a deleted card.
    let cutoff: Option<(i64, String)> = conn
        .query_row(
            "SELECT deleted_at_seq, thread_id FROM remote_tombstones WHERE node_id = ?1
         ORDER BY deleted_at_seq DESC, thread_id DESC LIMIT 1 OFFSET ?2",
            params![node, MAX_TOMBSTONES_PER_MACHINE],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((seq, id)) = cutoff {
        conn.execute(
            "UPDATE remote_machines SET tombstone_floor = max(coalesce(tombstone_floor, ?2), ?2)
             WHERE node_id = ?1",
            params![node, seq],
        )?;
        conn.execute(
            "DELETE FROM remote_tombstones WHERE node_id = ?1 AND (deleted_at_seq, thread_id) <= (?2, ?3)",
            params![node, seq, id],
        )?;
    }
    Ok(())
}

pub(super) fn ensure_snapshot_current(
    conn: &Connection,
    node: &str,
    seq: u64,
    incoming: &BTreeMap<&ThreadId, &ThreadCard>,
    old: &BTreeMap<ThreadId, (String, u64)>,
) -> Result<()> {
    let stale: bool = conn.query_row(
        "SELECT remote_seq > ?2 OR coalesce(tombstone_floor > ?2, 0) OR EXISTS (
            SELECT 1 FROM remote_tombstones WHERE node_id = ?1 AND deleted_at_seq > ?2
         ) FROM remote_machines WHERE node_id = ?1",
        params![node, i64::try_from(seq)?],
        |row| row.get(0),
    )?;
    if stale {
        return Err(CacheError::StaleFrame);
    }
    let mut deleted = conn.prepare(
        "SELECT 1 FROM remote_tombstones WHERE node_id = ?1 AND thread_id = ?2 AND deleted_at_seq >= ?3",
    )?;
    for (id, card) in incoming {
        if old.get(id).is_some_and(|(_, seq)| *seq > card.card_seq)
            || deleted.exists(params![node, id.as_str(), i64::try_from(card.card_seq)?])?
        {
            return Err(CacheError::StaleFrame);
        }
    }
    Ok(())
}
