//! Cursor and event row persistence for the SQLite usage ledger.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use rusqlite::{Connection, OptionalExtension, params};

use super::{LedgerDb, META_GENERATION, finish_txn, meta_set, read_generation};
use crate::providers::usage_ledger::cursor::{CURSOR_SCHEMA_VERSION, CursorStore, FileCursor};
use crate::providers::usage_ledger::ledger_db_query::{EVENT_COLUMNS, read_event, to_i64};
use crate::providers::usage_ledger::ledger_db_rollup::{
    apply_cursor_delta, clear_cached_wire_snapshot, cursor_dedup_keys, is_rollup_valid,
};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::types::UsageEvent;

/// Where a cursor sits in the [`CursorStore`].
#[derive(Debug, Clone, Copy)]
pub(in crate::providers::usage_ledger) enum Placement<'a> {
    Active(&'a str),
    Archived(usize),
}

impl Placement<'_> {
    pub(super) fn is_archived(self) -> bool {
        matches!(self, Placement::Archived(_))
    }
}

fn row_hash(placement: Placement<'_>, state: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    match placement {
        Placement::Active(key) => {
            0u8.hash(&mut hasher);
            key.hash(&mut hasher);
        }
        Placement::Archived(ord) => {
            1u8.hash(&mut hasher);
            (ord as u64).hash(&mut hasher);
        }
    }
    state.hash(&mut hasher);
    hasher.finish()
}

/// The cursor's serialized metadata (its events are stored as rows, never in `state`).
fn state_json(cursor: &mut FileCursor) -> rusqlite::Result<String> {
    let events = std::mem::take(&mut cursor.events);
    let state = serde_json::to_string(&*cursor);
    cursor.events = events;
    state.map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))
}

fn insert_events_from(
    conn: &Connection,
    id: i64,
    start_seq: usize,
    events: &[UsageEvent],
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT INTO events (cursor_id, seq, {EVENT_COLUMNS}) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
    ))?;
    for (offset, ev) in events.iter().enumerate() {
        let seq = start_seq + offset;
        if seq > u32::MAX as usize {
            return Err(rusqlite::Error::ToSqlConversionFailure(
                "more than 2^32 events in one usage log".into(),
            ));
        }
        let t = &ev.tokens;
        stmt.execute(params![
            id,
            seq as i64,
            ev.provider.as_str(),
            ev.model,
            ev.session_id,
            ev.dedup_key,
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
            ev.credential_header_id,
        ])?;
    }
    Ok(())
}

/// Reads one cursor's events in their recorded order.
pub(in crate::providers::usage_ledger) fn load_events(
    conn: &Connection,
    id: i64,
) -> rusqlite::Result<Vec<UsageEvent>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {EVENT_COLUMNS} FROM events WHERE cursor_id = ?1 ORDER BY seq"
    ))?;
    let rows = stmt.query_map([id], |row| read_event(row, 0))?;
    rows.collect()
}

/// Reads one cursor's `(seq, UsageEvent)` pairs in recorded order so partial prefix pruning
/// never causes `seq` collisions on subsequent appends or tail rewrites.
pub(super) fn load_events_with_seq(
    conn: &Connection,
    id: i64,
) -> rusqlite::Result<Vec<(i64, UsageEvent)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT seq, {EVENT_COLUMNS} FROM events WHERE cursor_id = ?1 ORDER BY seq"
    ))?;
    let rows = stmt.query_map([id], |row| Ok((row.get(0)?, read_event(row, 1)?)))?;
    rows.collect()
}

pub(super) fn delete_cursor(
    conn: &Connection,
    id: i64,
    rollup_catalog: Option<&PricingCatalog>,
) -> rusqlite::Result<()> {
    let old_events = match rollup_catalog {
        Some(_) => load_events(conn, id)?,
        None => Vec::new(),
    };
    conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1")?
        .execute([id])?;
    conn.prepare_cached("DELETE FROM cursors WHERE id = ?1")?
        .execute([id])?;
    if let Some(catalog) = rollup_catalog {
        apply_cursor_delta(conn, &old_events, &[], &[], catalog)?;
    }
    Ok(())
}

