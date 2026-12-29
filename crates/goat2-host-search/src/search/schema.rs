//! SQLite schema definitions, thread row helpers, and CJK pair index helpers.

use goat2_contracts::{ThreadCard, ThreadKind, ThreadStatus};
use rusqlite::{Connection, OptionalExtension, params};

use super::{SearchResult, documents, rules};

/// The index file in the data dir.
pub const FILE_NAME: &str = "search.sqlite";
/// Bumped when the tables change; another value recreates the file (it is a cache).
pub(super) const SCHEMA_VERSION: &str = "8";

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
  thread_id TEXT PRIMARY KEY,
  epoch TEXT NOT NULL,
  -- Lines up to here are in the index, except 1..=missing_to (left to the backfill).
  indexed_seq INTEGER NOT NULL,
  missing_to INTEGER NOT NULL,
  -- appliedSeq of the card the columns below come from.
  meta_seq INTEGER NOT NULL,
  title TEXT NOT NULL,
  project_id TEXT,
  status TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'user',
  side_chat INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  -- The same time to the microsecond: orders threads updated within one millisecond.
  updated_us INTEGER NOT NULL,
  archived INTEGER NOT NULL,
  -- The card's cardSeq: breaks ties between threads updated in the same microsecond (cardSeq
  -- alone is no update order: a reopened store numbers the cards again).
  card_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS messages (
  rowid INTEGER PRIMARY KEY,
  thread_id TEXT NOT NULL,
  message_id TEXT NOT NULL,
  role TEXT NOT NULL,
  created_at TEXT NOT NULL,
  text TEXT NOT NULL,
  indexed INTEGER NOT NULL,
  -- An assistant message's run (empty for a person's message): an engine can reuse a message id
  -- in a later run (ACP item ids restart with the agent), and each run's answer stays.
  run_id TEXT NOT NULL DEFAULT '',
  -- Empty when `pair_search` holds this row's CJK pairs, NULL when it has none. Builds before
  -- 2026-12-22 kept a second copy of the terms here (cleared in the background).
  cjk_bigrams TEXT,
  UNIQUE (thread_id, message_id, run_id)
);
-- v1 069_ThreadMessageSearch.ts:24: contentless trigram table keyed by the messages rowid.
CREATE VIRTUAL TABLE IF NOT EXISTS message_search USING fts5(
  text,
  content = '',
  contentless_delete = 1,
  tokenize = 'trigram remove_diacritics 1'
);
CREATE VIRTUAL TABLE IF NOT EXISTS pair_search USING fts5(
  terms, content = '', contentless_delete = 1
);
-- A thread's messages in time order (an index holds the rowid): the neighbours of a hit
-- (W4-1 context). Created in place on an existing file, which keeps its rows.
CREATE INDEX IF NOT EXISTS messages_thread_time ON messages (thread_id, rowid);
";

/// Partial index over legacy non-empty `cjk_bigrams` rows. Empty on clean databases (zero write
/// cost) so startup `clear_pair_text` proves no legacy duplicate pair terms remain in one B-tree
/// probe instead of scanning the entire `messages` table. Kept separate from `SCHEMA` so legacy
/// databases run `ensure_cjk_bigrams_column` before creating an index referencing `cjk_bigrams`.
pub(super) const LEGACY_PAIR_TEXT_INDEX_SQL: &str = "
CREATE INDEX IF NOT EXISTS messages_legacy_pair_text ON messages (rowid)
  WHERE cjk_bigrams IS NOT NULL AND cjk_bigrams <> '';
";

/// Triggers that take a row's pair terms out of `pair_search` when the message goes or is no longer
/// indexed. Terms go in through [index_pairs] only: `pair_search` holds the one copy, and
/// `messages.cjk_bigrams` is an empty marker for "has pairs". The insert triggers of earlier builds
/// copied the terms from that column (and would index the empty marker), so every open drops them.
pub(super) const PAIR_TRIGGER_SCHEMA: &str = "
CREATE TRIGGER IF NOT EXISTS messages_pair_ad AFTER DELETE ON messages
WHEN old.indexed = 1 AND old.cjk_bigrams IS NOT NULL BEGIN
  DELETE FROM pair_search WHERE rowid = old.rowid;
END;
CREATE TRIGGER IF NOT EXISTS messages_pair_au_del AFTER UPDATE OF indexed, cjk_bigrams ON messages
WHEN old.indexed = 1 AND old.cjk_bigrams IS NOT NULL
  AND (new.indexed != 1 OR new.cjk_bigrams IS NULL) BEGIN
  DELETE FROM pair_search WHERE rowid = old.rowid;
END;
";

pub(super) const DROP_PAIR_TRIGGER_SQL: &str = "
DROP TRIGGER IF EXISTS messages_pair_ai;
DROP TRIGGER IF EXISTS messages_pair_ad;
DROP TRIGGER IF EXISTS messages_pair_au_del;
DROP TRIGGER IF EXISTS messages_pair_au_ins;
DROP TRIGGER IF EXISTS messages_pair_au_rep;
";

