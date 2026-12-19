//! Indexed mobile shell card store (`shell_cards`, FTS5 `shell_cards_fts`, and materialized
//! `shell_machine_counts`) inside `goat2-client-cache`.
//!
//! - Atomic delta upsert/delete skips unchanged rows (0 WAL frames) and updates `shell_machine_counts` once per
//!   affected machine in the same `BEGIN IMMEDIATE` transaction.
//! - `query_cards` uses B-tree keyset pagination (`updated_at_ms DESC, thread_id ASC, machine_id ASC`), partial
//!   indexes for `needs_you` and `running`, and FTS5 trigram search for title queries (>= 3 chars).
//! - `shell_summary` reads only the materialized `shell_machine_counts` table (O(machines), independent of card count).

mod query;

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::CacheError;
use crate::model::{ShellCardKey, ShellCardRecord};

use query::decode_card_row;
pub(crate) use query::{explain_query_plan, query_cards, shell_summary, verify_shell_counts};

pub(crate) const SHELL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS shell_cards (
    machine_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    parent_thread_id TEXT,
    title TEXT NOT NULL,
    title_folded TEXT NOT NULL,
    status TEXT NOT NULL,
    running INTEGER NOT NULL DEFAULT 0,
    needs_you INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    card_seq INTEGER NOT NULL DEFAULT 0,
    payload BLOB NOT NULL DEFAULT X'',
    generation INTEGER NOT NULL,
    UNIQUE (machine_id, thread_id)
);