/// Writes `cursor` at `placement`: inserts it when new, rewrites its row when it changed and, with
/// `with_events` (loaded or new cursors), replaces its stored events and drops them from memory.
/// Returns true when the row or its events were written.
pub(in crate::providers::usage_ledger) fn write_cursor(
    conn: &Connection,
    placement: Placement<'_>,
    cursor: &mut FileCursor,
    with_events: bool,
) -> rusqlite::Result<bool> {
    write_cursor_with_rollup(conn, placement, cursor, with_events, None)
}

pub(super) fn write_cursor_with_rollup(
    conn: &Connection,
    placement: Placement<'_>,
    cursor: &mut FileCursor,
    with_events: bool,
    rollup_catalog: Option<&PricingCatalog>,
) -> rusqlite::Result<bool> {
    let state = state_json(cursor)?;
    let hash = row_hash(placement, &state);
    let (active, file_key, ord) = match placement {
        Placement::Active(key) => (1i64, Some(key), None),
        Placement::Archived(ord) => (0i64, None, Some(ord as i64)),
    };
    let mut wrote = false;
    let mut rank_changed = false;
    let had_existing_id = cursor.slot.id.is_some();
    let id = match cursor.slot.id {
        None => {
            conn.prepare_cached(
                "INSERT INTO cursors (active, file_key, archived_ord, state) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![active, file_key, ord, state])?;
            wrote = true;
            conn.last_insert_rowid()
        }
        Some(id) => {
            if hash != cursor.slot.row_hash {
                if rollup_catalog.is_some() {
                    let prev: Option<(i64, Option<String>, Option<i64>)> = conn
                        .prepare_cached(
                            "SELECT active, file_key, archived_ord FROM cursors WHERE id = ?1",
                        )?
                        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                        .optional()?;
                    if let Some((old_active, old_key, old_ord)) = prev {
                        rank_changed = old_active != active
                            || old_key.as_deref() != file_key
                            || old_ord != ord;
                    }
                }
                conn.prepare_cached(
                    "UPDATE cursors SET active = ?2, file_key = ?3, archived_ord = ?4, state = ?5 WHERE id = ?1",
                )?
                .execute(params![id, active, file_key, ord, state])?;
                wrote = true;
            }
            id
        }
    };
    let with_events = with_events || !had_existing_id;
    if with_events {
        let append_only_fast_path = had_existing_id
            && cursor.slot.loaded
            && !cursor.slot.prefix_dirty
            && cursor.events.len() >= cursor.slot.loaded_len;
        if append_only_fast_path {
            let prefix = cursor.slot.loaded_len;
            if prefix < cursor.events.len() {
                let start_seq = match cursor.slot.loaded_last_seq {
                    None => 0usize,
                    Some(last) => usize::try_from(last)
                        .map_err(|_| {
                            rusqlite::Error::ToSqlConversionFailure(
                                "invalid stored event seq".into(),
                            )
                        })?
                        .saturating_add(1),
                };
                insert_events_from(conn, id, start_seq, &cursor.events[prefix..])?;
                if let Some(catalog) = rollup_catalog {
                    let rank_keys = if rank_changed {
                        cursor_dedup_keys(conn, id)?
                    } else {
                        Vec::new()
                    };
                    apply_cursor_delta(conn, &[], &cursor.events[prefix..], &rank_keys, catalog)?;
                }
                wrote = true;
            } else if rank_changed && let Some(catalog) = rollup_catalog {
                let rank_keys = cursor_dedup_keys(conn, id)?;
                apply_cursor_delta(conn, &[], &[], &rank_keys, catalog)?;
            }
        } else {
            let old_pairs = if had_existing_id {
                load_events_with_seq(conn, id)?
            } else {
                Vec::new()
            };
            let prefix = old_pairs
                .iter()
                .zip(cursor.events.iter())
                .take_while(|((_, a), b)| a == *b)
                .count();
            let deleted_tail = had_existing_id && prefix < old_pairs.len();
            if deleted_tail {
                let delete_from_seq = old_pairs[prefix].0;
                conn.prepare_cached("DELETE FROM events WHERE cursor_id = ?1 AND seq >= ?2")?
                    .execute(params![id, delete_from_seq])?;
            }
            let inserted_tail = prefix < cursor.events.len();
            if inserted_tail {
                let start_seq = if prefix == 0 {
                    0usize
                } else {
                    usize::try_from(old_pairs[prefix - 1].0)
                        .map_err(|_| {
                            rusqlite::Error::ToSqlConversionFailure(
                                "invalid stored event seq".into(),
                            )
                        })?
                        .saturating_add(1)
                };
                insert_events_from(conn, id, start_seq, &cursor.events[prefix..])?;
            }
            if let Some(catalog) = rollup_catalog
                && (deleted_tail || inserted_tail || rank_changed)
            {
                let rank_keys = if rank_changed {
                    cursor_dedup_keys(conn, id)?
                } else {
                    Vec::new()
                };
                let removed: Vec<UsageEvent> = old_pairs
                    .into_iter()
                    .skip(prefix)
                    .map(|(_, ev)| ev)
                    .collect();
                apply_cursor_delta(
                    conn,
                    &removed,
                    &cursor.events[prefix..],
                    &rank_keys,
                    catalog,
                )?;
            }
            if !had_existing_id || deleted_tail || inserted_tail {
                wrote = true;
            }
        }
        cursor.slot.stored_events = cursor.events.len() as u64;
        cursor.events = Vec::new();
        cursor.slot.loaded = false;
        cursor.slot.loaded_len = 0;
        cursor.slot.loaded_last_seq = None;
        cursor.slot.prefix_dirty = false;
    } else if rank_changed && let Some(catalog) = rollup_catalog {
        let rank_keys = cursor_dedup_keys(conn, id)?;
        apply_cursor_delta(conn, &[], &[], &rank_keys, catalog)?;
    }
    cursor.slot.id = Some(id);
    cursor.slot.row_hash = hash;
    cursor.slot.stored_archived = placement.is_archived();
    Ok(wrote)
}

/// Replaces TEMP table `name` (one `id` column) with `ids`.
pub(in crate::providers::usage_ledger) fn fill_id_table(
    conn: &Connection,
    name: &str,
    ids: &[i64],
) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS {name} (id INTEGER PRIMARY KEY); DELETE FROM temp.{name};"
    ))?;
    let mut stmt = conn.prepare_cached(&format!(
        "INSERT OR IGNORE INTO temp.{name} (id) VALUES (?1)"
    ))?;
    for id in ids {
        stmt.execute([id])?;
    }
    Ok(())
}