pub(super) fn ensure_cjk_bigrams_column(conn: &Connection) -> rusqlite::Result<()> {
    let mut has_col = false;
    {
        let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == "cjk_bigrams" {
                has_col = true;
                break;
            }
        }
    }
    if !has_col {
        conn.execute_batch("ALTER TABLE messages ADD COLUMN cjk_bigrams TEXT;")?;
    }
    Ok(())
}

/// Puts the CJK pairs of message `rowid` into `pair_search` and returns its `cjk_bigrams` marker.
/// Call it in the transaction that writes the message; a row that may already have pairs must be
/// taken out first ([unindex_pairs]).
pub(super) fn index_pairs(
    conn: &Connection,
    rowid: i64,
    text: &str,
) -> rusqlite::Result<Option<&'static str>> {
    let terms = rules::pair_terms(text);
    if terms.is_empty() {
        return Ok(None);
    }
    conn.prepare_cached("INSERT INTO pair_search(rowid, terms) VALUES (?1, ?2)")?
        .execute(params![rowid, terms])?;
    Ok(Some(""))
}

pub(super) fn unindex_pairs(conn: &Connection, rowid: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM pair_search WHERE rowid = ?1")?
        .execute([rowid])?;
    Ok(())
}

pub fn parse_ms(rfc3339: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .ok()
        .map(|t| t.timestamp_millis())
}

pub fn parse_us(rfc3339: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .ok()
        .map(|t| t.timestamp_micros())
}

pub(super) fn status_text(status: &ThreadStatus) -> String {
    match serde_json::to_value(status) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "idle".to_owned(),
    }
}

pub(super) fn status_from(text: &str) -> ThreadStatus {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap_or(ThreadStatus::Idle)
}

pub(super) fn kind_text(kind: &ThreadKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "user".to_owned())
}

pub(super) fn kind_from(text: &str) -> ThreadKind {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap_or(ThreadKind::User)
}

/// A thread's row in `threads`.
pub(super) struct Row {
    pub(super) epoch: String,
    pub(super) indexed_seq: u64,
    pub(super) missing_to: u64,
    pub(super) meta_seq: u64,
}

pub(super) fn read_row(conn: &Connection, id: &str) -> SearchResult<Option<Row>> {
    Ok(conn
        .prepare_cached(
            "SELECT epoch, indexed_seq, missing_to, meta_seq FROM threads WHERE thread_id = ?1",
        )?
        .query_row([id], |r| {
            Ok(Row {
                epoch: r.get(0)?,
                indexed_seq: r.get::<_, i64>(1)? as u64,
                missing_to: r.get::<_, i64>(2)? as u64,
                meta_seq: r.get::<_, i64>(3)? as u64,
            })
        })
        .optional()?)
}

/// Write a thread's row; the card columns only from a card at least as new as the stored ones.
pub(super) fn write_row(
    conn: &Connection,
    card: &ThreadCard,
    indexed_seq: u64,
    missing_to: u64,
    old_meta_seq: Option<u64>,
) -> SearchResult<()> {
    let id = card.id.as_str();
    documents::queue::set_epoch(conn, id, card.epoch.as_str())?;
    if old_meta_seq.is_some_and(|seq| seq > card.applied_seq) {
        conn.prepare_cached(
            "UPDATE threads SET indexed_seq = max(indexed_seq, ?2), missing_to = ?3
             WHERE thread_id = ?1",
        )?
        .execute(params![id, indexed_seq as i64, missing_to as i64])?;
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO threads (thread_id, epoch, indexed_seq, missing_to, meta_seq, title,
           project_id, status, updated_at, updated_ms, archived, card_seq, updated_us, kind, side_chat)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT (thread_id) DO UPDATE SET epoch = excluded.epoch,
           indexed_seq = excluded.indexed_seq, missing_to = excluded.missing_to,
           meta_seq = excluded.meta_seq, title = excluded.title,
           project_id = excluded.project_id, status = excluded.status,
           updated_at = excluded.updated_at, updated_ms = excluded.updated_ms,
           updated_us = excluded.updated_us,
           archived = excluded.archived, card_seq = excluded.card_seq, kind = excluded.kind, side_chat = excluded.side_chat",
    )?
    .execute(params![
        id,
        card.epoch.as_str(),
        indexed_seq as i64,
        missing_to as i64,
        card.applied_seq as i64,
        card.title,
        card.project_id.as_ref().map(|p| p.as_str()),
        status_text(&card.status),
        card.updated_at,
        parse_ms(&card.updated_at).unwrap_or(0),
        card.archived_at.is_some(),
        card.card_seq as i64,
        parse_us(&card.updated_at).unwrap_or(0),
        kind_text(&card.kind),
        card.side_chat_of.is_some(),
    ])?;
    Ok(())
}