CREATE INDEX IF NOT EXISTS idx_shell_cards_order
    ON shell_cards (updated_at_ms DESC, thread_id ASC, machine_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_archived_order
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_order
    ON shell_cards (machine_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_machine_project_order
    ON shell_cards (machine_id, project_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_project_order
    ON shell_cards (project_id, archived, updated_at_ms DESC, thread_id ASC);
CREATE INDEX IF NOT EXISTS idx_shell_cards_needs_you
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE needs_you = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_running
    ON shell_cards (archived, updated_at_ms DESC, thread_id ASC, machine_id ASC)
    WHERE running = 1;
CREATE INDEX IF NOT EXISTS idx_shell_cards_parent
    ON shell_cards (machine_id, parent_thread_id, updated_at_ms DESC, thread_id ASC)
    WHERE parent_thread_id IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_fts USING fts5(
    title,
    content='shell_cards',
    content_rowid='rowid',
    tokenize='trigram remove_diacritics 1'
);

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_ai AFTER INSERT ON shell_cards BEGIN
    INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_ad AFTER DELETE ON shell_cards BEGIN
    INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
END;

CREATE TRIGGER IF NOT EXISTS shell_cards_fts_au AFTER UPDATE OF title ON shell_cards
WHEN old.title IS NOT new.title BEGIN
    INSERT INTO shell_cards_fts(shell_cards_fts, rowid, title) VALUES ('delete', old.rowid, old.title);
    INSERT INTO shell_cards_fts(rowid, title) VALUES (new.rowid, new.title);
END;

CREATE TABLE IF NOT EXISTS shell_machine_counts (
    machine_id TEXT PRIMARY KEY NOT NULL,
    total_count INTEGER NOT NULL DEFAULT 0,
    archived_count INTEGER NOT NULL DEFAULT 0,
    running_count INTEGER NOT NULL DEFAULT 0,
    needs_you_count INTEGER NOT NULL DEFAULT 0,
    latest_updated_at_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
";

#[derive(Default)]
struct MachineDelta {
    active: i64,
    archived: i64,
    running: i64,
    needs_you: i64,
    max_added_ts: Option<i64>,
    recompute_latest: bool,
}

impl MachineDelta {
    fn add_card(&mut self, archived: bool, running: bool, needs_you: bool, updated_at_ms: i64) {
        if archived {
            self.archived += 1;
        } else {
            self.active += 1;
            if running {
                self.running += 1;
            }
            if needs_you {
                self.needs_you += 1;
            }
        }
        self.max_added_ts = Some(
            self.max_added_ts
                .map_or(updated_at_ms, |prev| prev.max(updated_at_ms)),
        );
    }

    fn remove_card(
        &mut self,
        archived: bool,
        running: bool,
        needs_you: bool,
        recompute_latest: bool,
    ) {
        if archived {
            self.archived -= 1;
        } else {
            self.active -= 1;
            if running {
                self.running -= 1;
            }
            if needs_you {
                self.needs_you -= 1;
            }
        }
        if recompute_latest {
            self.recompute_latest = true;
        }
    }
}

pub(crate) fn upsert_shell_cards(
    conn: &Connection,
    cards: &[ShellCardRecord],
    generation: u64,
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    if cards.is_empty() {
        return Ok(());
    }
    let gen_sql = i64::try_from(generation).unwrap_or(i64::MAX);
    let mut deltas: BTreeMap<String, MachineDelta> = BTreeMap::new();

    for card in cards {
        between_ops()?;
        let existing = load_card(conn, &card.machine_id, &card.thread_id)?;
        if let Some(prev) = &existing {
            // Index-only live UI updates omit `payload` (`[]`) and `card_seq` (`0`); preserve the
            // stored resumable baseline payload & sequence so live metadata refreshes never corrupt
            // cold-start baselines and unchanged index updates still skip WAL frames.
            let effective_payload = if card.payload.is_empty() && !prev.payload.is_empty() {
                prev.payload.as_slice()
            } else {
                card.payload.as_slice()
            };
            let effective_card_seq = if card.card_seq == 0 && prev.card_seq != 0 {
                prev.card_seq
            } else {
                card.card_seq
            };
            if prev.project_id == card.project_id
                && prev.parent_thread_id == card.parent_thread_id
                && prev.title == card.title
                && prev.status == card.status
                && prev.running == card.running
                && prev.needs_you == card.needs_you
                && prev.archived == card.archived
                && prev.updated_at_ms == card.updated_at_ms
                && prev.card_seq == effective_card_seq
                && prev.payload.as_slice() == effective_payload
            {
                // Identical row: skip completely so no WAL frames or FTS5 work are written.
                continue;
            }
            let title_folded = card.title.to_lowercase();
            conn.prepare_cached(
                "UPDATE shell_cards SET
                     project_id = ?3,
                     parent_thread_id = ?4,
                     title = ?5,
                     title_folded = ?6,
                     status = ?7,
                     running = ?8,
                     needs_you = ?9,
                     archived = ?10,
                     updated_at_ms = ?11,
                     card_seq = ?12,
                     payload = ?13,
                     generation = ?14
                 WHERE machine_id = ?1 AND thread_id = ?2",
            )?
            .execute(params![
                card.machine_id,
                card.thread_id,
                card.project_id,
                card.parent_thread_id,
                card.title,
                title_folded,
                card.status,
                i64::from(card.running),
                i64::from(card.needs_you),
                i64::from(card.archived),
                card.updated_at_ms,
                i64::try_from(effective_card_seq).unwrap_or(i64::MAX),
                effective_payload,
                gen_sql,
            ])?;
            let entry = deltas.entry(card.machine_id.clone()).or_default();
            entry.remove_card(
                prev.archived,
                prev.running,
                prev.needs_you,
                card.updated_at_ms < prev.updated_at_ms,
            );
            entry.add_card(
                card.archived,
                card.running,
                card.needs_you,
                card.updated_at_ms,
            );
        } else {
            let title_folded = card.title.to_lowercase();
            conn.prepare_cached(
                "INSERT INTO shell_cards (
                     machine_id, thread_id, project_id, parent_thread_id,
                     title, title_folded, status, running, needs_you, archived,
                     updated_at_ms, card_seq, payload, generation
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?
            .execute(params![
                card.machine_id,
                card.thread_id,
                card.project_id,
                card.parent_thread_id,
                card.title,
                title_folded,
                card.status,
                i64::from(card.running),
                i64::from(card.needs_you),
                i64::from(card.archived),
                card.updated_at_ms,
                i64::try_from(card.card_seq).unwrap_or(i64::MAX),
                card.payload,
                gen_sql,
            ])?;
            let entry = deltas.entry(card.machine_id.clone()).or_default();
            entry.add_card(
                card.archived,
                card.running,
                card.needs_you,
                card.updated_at_ms,
            );
        }
    }

    apply_machine_deltas(conn, &deltas)
}

pub(crate) fn delete_shell_cards(
    conn: &Connection,
    keys: &[ShellCardKey],
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    if keys.is_empty() {
        return Ok(());
    }
    let mut deltas: BTreeMap<String, MachineDelta> = BTreeMap::new();
    for key in keys {
        between_ops()?;
        let existing: Option<(i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT archived, running, needs_you FROM shell_cards
                 WHERE machine_id = ?1 AND thread_id = ?2",
            )?
            .query_row(params![key.machine_id, key.thread_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let Some((archived, running, needs_you)) = existing else {
            continue;
        };
        conn.prepare_cached("DELETE FROM shell_cards WHERE machine_id = ?1 AND thread_id = ?2")?
            .execute(params![key.machine_id, key.thread_id])?;
        let entry = deltas.entry(key.machine_id.clone()).or_default();
        entry.remove_card(archived != 0, running != 0, needs_you != 0, true);
    }
    apply_machine_deltas(conn, &deltas)
}

pub(crate) fn clear_shell_machine(conn: &Connection, machine_id: &str) -> Result<(), CacheError> {
    conn.prepare_cached("DELETE FROM shell_cards WHERE machine_id = ?1")?
        .execute(params![machine_id])?;
    conn.prepare_cached("DELETE FROM shell_machine_counts WHERE machine_id = ?1")?
        .execute(params![machine_id])?;
    Ok(())
}

pub(crate) fn clear_all_shell_cards(conn: &Connection) -> Result<(), CacheError> {
    conn.prepare_cached("DELETE FROM shell_cards")?
        .execute([])?;
    conn.prepare_cached("DELETE FROM shell_machine_counts")?
        .execute([])?;
    Ok(())
}

fn apply_machine_deltas(
    conn: &Connection,
    deltas: &BTreeMap<String, MachineDelta>,
) -> Result<(), CacheError> {
    for (machine_id, delta) in deltas {
        let current: Option<(i64, i64, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms
                 FROM shell_machine_counts WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .optional()?;

        let (base_active, base_archived, base_running, base_needs_you, base_latest) = match current
        {
            Some((a, ar, r, ny, latest)) => (a, ar, r, ny, Some(latest)),
            None => (0, 0, 0, 0, None),
        };
        let next_active = (base_active + delta.active).max(0);
        let next_archived = (base_archived + delta.archived).max(0);
        let next_running = (base_running + delta.running).max(0);
        let next_needs_you = (base_needs_you + delta.needs_you).max(0);

        if next_active == 0 && next_archived == 0 {
            if current.is_some() {
                conn.prepare_cached("DELETE FROM shell_machine_counts WHERE machine_id = ?1")?
                    .execute(params![machine_id])?;
            }
            continue;
        }

        let next_latest = if delta.recompute_latest {
            conn.prepare_cached(
                "SELECT COALESCE(MAX(updated_at_ms), 0) FROM shell_cards WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| row.get::<_, i64>(0))?
        } else {
            match (base_latest, delta.max_added_ts) {
                (Some(prev), Some(added)) => prev.max(added),
                (Some(prev), None) => prev,
                (None, Some(added)) => added,
                (None, None) => 0,
            }
        };

        conn.prepare_cached(
            "INSERT INTO shell_machine_counts (
                 machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(machine_id) DO UPDATE SET
                 total_count = excluded.total_count,
                 archived_count = excluded.archived_count,
                 running_count = excluded.running_count,
                 needs_you_count = excluded.needs_you_count,
                 latest_updated_at_ms = excluded.latest_updated_at_ms",
        )?
        .execute(params![
            machine_id,
            next_active,
            next_archived,
            next_running,
            next_needs_you,
            next_latest,
        ])?;
    }
    Ok(())
}

fn load_card(
    conn: &Connection,
    machine_id: &str,
    thread_id: &str,
) -> Result<Option<ShellCardRecord>, CacheError> {
    let row = conn
        .prepare_cached(
            "SELECT machine_id, thread_id, project_id, parent_thread_id,
                    title, status, running, needs_you, archived,
                    updated_at_ms, card_seq, payload
             FROM shell_cards
             WHERE machine_id = ?1 AND thread_id = ?2",
        )?
        .query_row(params![machine_id, thread_id], decode_card_row)
        .optional()?;
    Ok(row)
}