impl LedgerDb {
    /// Cursor metadata of every stored cursor (events stay in the database).
    pub(super) fn load_store(&mut self) -> rusqlite::Result<CursorStore> {
        let mut store = CursorStore {
            version: CURSOR_SCHEMA_VERSION,
            ..CursorStore::default()
        };
        let mut known = HashSet::new();
        {
            // `EXISTS` stops at the first matching `(cursor_id, seq)` key in the `WITHOUT ROWID`
            // B-tree instead of scanning every event page of a 100+ MB table on every reopen.
            let mut stmt = self.conn.prepare_cached(
                "SELECT c.id, c.active, c.file_key, c.archived_ord, c.state, \
                 EXISTS (SELECT 1 FROM events e WHERE e.cursor_id = c.id) \
                 FROM cursors c WHERE c.active >= 0 \
                 ORDER BY c.active DESC, c.file_key, c.archived_ord, c.id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let active: i64 = row.get(1)?;
                let key: Option<String> = row.get(2)?;
                let ord: Option<i64> = row.get(3)?;
                let state: String = row.get(4)?;
                let has_events: bool = row.get(5)?;
                let mut cursor: FileCursor = serde_json::from_str(&state).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })?;
                cursor.events = Vec::new();
                cursor.slot.id = Some(id);
                cursor.slot.stored_events = u64::from(has_events);
                known.insert(id);
                match (active, key) {
                    (1, Some(key)) => {
                        cursor.slot.row_hash = row_hash(Placement::Active(&key), &state);
                        store.files.insert(key, cursor);
                    }
                    _ => {
                        let stored = usize::try_from(ord.unwrap_or(-1)).unwrap_or(usize::MAX);
                        cursor.slot.row_hash = row_hash(Placement::Archived(stored), &state);
                        cursor.slot.stored_archived = true;
                        store.archived_files.push(cursor);
                    }
                }
            }
        }
        self.generation = read_generation(&self.conn)?;
        self.known_ids = known;
        Ok(store)
    }

    /// Updates `cursors.state` and in-memory [`CursorStore`] metadata (`stored_events`,
    /// `pruned_before_secs`, `row_hash`) for cursors whose `>90d` events were pruned.
    pub(super) fn sync_pruned_cursors(
        &self,
        store: &mut CursorStore,
        touched: &HashMap<i64, (u64, Option<i64>)>,
    ) -> rusqlite::Result<()> {
        let mut update_stmt = self
            .conn
            .prepare_cached("UPDATE cursors SET state = ?2 WHERE id = ?1")?;
        let mut apply_one =
            |placement: Placement<'_>, cursor: &mut FileCursor| -> rusqlite::Result<()> {
                let Some(id) = cursor.slot.id else {
                    return Ok(());
                };
                let Some(&(stored_events, new_watermark)) = touched.get(&id) else {
                    return Ok(());
                };
                cursor.slot.stored_events = stored_events;
                if let Some(wm) = new_watermark {
                    let merged = cursor.pruned_before_secs.map_or(wm, |prev| prev.max(wm));
                    if cursor.pruned_before_secs != Some(merged) {
                        cursor.pruned_before_secs = Some(merged);
                        let state = state_json(cursor)?;
                        update_stmt.execute(params![id, state])?;
                        cursor.slot.row_hash = row_hash(placement, &state);
                    }
                }
                Ok(())
            };
        for (key, cursor) in store.files.iter_mut() {
            apply_one(Placement::Active(key), cursor)?;
        }
        for (ord, cursor) in store.archived_files.iter_mut().enumerate() {
            apply_one(Placement::Archived(ord), cursor)?;
        }
        Ok(())
    }

    /// Appends one host-emitted direct usage event into SQLite under the dedicated `active = -1`
    /// cursor slot so direct events survive restarts and idle releases and flow through materialized
    /// rollups in O(1).
    pub(crate) fn append_direct_event(
        &mut self,
        event: &UsageEvent,
        catalog: &PricingCatalog,
    ) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| format!("begin: {e}"))?;
        let result = (|| -> Result<i64, String> {
            let cursor_id: i64 = match self
                .conn
                .query_row(
                    "SELECT id FROM cursors WHERE active = -1 ORDER BY id LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
            {
                Some(id) => id,
                None => {
                    self.conn
                        .execute(
                            "INSERT INTO cursors (active, file_key, archived_ord, state) \
                             VALUES (-1, NULL, NULL, '{}')",
                            [],
                        )
                        .map_err(|e| e.to_string())?;
                    self.conn.last_insert_rowid()
                }
            };
            let next_seq: i64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(seq) + 1, 0) FROM events WHERE cursor_id = ?1",
                    [cursor_id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let start_seq = usize::try_from(next_seq)
                .map_err(|_| "direct usage event sequence overflow".to_owned())?;
            insert_events_from(
                &self.conn,
                cursor_id,
                start_seq,
                std::slice::from_ref(event),
            )
            .map_err(|e| e.to_string())?;
            if is_rollup_valid(&self.conn, catalog).map_err(|e| e.to_string())? {
                apply_cursor_delta(&self.conn, &[], std::slice::from_ref(event), &[], catalog)
                    .map_err(|e| e.to_string())?;
            }
            let _ = clear_cached_wire_snapshot(&self.conn);
            let generation = read_generation(&self.conn).map_err(|e| e.to_string())? + 1;
            meta_set(&self.conn, META_GENERATION, &generation.to_string())
                .map_err(|e| e.to_string())?;
            Ok(generation)
        })();
        match finish_txn(&self.conn, result) {
            Ok(next_gen) => {
                self.generation = next_gen;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Every stored event in legacy raw order (cursor rank, then sequence); tests and diagnostics.
    pub(crate) fn all_raw_events(&self) -> Result<Vec<UsageEvent>, String> {
        let result = (|| -> rusqlite::Result<Vec<UsageEvent>> {
            let mut out = Vec::new();
            let mut ids = Vec::new();
            {
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM cursors ORDER BY active DESC, file_key, archived_ord, id",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
                for id in rows {
                    ids.push(id?);
                }
            }
            for id in ids {
                out.extend(load_events(&self.conn, id)?);
            }
            Ok(out)
        })();
        result.map_err(|e| e.to_string())
    }
}
