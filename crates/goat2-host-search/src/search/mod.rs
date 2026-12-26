//! Host `search` module (lane P5-S): thread search over `<dataDir>/search.sqlite`, a cache beside
//! the card index (PRD part5/thread-actions.md section 5).
//!
//! - **What is found:** thread titles and finished messages: a person's input once it reached the
//!   engine (`run.started` / accepted `input.delivered`; a queued input is not yet a message and a
//!   cancelled one never is) and assistant messages that finished streaming. Tool output never.
//!   The text of PDF and Office files a message carries is found under that message ([documents]).
//! - **When it is indexed:** [SearchingStore] wraps the thread store; every create / append /
//!   delete hands its own lines (and the waiting inputs' texts read before it) to one indexer
//!   thread right after they are written, and never waits for the index or fails the write. A
//!   write that did not fit in the queue is read from its thread's log; a thread whose index
//!   write failed is retried a few times, then left behind. At start [SearchIndex::catch_up]
//!   compares each card's `appliedSeq` with the index
//!   and reads only the threads it is behind (lines the store wrote itself at open, a failed
//!   index write, a new epoch).
//! - **A new or emptied index** (first start, a deleted or unreadable file, [SearchIndex::rebuild])
//!   reads nothing at start. After the first cards frame went out, a background backfill
//!   ([backfill]) indexes the threads it lacks, most recently updated first, a few at a time, and
//!   pauses while host pressure is not ok; a restart resumes with the threads still missing.
//!   Meanwhile appends keep indexing, and results say `index_complete: false` with
//!   [Progress] (owner 2026-11-29).
//! - **How it matches:** GOAT v1's rules (`ThreadSearch.ts`, `069_ThreadMessageSearch.ts`,
//!   `paletteSearch.ts` at `916b5ccc1b2`, see [rules]): an FTS5 trigram table for tokens of three or
//!   more characters, a pair index for two-character Korean / Chinese / Japanese words,
//!   short tokens only narrowing, one best message per thread, threads newest
//!   first, 240-character snippets. A message's rowid is derived from its own time
//!   ([alloc_rowid]), so rowid order is message recency whichever path wrote the row (append,
//!   catch-up, backfill), which v1's newest-first limits rely on.

pub mod backfill;
pub mod documents;
pub mod embedding_fallback;
pub mod federated;
mod peer_scope;
mod query;
pub mod rules;
pub mod scope;
mod wrapper;

mod heal;
#[cfg(test)]
mod heal_tests;
#[cfg(test)]
mod peer_scope_tests;
#[cfg(test)]
mod scope_tests;
mod sqlite;
#[cfg(test)]
mod substring_tests;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::{
    Actor, DeliveryOutcome, LogEvent, LogLine, ProjectId, ThreadCard, ThreadId, ThreadKind,
    ThreadSearchSource, ThreadStatus, TurnItemBody,
};
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::store::{Appended, ThreadStore};
pub use backfill::{LoadPressure, Pressure, Step};
use documents::queue::enqueue;
use documents::source::{DocumentRef, attached, named};
use heal::META_DAMAGED;
#[cfg(test)]
use sqlite::is_trigram_table;
use sqlite::{
    AUTO_VACUUM_MIGRATION_MAX_BYTES, META_AUTO_VACUUM_MIGRATION_ATTEMPTED,
    SEARCH_MAINTENANCE_WRITE_INTERVAL, SQLITE_BUSY_TIMEOUT_MS, SQLITE_INCREMENTAL_VACUUM_PAGES,
    SQLITE_WAL_AUTOCHECKPOINT_PAGES, configure_auto_vacuum, configure_connection, maintain_sqlite,
    message_tokenizer_ok,
};
pub use sqlite::{
    PERIODIC_COMPACT_BUDGET, PERIODIC_COMPACT_IDLE_QUIET, PERIODIC_COMPACT_INTERVAL,
    PERIODIC_COMPACT_RETRY_BACKOFF, SearchStorageCompaction,
};
pub use wrapper::{SearchingStore, catch_up_at_start, run_search};

/// The index file in the data dir.
pub const FILE_NAME: &str = "search.sqlite";
/// Bumped when the tables change; another value recreates the file (it is a cache).
const SCHEMA_VERSION: &str = "8";

const SCHEMA: &str = "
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

/// Triggers that take a row's pair terms out of `pair_search` when the message goes or is no longer
/// indexed. Terms go in through [index_pairs] only: `pair_search` holds the one copy, and
/// `messages.cjk_bigrams` is an empty marker for "has pairs". The insert triggers of earlier builds
/// copied the terms from that column (and would index the empty marker), so every open drops them.
const PAIR_TRIGGER_SCHEMA: &str = "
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

const DROP_PAIR_TRIGGER_SQL: &str = "
DROP TRIGGER IF EXISTS messages_pair_ai;
DROP TRIGGER IF EXISTS messages_pair_ad;
DROP TRIGGER IF EXISTS messages_pair_au_del;
DROP TRIGGER IF EXISTS messages_pair_au_ins;
DROP TRIGGER IF EXISTS messages_pair_au_rep;
";

fn ensure_cjk_bigrams_column(conn: &Connection) -> rusqlite::Result<()> {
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
    conn.execute(
        "INSERT INTO pair_search(rowid, terms) VALUES (?1, ?2)",
        params![rowid, terms],
    )?;
    Ok(Some(""))
}

fn unindex_pairs(conn: &Connection, rowid: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM pair_search WHERE rowid = ?1", [rowid])?;
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("search index: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("search index: migration preflight: {0}")]
    MigrationPreflight(#[from] goat2_thread_store::sqlite_space::MigrationPreflightError),
    #[error("search index: storage compaction already in progress")]
    CompactionInProgress,
    #[error("search index: WAL size: {0}")]
    WalSize(#[from] std::io::Error),
    #[error("search index: thread store: {0}")]
    Store(String),
    #[error("search index: schema {0} is not {SCHEMA_VERSION}")]
    Schema(String),
}

pub type SearchResult<T> = Result<T, SearchError>;

fn store_err(e: impl std::fmt::Display) -> SearchError {
    SearchError::Store(e.to_string())
}

/// A search (v1 `ThreadMatchQuery` / `goat_thread_search` filters on one machine).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchRequest {
    pub query: String,
    /// A person reads the answer. Otherwise another machine leaves out chats that hold Google
    /// Workspace data.
    pub for_person: bool,
    /// Only threads in these projects (v1 `projectIds`); None searches every project.
    pub project_ids: Option<Vec<ProjectId>>,
    pub include_archived: bool,
    /// Titles only, no message search (v1 `titlesOnly`).
    pub titles_only: bool,
    /// Only threads with one of these kinds; None searches every kind (applied in SQL before limit).
    pub kinds: Option<Vec<ThreadKind>>,
    /// When true, exclude side-chat threads in SQL before limit.
    pub exclude_side_chats: bool,
    /// Only threads with one of these card statuses.
    pub statuses: Option<Vec<ThreadStatus>>,
    /// RFC 3339 bounds on the thread's last update: `>= after`, `< before`.
    pub updated_after: Option<String>,
    pub updated_before: Option<String>,
    /// Threads the caller already lists, left out before the limits.
    pub exclude: Vec<ThreadId>,
    /// Optional targeted peer host ids to retry (skips local + other peers when `Some`).
    pub hosts: Option<Vec<String>>,
    /// Page size (v1 default 50, at most 50 over MCP).
    pub limit: usize,
    pub offset: usize,
    /// Only these threads (a `thread` or `subtree` search, see [scope]); None searches every
    /// thread, an empty list none.
    pub thread_ids: Option<Vec<ThreadId>>,
    /// RFC 3339 bounds on the message's own time: `>= message_after`, `< message_before`.
    pub message_after: Option<String>,
    pub message_before: Option<String>,
    /// Only messages by these roles.
    pub roles: Option<Vec<MessageRole>>,
    /// Hits kept per thread: 0 or 1 is v1's one best hit per thread, threads newest first; more keeps
    /// up to that many best hits of each thread, newest message first.
    pub hits_per_thread: usize,
    /// Messages returned on each side of a message hit, at most [CONTEXT_MAX] (0: none).
    pub context: usize,
    /// A `thread` / `subtree` search of another machine: the root it starts at, resolved there
    /// against that machine's cards ([scope::resolve_scope_root]). Never set for a local search.
    pub scope_root: Option<scope::ScopeRoot>,
}

/// At most this many neighbouring messages on each side of a hit.
pub const CONTEXT_MAX: usize = 3;
/// At most this many hits of one thread.
pub const HITS_PER_THREAD_MAX: usize = 20;
/// A neighbouring message's text is cut to this many characters.
pub const CONTEXT_TEXT_CHARS: usize = 160;

impl SearchRequest {
    /// A message filter (time or role) is set: titles are not matched, only messages.
    pub fn filters_messages(&self) -> bool {
        self.message_after.is_some() || self.message_before.is_some() || self.roles.is_some()
    }

    /// The request uses what `/mesh/search` (`search_threads/1`) cannot carry: thread ids of this
    /// machine, message filters, several hits per thread or context. Such a search never fans out,
    /// since an older peer would ignore the fields and answer a wider search.
    pub fn local_only(&self) -> bool {
        self.thread_ids.is_some()
            || self.scope_root.is_some()
            || self.filters_messages()
            || self.hits_per_thread > 1
            || self.context > 0
    }

    /// Only a peer that advertises `search_threads.scoped/1` may answer this request: it has a scope
    /// root, a message filter, several hits per thread or context, which an older peer would drop
    /// and answer a wider search.
    pub fn needs_scoped_peer(&self) -> bool {
        self.local_only()
    }
}

/// Who wrote an indexed message (tool output is never indexed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageRole {
    User,
    Assistant,
}

impl MessageRole {
    /// The `messages.role` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// A message next to a hit in its thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMessage {
    pub message_id: String,
    pub role: MessageRole,
    pub created_at: String,
    /// The start of the message, at most [CONTEXT_TEXT_CHARS] characters on one line.
    pub text: String,
}

/// The messages before and after a hit, oldest first on each side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatchContext {
    pub before: Vec<ContextMessage>,
    pub after: Vec<ContextMessage>,
}

/// One matching thread.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchMatch {
    pub thread_id: ThreadId,
    pub project_id: Option<ProjectId>,
    pub title: String,
    pub status: ThreadStatus,
    pub updated_at: String,
    pub archived: bool,
    /// A finished message that matched, else the title.
    pub source: ThreadSearchSource,
    pub snippet: String,
    /// The matched message (an input id for a person's message, else the assistant message id).
    pub message_id: Option<String>,
    pub message_created_at: Option<String>,
    /// An answer's run (message ids can repeat across runs in older ACP logs); None for a
    /// person's message or a title.
    pub run_id: Option<String>,
    /// Remote machine/host identity for federated peer hits; `None` for local hits.
    pub host: Option<String>,
    pub host_name: Option<String>,
    pub kind: Option<ThreadKind>,
    pub side_chat: Option<bool>,
    /// The hit's neighbouring messages, when the request asked for context.
    pub context: Option<MatchContext>,
}

/// How far the backfill of an incomplete index got, for "Indexing 120 of 980 threads".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub indexed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResults {
    pub matches: Vec<SearchMatch>,
    /// Matching threads considered (at most 1,000, v1 `MATCH_SCAN_LIMIT`).
    pub total: usize,
    /// More matched than the limits let through; narrow the filters.
    pub truncated: bool,
    /// Offset of the next page.
    pub next_offset: Option<usize>,
    /// False while the backfill still lacks threads: the matches may miss them.
    pub index_complete: bool,
    /// Set while the index is incomplete.
    pub progress: Option<Progress>,
    /// Non-fatal warnings from remote peers (timeout, unsupported capability, or error).
    pub peer_warnings: Vec<String>,
    /// Structured remote machines that did not answer (`offline` or `timed_out`).
    pub unavailable_hosts: Vec<goat2_contracts::UnavailableSearchHost>,
    /// Peers were connected but not asked, because the request is [SearchRequest::local_only]:
    /// the matches are this machine's only.
    pub local_only: bool,
}

/// What a start-up catch-up did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub threads: usize,
    /// Threads read from their folders.
    pub read: usize,
    /// Index rows of threads that no longer exist, removed.
    pub removed: usize,
    /// Threads an incomplete index lacks, left for the backfill.
    pub not_indexed: usize,
    pub failed: usize,
    pub millis: u64,
}

/// The search index file.
pub struct SearchIndex {
    path: PathBuf,
    pub write: Mutex<Connection>,
    /// Serializes explicit requests across individual writer lock acquisitions.
    compaction: Mutex<()>,
    /// Searches read on their own connection, so an append never waits behind a query (WAL).
    read: Mutex<Connection>,
    /// Mirrors meta `complete`.
    complete: AtomicBool,
    pairs_complete: AtomicBool,
    /// Rows may still hold a second copy of their pair terms (an index an earlier build wrote).
    pair_text_pending: AtomicBool,
    backfill: Mutex<backfill::State>,
    /// The background backfill: stop flag, its wake-up and its thread, joined at host shutdown.
    stop: Arc<AtomicBool>,
    /// A write already reported damage since this file was opened ([SearchIndex::heal_after]).
    damage_met: AtomicBool,
    wake: (Mutex<()>, std::sync::Condvar),
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Bumped (under the write lock) when a rebuild empties the index, so a backfill pass that
    /// started before it never marks the emptied index complete.
    generation: std::sync::atomic::AtomicU64,
    /// Held by every backfill consumer for its whole step, and by a rebuild from emptying the
    /// index to its end: one consumer at a time, so a rebuild never ends while the background
    /// worker still holds a thread it took.
    pass: Mutex<()>,
    /// Optional peer search client for multi-machine fan-out (set once by Host::set_search or tests).
    peer_search: std::sync::OnceLock<Arc<dyn federated::PeerSearchClient>>,
    /// Counts mutating index operations between best-effort incremental vacuum + WAL checkpoints.
    writes_since_maintenance: AtomicU64,
    /// Unix seconds of the most recent index write (for periodic compaction idle gating).
    last_index_write_at: AtomicU64,
    /// Cached Unix seconds of the last completed storage compaction (`meta.last_compacted_at`).
    last_compacted_at: AtomicU64,
    /// Unix seconds of the most recent periodic compaction attempt (retry backoff when incomplete).
    last_periodic_attempt: AtomicU64,
    /// One flag per FTS table. The idle indexer stops probing a table after a no-op.
    merge_pending: [AtomicBool; sqlite::FTS_TABLES],
    /// True when a pre-existing DB opened with `auto_vacuum != INCREMENTAL` and has not yet had
    /// a one-time background migration attempt recorded in `meta`.
    needs_auto_vacuum_migration: AtomicBool,
    /// Index writes [SearchingStore] handed to its indexer, and how many it finished: a search
    /// waits (bounded) for the writes made before it.
    handoff: Handoff,
    /// The documents messages carry and the thread that reads them.
    documents: documents::queue::Documents,
}

/// How long a search waits for index writes handed off before it (a held index lock, a burst).
const SEARCH_WAITS_FOR_WRITES: Duration = Duration::from_secs(2);

/// Tickets of the index writes handed to the indexer thread.
#[derive(Default)]
struct Handoff {
    /// The last ticket taken: every write takes one before its job is queued.
    issued: AtomicU64,
    tickets: Mutex<Tickets>,
    finished: std::sync::Condvar,
}

#[derive(Default)]
struct Tickets {
    /// Every ticket up to here is done (applied, or tried and left to a retry or the next start).
    done_to: u64,
    /// Done tickets above a gap (one still being indexed).
    done_above: std::collections::BTreeSet<u64>,
    /// No indexer runs: nothing to wait for.
    closed: bool,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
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

fn status_text(status: &ThreadStatus) -> String {
    match serde_json::to_value(status) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "idle".to_owned(),
    }
}

fn status_from(text: &str) -> ThreadStatus {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap_or(ThreadStatus::Idle)
}

fn kind_text(kind: &ThreadKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "user".to_owned())
}

fn kind_from(text: &str) -> ThreadKind {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap_or(ThreadKind::User)
}

/// A thread's row in `threads`.
struct Row {
    epoch: String,
    indexed_seq: u64,
    missing_to: u64,
    meta_seq: u64,
}

fn read_row(conn: &Connection, id: &str) -> SearchResult<Option<Row>> {
    Ok(conn
        .query_row(
            "SELECT epoch, indexed_seq, missing_to, meta_seq FROM threads WHERE thread_id = ?1",
            [id],
            |r| {
                Ok(Row {
                    epoch: r.get(0)?,
                    indexed_seq: r.get::<_, i64>(1)? as u64,
                    missing_to: r.get::<_, i64>(2)? as u64,
                    meta_seq: r.get::<_, i64>(3)? as u64,
                })
            },
        )
        .optional()?)
}

/// Write a thread's row; the card columns only from a card at least as new as the stored ones.
fn write_row(
    conn: &Connection,
    card: &ThreadCard,
    indexed_seq: u64,
    missing_to: u64,
    old_meta_seq: Option<u64>,
) -> SearchResult<()> {
    let id = card.id.as_str();
    documents::queue::set_epoch(conn, id, card.epoch.as_str())?;
    if old_meta_seq.is_some_and(|seq| seq > card.applied_seq) {
        conn.execute(
            "UPDATE threads SET indexed_seq = max(indexed_seq, ?2), missing_to = ?3
             WHERE thread_id = ?1",
            params![id, indexed_seq as i64, missing_to as i64],
        )?;
        return Ok(());
    }
    conn.execute(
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
        params![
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
        ],
    )?;
    Ok(())
}

fn migrate_auto_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    let mode: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if mode == 2
        || conn
            .prepare("SELECT 1 FROM meta WHERE key = ?1")?
            .exists([META_AUTO_VACUUM_MIGRATION_ATTEMPTED])?
    {
        return Ok(());
    }
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    let too_large = db_bytes > AUTO_VACUUM_MIGRATION_MAX_BYTES;
    if too_large {
        tracing::info!(
            db_bytes,
            max_bytes = AUTO_VACUUM_MIGRATION_MAX_BYTES,
            "skipping search index auto_vacuum VACUUM migration above size cap"
        );
    }
    let result = if too_large {
        Ok(())
    } else {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .and_then(|()| conn.execute_batch("VACUUM;"))
    };
    // A caller's time limit must not consume the one background attempt.
    if !matches!(&result, Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted))
    {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [
                META_AUTO_VACUUM_MIGRATION_ATTEMPTED,
                if too_large { "skipped_size" } else { "1" },
            ],
        )?;
    }
    result
}

impl SearchIndex {
    /// Open `<data_dir>/search.sqlite`; an unreadable file or another schema is recreated empty
    /// (a cache), which leaves it incomplete until the backfill fills it. Enforces the default
    /// `32 GiB` migration preflight threshold before destructive recreation.
    pub fn open(data_dir: &Path) -> SearchResult<Arc<Self>> {
        Self::open_with_migration_preflight_limit(
            data_dir,
            goat2_thread_store::sqlite_space::DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES,
        )
    }

    /// Open `<data_dir>/search.sqlite`, failing closed before destructive recreation when the
    /// existing database + WAL meets or exceeds `max_migration_bytes`.
    pub fn open_with_migration_preflight_limit(
        data_dir: &Path,
        max_migration_bytes: u64,
    ) -> SearchResult<Arc<Self>> {
        let path = data_dir.join(FILE_NAME);
        match Self::open_path(&path) {
            Ok(index) => Ok(Arc::new(index)),
            Err(why) => {
                goat2_thread_store::sqlite_space::check_migration_preflight(
                    &path,
                    max_migration_bytes,
                )?;
                tracing::warn!(%why, "search index unreadable, recreating it");
                for suffix in ["", "-wal", "-shm"] {
                    let mut name = path.clone().into_os_string();
                    name.push(suffix);
                    let _ = std::fs::remove_file(PathBuf::from(name));
                }
                Ok(Arc::new(Self::open_path(&path)?))
            }
        }
    }

    fn open_path(path: &Path) -> SearchResult<Self> {
        let write = Connection::open(path)?;
        write.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
        let journal = Journal::prepare(&write, "search")?;
        let legacy_auto_vacuum = configure_auto_vacuum(&write)?;
        // A cache: a crash may lose the last writes, and the catch-up at the next start repairs
        // them from appliedSeq. No fsync on the append path of a local file.
        journal.apply(&write, "OFF")?;
        write.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        // A backfill burst or an FTS optimize can grow the WAL far past the autocheckpoint size;
        // the next checkpoint cuts the file back to this limit instead of keeping it.
        write.pragma_update(
            None,
            "journal_size_limit",
            goat2_thread_store::sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
        )?;
        configure_connection(&write)?;
        // A file that has the meta table but lost another table is not trusted: recreating
        // only the lost table would leave `complete` set over an empty one.
        let tables: HashSet<String> = {
            let mut stmt = write.prepare("SELECT name FROM sqlite_master")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        if tables.contains("meta")
            && ["threads", "messages", "message_search"]
                .iter()
                .any(|t| !tables.contains(*t))
        {
            return Err(SearchError::Schema("a table is missing".into()));
        }
        // An earlier run found damage it could not repair in place ([SearchIndex::heal]).
        if tables.contains("meta")
            && write
                .prepare("SELECT 1 FROM meta WHERE key = ?1")?
                .exists([META_DAMAGED])?
        {
            return Err(SearchError::Schema("the text index is damaged".into()));
        }
        // Substring and Korean / Chinese / Japanese search rely on the trigram tokenizer; a
        // message table written with another one (an older index, a hand-made file) answers
        // whole words only, so it is recreated whatever its schema label says.
        if !message_tokenizer_ok(&write)? {
            return Err(SearchError::Schema(
                "message_search is not a trigram table".into(),
            ));
        }
        let existing = tables.contains("meta");
        let pair_table_exists = tables.contains("pair_search");
        write.execute_batch("BEGIN IMMEDIATE")?;
        write.execute_batch(SCHEMA)?;
        write.execute_batch(documents::queue::SCHEMA)?;
        // A missing derived table is rebuilt from messages, without reading thread bodies.
        if existing && !pair_table_exists {
            write.execute(
                "DELETE FROM meta WHERE key IN ('pairs_complete', 'pairs_cursor')",
                [],
            )?;
        }
        if !existing {
            documents::queue::mark_new_index(&write)?;
            write.execute(
                "INSERT INTO meta (key, value) VALUES ('pairs_complete', '1')",
                [],
            )?;
        }
        let version: Option<String> = write
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match version.as_deref() {
            Some(SCHEMA_VERSION) => {
                ensure_cjk_bigrams_column(&write)?;
                write.execute_batch(DROP_PAIR_TRIGGER_SQL)?;
                if existing && !pair_table_exists {
                    write.execute(
                        "UPDATE messages SET cjk_bigrams = NULL WHERE cjk_bigrams IS NOT NULL",
                        [],
                    )?;
                }
                write.execute_batch(PAIR_TRIGGER_SCHEMA)?;
            }
            Some("5") | Some("7") => {
                ensure_cjk_bigrams_column(&write)?;
                write.execute_batch(DROP_PAIR_TRIGGER_SQL)?;
                write.execute(
                    "INSERT INTO pair_search(pair_search) VALUES ('delete-all')",
                    [],
                )?;
                write.execute(
                    "UPDATE messages SET cjk_bigrams = NULL WHERE cjk_bigrams IS NOT NULL",
                    [],
                )?;
                write.execute_batch(PAIR_TRIGGER_SCHEMA)?;
                write.execute(
                    "UPDATE meta SET value = ?1 WHERE key = 'schema'",
                    [SCHEMA_VERSION],
                )?;
                write.execute(
                    "DELETE FROM meta WHERE key IN ('pairs_complete', 'pairs_cursor')",
                    [],
                )?;
            }
            Some(other) => return Err(SearchError::Schema(other.to_owned())),
            None => {
                write.execute_batch(PAIR_TRIGGER_SCHEMA)?;
                write.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema', ?1), ('complete', '0')",
                    [SCHEMA_VERSION],
                )?;
            }
        }
        write.execute_batch("COMMIT")?;
        let pairs_complete: bool = write.query_row(
            "SELECT coalesce((SELECT value = '1' FROM meta WHERE key = 'pairs_complete'), 0)",
            [],
            |r| r.get(0),
        )?;
        let complete: Option<String> = write
            .query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let last_compacted_at: u64 = write
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [sqlite::META_LAST_COMPACTED_AT],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let migration_attempted: Option<String> = if legacy_auto_vacuum {
            write
                .query_row(
                    "SELECT value FROM meta WHERE key = ?1",
                    [META_AUTO_VACUUM_MIGRATION_ATTEMPTED],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            None
        };
        let needs_auto_vacuum_migration = legacy_auto_vacuum && migration_attempted.is_none();
        let read = Connection::open(path)?;
        read.busy_timeout(std::time::Duration::from_secs(5))?;
        read.pragma_update(
            None,
            "journal_size_limit",
            goat2_thread_store::sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
        )?;
        configure_connection(&read)?;
        Ok(Self {
            path: path.to_owned(),
            write: Mutex::new(write),
            compaction: Mutex::new(()),
            read: Mutex::new(read),
            complete: AtomicBool::new(complete.as_deref() == Some("1")),
            pairs_complete: AtomicBool::new(pairs_complete),
            pair_text_pending: AtomicBool::new(existing),
            backfill: Mutex::new(backfill::State::default()),
            stop: Arc::default(),
            damage_met: AtomicBool::new(false),
            wake: (Mutex::new(()), std::sync::Condvar::new()),
            worker: Mutex::new(None),
            generation: AtomicU64::new(0),
            pass: Mutex::new(()),
            writes_since_maintenance: AtomicU64::new(0),
            last_index_write_at: AtomicU64::new(0),
            last_compacted_at: AtomicU64::new(last_compacted_at),
            last_periodic_attempt: AtomicU64::new(0),
            merge_pending: std::array::from_fn(|_| AtomicBool::new(existing)),
            needs_auto_vacuum_migration: AtomicBool::new(needs_auto_vacuum_migration),
            handoff: Handoff::default(),
            documents: documents::queue::Documents::default(),
            peer_search: std::sync::OnceLock::new(),
        })
    }

    /// Attaches a peer search client for multi-machine fan-out (set once).
    pub fn set_peer_search(&self, client: Arc<dyn federated::PeerSearchClient>) {
        let _ = self.peer_search.set(client);
    }

    /// Returns the attached peer search client, if any.
    pub fn peer_search_client(&self) -> Option<Arc<dyn federated::PeerSearchClient>> {
        self.peer_search.get().cloned()
    }

    /// True if a pre-existing DB needs a one-time background migration to `auto_vacuum = INCREMENTAL`.
    pub fn needs_auto_vacuum_migration(&self) -> bool {
        self.needs_auto_vacuum_migration.load(Ordering::SeqCst)
    }

    /// One-time background migration for pre-existing `search.sqlite` databases created with
    /// `auto_vacuum = NONE`. Records an attempt marker in `meta` so errors never retry endlessly,
    /// and skips databases larger than 256 MiB.
    pub fn migrate_auto_vacuum_if_needed(&self) {
        let conn = lock(&self.write);
        if let Err(why) = self.migrate_auto_vacuum_locked(&conn) {
            tracing::warn!(%why, "search index auto_vacuum migration failed");
        }
    }

    fn migrate_auto_vacuum_locked(&self, conn: &Connection) -> rusqlite::Result<()> {
        let result = migrate_auto_vacuum(conn);
        if !matches!(&result, Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted))
        {
            self.needs_auto_vacuum_migration
                .store(false, Ordering::SeqCst);
        }
        result
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or blocks concurrent readers.
    pub fn maintain(&self, truncate: bool) {
        let conn = lock(&self.write);
        self.schedule_merges();
        self.merge_step(&conn);
        maintain_sqlite(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    pub(super) fn maybe_maintain_locked(&self, conn: &Connection) {
        self.note_index_write();
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= SEARCH_MAINTENANCE_WRITE_INTERVAL {
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
            // The indexer runs the FTS work only once its queue goes quiet.
            self.schedule_merges();
            maintain_sqlite(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether every thread is in the index.
    pub fn is_complete(&self) -> bool {
        self.complete.load(Ordering::SeqCst)
    }

    fn pairs_complete(&self) -> bool {
        self.pairs_complete.load(Ordering::SeqCst)
    }

    /// One bounded transaction, resumable even when messages are concurrently written.
    fn migrate_pairs_batch(&self, batch: usize) -> SearchResult<bool> {
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        let cursor: Option<i64> = tx
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'pairs_cursor'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let (count, last, bytes) = {
            let mut stmt = tx.prepare("SELECT rowid, text, indexed FROM messages WHERE rowid >= ?1 ORDER BY rowid LIMIT ?2")?;
            let start = cursor.map(|n| n.saturating_add(1)).unwrap_or(i64::MIN);
            let mut rows = stmt.query(params![start, batch as i64])?;
            let mut count = 0;
            let mut last = None;
            let mut bytes = 0usize;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let text: String = row.get(1)?;
                let indexed: bool = row.get(2)?;
                let normalized: String =
                    unicode_normalization::UnicodeNormalization::nfc(text.as_str()).collect();
                if normalized != text {
                    tx.execute(
                        "UPDATE messages SET text = ?2 WHERE rowid = ?1",
                        params![rowid, normalized],
                    )?;
                    if indexed {
                        tx.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])?;
                        tx.execute(
                            "INSERT INTO message_search(rowid, text) VALUES (?1, ?2)",
                            params![rowid, normalized],
                        )?;
                    }
                }
                if indexed {
                    // A live append can have indexed this row before the migration reached it.
                    unindex_pairs(&tx, rowid)?;
                    let bigrams = index_pairs(&tx, rowid, &normalized)?;
                    tx.execute(
                        "UPDATE messages SET cjk_bigrams = ?2 WHERE rowid = ?1",
                        params![rowid, bigrams],
                    )?;
                }
                count += 1;
                last = Some(rowid);
                bytes = bytes.saturating_add(text.len());
                if bytes >= 1024 * 1024 {
                    break;
                }
            }
            (count, last, bytes)
        };
        let done = last == Some(i64::MAX) || (count < batch && bytes < 1024 * 1024);
        if done {
            tx.execute("INSERT INTO meta(key,value) VALUES('pairs_complete','1') ON CONFLICT(key) DO UPDATE SET value='1'", [])?;
            tx.execute("DELETE FROM meta WHERE key='pairs_cursor'", [])?;
        } else if let Some(rowid) = last {
            tx.execute("INSERT INTO meta(key,value) VALUES('pairs_cursor',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [rowid.to_string()])?;
        }
        tx.commit()?;
        if done {
            self.pairs_complete.store(true, Ordering::SeqCst);
        }
        Ok(done)
    }

    /// Whether the background pass still has to look for second copies of pair terms. True after
    /// every open of an existing file: a build before this one can have written some meanwhile.
    fn pair_text_pending(&self) -> bool {
        self.pair_text_pending.load(Ordering::SeqCst)
    }

    /// Clears the second copy of the pair terms of up to `batch` rows after `cursor`, in one
    /// transaction. `pair_search` keeps its terms: no trigger fires on this change. Returns the
    /// last row changed, None when none is left.
    fn clear_pair_text_batch(&self, cursor: i64, batch: usize) -> SearchResult<Option<i64>> {
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        let rowids: Vec<i64> = tx
            .prepare(
                "SELECT rowid FROM messages WHERE rowid > ?1 AND cjk_bigrams <> ''
                 ORDER BY rowid LIMIT ?2",
            )?
            .query_map(params![cursor, batch as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for rowid in &rowids {
            tx.execute(
                "UPDATE messages SET cjk_bigrams = '' WHERE rowid = ?1",
                [rowid],
            )?;
        }
        tx.commit()?;
        Ok(rowids.last().copied())
    }

    /// A write's ticket, taken before its job is queued.
    pub(crate) fn handoff_ticket(&self) -> u64 {
        self.handoff.issued.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// These handed-off writes are done: in the index, or tried and left to a retry.
    pub(crate) fn handoff_done(&self, tickets: impl IntoIterator<Item = u64>) {
        let mut guard = lock(&self.handoff.tickets);
        let state = &mut *guard;
        for ticket in tickets {
            if ticket > state.done_to {
                state.done_above.insert(ticket);
            }
        }
        while state.done_above.remove(&(state.done_to + 1)) {
            state.done_to += 1;
        }
        drop(guard);
        self.handoff.finished.notify_all();
    }

    /// An indexer started: tickets from before it are not waited for.
    pub(crate) fn handoff_open(&self) {
        let mut guard = lock(&self.handoff.tickets);
        let state = &mut *guard;
        state.done_to = state
            .done_to
            .max(self.handoff.issued.load(Ordering::SeqCst));
        state.done_above.retain(|ticket| *ticket > state.done_to);
        state.closed = false;
    }

    /// The indexer ended (a stop or a panic): searches stop waiting for writes it will not index.
    pub(crate) fn handoff_close(&self) {
        let mut guard = lock(&self.handoff.tickets);
        let state = &mut *guard;
        state.closed = true;
        state.done_to = state
            .done_to
            .max(self.handoff.issued.load(Ordering::SeqCst));
        state.done_above.clear();
        drop(guard);
        self.handoff.finished.notify_all();
    }

    /// Waits up to `timeout` until every index write handed off before this call is done (in
    /// order: a later write finishing first does not count for an earlier one); false when it
    /// timed out or no indexer runs. Store writes never wait for the index; a search does,
    /// briefly.
    pub fn wait_indexed(&self, timeout: Duration) -> bool {
        let target = self.handoff.issued.load(Ordering::SeqCst);
        let state = lock(&self.handoff.tickets);
        let (state, _) = self
            .handoff
            .finished
            .wait_timeout_while(state, timeout, |state| {
                !state.closed && state.done_to < target
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !state.closed && state.done_to >= target
    }

    fn mark_complete(&self, conn: &Connection, complete: bool) -> SearchResult<()> {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('complete', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [if complete { "1" } else { "0" }],
        )?;
        self.complete.store(complete, Ordering::SeqCst);
        if complete {
            self.documents.wake();
        }
        Ok(())
    }

    /// Index what an append wrote. Never fails the append (`goat.jsonl` is the source): an error
    /// is logged and the thread stays behind until the next append or start catches it up.
    pub fn appended(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        appended: &Appended,
        delivered: &Delivered,
    ) {
        if let Err(why) = self.apply(store, id, &appended.card, Some(&appended.lines), delivered) {
            tracing::warn!(thread = %id, %why, "search index write failed");
        }
    }

    /// Bring one thread's rows up to its card: `lines` are the lines just written (None reads
    /// every line after what the index holds). Everything that reads the store (a gap, a blob)
    /// happens without the index lock, which appends of every thread share; a gap found under the
    /// lock is read after releasing it, then the write is tried again.
    fn apply(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        card: &ThreadCard,
        lines: Option<&[LogLine]>,
        delivered: &Delivered,
    ) -> SearchResult<usize> {
        let mut prepared: Option<Vec<Prepared>> = match lines {
            Some(lines) => Some(prepare(store, id, lines, delivered)?),
            None => None,
        };
        // Set when `prepared` is this function's own read of every line after that seq: it is
        // whole even where its seqs skip (lines of event types this build does not know).
        let mut read_from: Option<u64> = None;
        for _ in 0..APPLY_ATTEMPTS {
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            // Checked against the live thread under the index lock, which a delete's
            // [SearchIndex::remove] also takes after the store deleted the thread: a write racing
            // a delete never leaves its rows behind, a delayed write of an older epoch (deleted and
            // made again under the same id) changes nothing, and an unreadable thread is an error.
            // The card columns are written from the live card (same epoch, the newest).
            let live = match store.card_checked(id).map_err(store_err)? {
                None => {
                    delete_thread_rows(&tx, id.as_str())?;
                    tx.commit()?;
                    return Ok(0);
                }
                Some(live) if live.epoch != card.epoch => return Ok(0),
                Some(live) => live,
            };
            let mut row = read_row(&tx, id.as_str())?;
            if row.as_ref().is_some_and(|r| r.epoch != card.epoch.as_str()) {
                // The thread was made again under the same id: its old rows go.
                delete_thread_rows(&tx, id.as_str())?;
                row = None;
            }
            let first = prepared.as_ref().and_then(|p| p.first()).map(|p| p.seq);
            let from = row.as_ref().map_or(0, |r| r.indexed_seq);
            let whole = read_from == Some(from);
            let missing_to = match (&row, &prepared) {
                (Some(r), Some(_)) if whole || first.is_none_or(|f| f <= r.indexed_seq + 1) => {
                    Some(r.missing_to)
                }
                (Some(r), _) if card.applied_seq <= r.indexed_seq => {
                    prepared = Some(Vec::new());
                    Some(r.missing_to)
                }
                (None, Some(_)) if whole || first.is_none_or(|f| f <= 1) => Some(0),
                // A thread the backfill has not reached: index what was written now, and leave
                // the lines before it to the backfill (no body read on the append path).
                (None, Some(_)) if !self.is_complete() => {
                    Some(first.unwrap_or(1).saturating_sub(1))
                }
                _ => None,
            };
            let Some(missing_to) = missing_to else {
                drop(tx);
                drop(conn);
                let lines = store.read_after(id, from).map_err(store_err)?;
                prepared = Some(prepare(store, id, &lines, delivered)?);
                read_from = Some(from);
                continue;
            };
            let mut indexed_seq = from;
            let mut count = 0;
            for item in prepared.take().unwrap_or_default() {
                if item.seq <= from {
                    continue;
                }
                apply_ops(&tx, id.as_str(), &item.at, &item.ops)?;
                indexed_seq = item.seq;
                count += 1;
            }
            // A whole read covered the card's lines, skipped ones included.
            if whole {
                indexed_seq = indexed_seq.max(card.applied_seq);
            }
            write_row(&tx, &live, indexed_seq, missing_to, row.map(|r| r.meta_seq))?;
            tx.commit()?;
            self.documents.wake_for(&conn);
            self.maybe_maintain_locked(&conn);
            return Ok(count);
        }
        Err(SearchError::Store(format!(
            "thread {id} kept changing while it was indexed"
        )))
    }

    /// Drop a deleted thread's rows.
    pub fn remove(&self, id: &ThreadId) {
        let conn = lock(&self.write);
        if let Err(why) = delete_thread_rows(&conn, id.as_str()) {
            tracing::warn!(thread = %id, %why, "search index delete failed");
        } else {
            self.maybe_maintain_locked(&conn);
        }
    }

    /// Replace every row of a thread by what its log says now, after a purge rewrote the log.
    pub(crate) fn replace_thread(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
    ) -> SearchResult<()> {
        delete_thread_rows(&lock(&self.write), id.as_str())?;
        self.reconcile_thread(store, id, 0)
    }

    /// Clear what deleted rows left in the file: a contentless FTS table keeps their terms until
    /// its segments merge, and SQLite keeps their pages. False when a reader kept the database busy.
    pub(crate) fn scrub(&self) -> SearchResult<bool> {
        let conn = lock(&self.write);
        conn.execute_batch(
            "INSERT INTO message_search(message_search) VALUES ('optimize');
             INSERT INTO pair_search(pair_search) VALUES ('optimize');",
        )?;
        conn.execute_batch(documents::queue::OPTIMIZE)?;
        conn.execute_batch("VACUUM;")?;
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        Ok(busy == 0)
    }

    /// Drop a deleted thread's rows unless the thread exists again: checked under the index lock,
    /// so a late delete never removes the rows of a thread made again under the same id. True
    /// when the rows went.
    pub(crate) fn remove_if_gone(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
    ) -> SearchResult<bool> {
        let conn = lock(&self.write);
        if store.card_checked(id).map_err(store_err)?.is_some() {
            return Ok(false);
        }
        delete_thread_rows(&conn, id.as_str())?;
        self.maybe_maintain_locked(&conn);
        Ok(true)
    }

    /// Bring one thread's rows up to its log from the lines after `after` (a write the indexer
    /// did not get, or a retry): only this thread is read, from there on (a gap before it is read
    /// as on the append path; a thread an incomplete index lacks keeps the lines before it for
    /// the backfill). A thread that is gone loses its rows.
    pub(crate) fn reconcile_thread(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        after: u64,
    ) -> SearchResult<()> {
        let Some(card) = store.card_checked(id).map_err(store_err)? else {
            self.remove_if_gone(store, id)?;
            return Ok(());
        };
        let lines = store.read_after(id, after).map_err(store_err)?;
        self.apply(store, id, &card, Some(&lines), &Delivered::new())
            .map(|_| ())
    }

    /// Start-up catch-up: compare each card's `appliedSeq` with the index and read only threads
    /// the index is behind; rows of threads that are gone are removed. Reads no thread an
    /// up-to-date index holds, and none the index lacks while it is incomplete (the backfill's).
    pub fn catch_up(&self, store: &dyn ThreadStore) -> SearchResult<SyncReport> {
        let started = std::time::Instant::now();
        let cards = store.cards();
        let mut report = SyncReport {
            threads: cards.len(),
            ..SyncReport::default()
        };
        let rows: HashMap<String, (String, u64, u64)> = {
            let conn = lock(&self.write);
            if !self.is_complete() && cards.is_empty() {
                self.mark_complete(&conn, true)?;
            }
            let mut stmt = conn.prepare(
                "SELECT thread_id, epoch, min(indexed_seq, meta_seq), missing_to FROM threads",
            )?;
            // The lower of the two: a row is up to date only when its messages and its card
            // columns (title, status, ...) both reached the card's appliedSeq.
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, i64>(3)? as u64,
                    ),
                ))
            })?
            .collect::<Result<_, _>>()?
        };
        documents::queue::remove_orphans(&lock(&self.write))?;
        let complete = self.is_complete();
        let live: HashSet<&str> = cards.iter().map(|c| c.id.as_str()).collect();
        for gone in rows.keys().filter(|id| !live.contains(id.as_str())) {
            match self.remove_if_gone(store, &ThreadId::from(gone.as_str())) {
                Ok(true) => report.removed += 1,
                Ok(false) => {}
                Err(why) => {
                    report.failed += 1;
                    tracing::warn!(thread = %gone, %why, "search index delete failed");
                }
            }
        }
        for card in &cards {
            let row = rows.get(card.id.as_str());
            let lacking =
                row.is_none_or(|(epoch, _, missing)| *missing > 0 || epoch != card.epoch.as_str());
            let behind = row.is_some_and(|(_, seq, _)| *seq < card.applied_seq);
            if !complete && (lacking || behind) {
                // An incomplete index reads nothing before the first cards frame: the backfill
                // takes these threads (it queues the ones behind too).
                report.not_indexed += 1;
                continue;
            }
            if lacking {
                // A complete index lacking a thread (a failed backfill read, a crash between a
                // create and its index write): read it whole once.
                report.read += 1;
                if let Err(why) = self.backfill_thread(store, card) {
                    report.failed += 1;
                    tracing::warn!(thread = %card.id, %why, "search index catch-up failed");
                }
                continue;
            }
            if row.is_some_and(|(epoch, seq, _)| {
                epoch == card.epoch.as_str() && *seq >= card.applied_seq
            }) {
                continue;
            }
            report.read += 1;
            if let Err(why) = self.apply(store, &card.id, card, None, &Delivered::new()) {
                report.failed += 1;
                tracing::warn!(thread = %card.id, %why, "search index catch-up failed");
            }
        }
        if !complete {
            self.set_progress(Progress {
                indexed: report.threads - report.not_indexed,
                total: report.threads,
            });
        }
        if report.removed > 0 || report.read > 0 {
            self.maintain(true);
        }
        report.millis = started.elapsed().as_millis() as u64;
        Ok(report)
    }

    /// Rebuild from the thread folders (maintenance, on demand): empty the index, then backfill
    /// every thread now, most recently updated first. Appends keep indexing meanwhile.
    pub fn rebuild(&self, store: &dyn ThreadStore) -> SearchResult<Progress> {
        let _pass = lock(&self.pass);
        {
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            tx.execute_batch(DROP_PAIR_TRIGGER_SQL)?;
            tx.execute(
                "INSERT INTO message_search (message_search) VALUES ('delete-all')",
                [],
            )?;
            tx.execute(
                "INSERT INTO pair_search (pair_search) VALUES ('delete-all')",
                [],
            )?;
            tx.execute("DELETE FROM messages", [])?;
            tx.execute_batch(documents::queue::CLEAR)?;
            tx.execute_batch(PAIR_TRIGGER_SCHEMA)?;
            tx.execute("INSERT INTO meta(key, value) VALUES ('pairs_complete', '1') ON CONFLICT(key) DO UPDATE SET value='1'", [])?;
            tx.execute("DELETE FROM meta WHERE key = 'pairs_cursor'", [])?;
            tx.execute("DELETE FROM threads", [])?;
            self.mark_complete(&tx, false)?;
            tx.commit()?;
            self.pairs_complete.store(true, Ordering::SeqCst);
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        self.reset_backfill();
        while self.backfill_step_locked(store, &backfill::NoPressure, usize::MAX)? == Step::More {}
        self.maintain(true);
        Ok(lock(&self.backfill).progress)
    }
}

/// Rowid slots per microsecond: 2^10 (µs × 2^10 stays inside i64 until the year 2255). Message
/// times carry nanoseconds, so rows a fraction of a millisecond apart keep their time order.
const ROWID_SLOTS: i64 = 1 << 10;

/// The first rowid of the microsecond a message time falls in.
fn rowid_base(at: &str) -> i64 {
    // Clamped so the product stays inside i64 (times before 1970 sort below, as they are).
    let limit = i64::MAX / ROWID_SLOTS - 1;
    parse_us(at)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_micros())
        .clamp(-limit, limit)
        * ROWID_SLOTS
}

/// A message rowid from its time: microseconds × [ROWID_SLOTS] plus a slot, so rowid order is
/// message order across threads and paths (append, catch-up, backfill). Within a microsecond,
/// appends take the slots above every row already there (from the middle up), and the backfill
/// takes blocks below them ([alloc_rowids_below]): it writes newest threads first, so each
/// thread it writes is older than the ones written before it.
fn alloc_rowid(conn: &Connection, at: &str) -> SearchResult<i64> {
    let base = rowid_base(at);
    let taken: Option<i64> = conn.query_row(
        "SELECT max(rowid) FROM messages WHERE rowid >= ?1 AND rowid < ?1 + ?2",
        [base, ROWID_SLOTS],
        |r| r.get(0),
    )?;
    let mut rowid = taken.map_or(base + ROWID_SLOTS / 2, |t| t + 1);
    // Only a microsecond with 2^9 appended messages would spill into the next one.
    while conn
        .query_row("SELECT 1 FROM messages WHERE rowid = ?1", [rowid], |_| {
            Ok(())
        })
        .optional()?
        .is_some()
    {
        rowid += 1;
    }
    Ok(rowid)
}

/// The first of `count` consecutive rowids for one thread's messages in one microsecond, below
/// every row already in it: the backfill writes newest threads first, so a thread
/// it writes later sorts below, and the thread's own messages keep their log order. Falls back
/// to [alloc_rowid] order only if a microsecond's lower half were full (2^9 rows).
fn alloc_rowids_below(conn: &Connection, base: i64, count: i64) -> SearchResult<Option<i64>> {
    let lowest: Option<i64> = conn.query_row(
        "SELECT min(rowid) FROM messages WHERE rowid >= ?1 AND rowid < ?1 + ?2",
        [base, ROWID_SLOTS],
        |r| r.get(0),
    )?;
    let start = lowest.unwrap_or(base + ROWID_SLOTS / 2) - count;
    Ok((start >= base).then_some(start))
}

/// How many times a write retries after reading a gap it found.
const APPLY_ATTEMPTS: usize = 4;

/// One line's ops, built before the index lock (blob reads included).
struct Prepared {
    seq: u64,
    at: String,
    ops: Vec<Op>,
}

fn prepare(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    lines: &[LogLine],
    delivered: &Delivered,
) -> SearchResult<Vec<Prepared>> {
    lines
        .iter()
        .map(|line| {
            Ok(Prepared {
                seq: line.seq,
                at: line.at.clone(),
                ops: ops_of(store, thread, line, delivered)?,
            })
        })
        .collect()
}

/// A person's inputs still waiting for the engine before an append, by input id, with their
/// current text (queued edits applied): a delivery in that append indexes from it when the index
/// has no pending row for the input (its `input.accepted` is in lines a not-yet-backfilled thread
/// still lacks).
pub type Delivered = HashMap<String, String>;

/// [Delivered] from a fold read before the append.
pub fn delivered_texts(fold: &goat2_contracts::Fold) -> Delivered {
    fold.queued_inputs
        .iter()
        .chain(&fold.pending_steers)
        .filter(|q| q.source.is_human())
        .map(|q| (q.input_id.to_string(), q.text.clone()))
        .collect()
}

/// What one log line does to the index.
enum Op {
    /// A person's input entered the mailbox: kept aside until it reaches the engine.
    Accept {
        id: String,
        text: String,
        attached: Vec<DocumentRef>,
    },
    /// A queued input was edited.
    Edit { id: String, text: String },
    /// A queued input was cancelled (or became a placeholder).
    Cancel { id: String },
    /// An input reached the engine: it becomes searchable (unless its text is a placeholder).
    /// `text` is its text from before the append, for an input with no pending row.
    Deliver { id: String, text: Option<String> },
    /// A finished message, replacing an earlier copy with the same id in the same run (an
    /// assistant message's `run`; empty for a person's message, keyed by its input id).
    Finished {
        id: String,
        run: String,
        role: &'static str,
        text: String,
        attached: Vec<DocumentRef>,
    },
}

fn ops_of(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    line: &LogLine,
    delivered: &Delivered,
) -> SearchResult<Vec<Op>> {
    let deliver = |id: &goat2_contracts::InputId| Op::Deliver {
        id: id.to_string(),
        text: delivered.get(id.as_str()).map(|t| rules::indexed_text(t)),
    };
    Ok(match &line.event {
        // Kept even when it is a placeholder: a queued edit can still give it text; the
        // delivery decides.
        LogEvent::InputAccepted(input) if input.from.is_human() => vec![Op::Accept {
            id: input.input_id.to_string(),
            text: rules::indexed_text(&input.text),
            attached: attached(&input.attachments),
        }],
        LogEvent::InputChanged(change) => {
            let id = change.input_id.to_string();
            if change.cancelled == Some(true) {
                vec![Op::Cancel { id }]
            } else if let Some(text) = &change.text {
                vec![Op::Edit {
                    id,
                    text: rules::indexed_text(text),
                }]
            } else {
                vec![]
            }
        }
        LogEvent::RunStarted(run) => run.input_ids.iter().map(deliver).collect(),
        LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
            vec![deliver(&d.input_id)]
        }
        LogEvent::ItemCompleted(done) => {
            let (role, message_id, text, run, attached) = match &done.item.body {
                TurnItemBody::AssistantMessage {
                    message_id,
                    text,
                    streaming: false,
                    ..
                } => (
                    "assistant",
                    message_id,
                    text,
                    done.run_id.to_string(),
                    Vec::new(),
                ),
                TurnItemBody::UserMessage {
                    created_by: Actor::User,
                    message_id,
                    text,
                    attachments,
                    ..
                } => (
                    "user",
                    message_id,
                    text,
                    String::new(),
                    attached(attachments),
                ),
                _ => return Ok(vec![]),
            };
            let full = match &done.blob {
                Some(blob) => {
                    let bytes = store.read_blob(thread, blob).map_err(store_err)?;
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                None => text.clone(),
            };
            if attached.is_empty() && !is_message_text(&full) {
                vec![]
            } else {
                vec![Op::Finished {
                    id: message_id.to_string(),
                    run,
                    role,
                    text: rules::indexed_text(&full),
                    attached,
                }]
            }
        }
        _ => vec![],
    })
}

/// Apply one line's ops to the index rows (live appends and catch-up).
fn apply_ops(tx: &Transaction<'_>, thread: &str, at: &str, ops: &[Op]) -> SearchResult<()> {
    for op in ops {
        match op {
            Op::Accept { id, text, attached } => {
                let exists = tx
                    .query_row(
                        "SELECT 1 FROM messages WHERE thread_id = ?1 AND message_id = ?2
                           AND run_id = ''",
                        params![thread, id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                if exists {
                    continue;
                }
                let rowid = alloc_rowid(tx, at)?;
                tx.execute(
                    "INSERT INTO messages
                       (rowid, thread_id, message_id, role, created_at, text, indexed)
                     VALUES (?1, ?2, ?3, 'user', ?4, ?5, 0)",
                    params![rowid, thread, id, at, text],
                )?;
                enqueue(tx, thread, id, "", "user", at, attached, false)?;
            }
            Op::Edit { id, text } => {
                tx.execute(
                    "UPDATE messages SET text = ?3 WHERE thread_id = ?1 AND message_id = ?2
                       AND run_id = '' AND indexed = 0",
                    params![thread, id, text],
                )?;
            }
            Op::Cancel { id } => {
                tx.execute(
                    "DELETE FROM messages WHERE thread_id = ?1 AND message_id = ?2
                       AND run_id = '' AND indexed = 0",
                    params![thread, id],
                )?;
                documents::queue::cancel(tx, thread, id)?;
            }
            Op::Deliver { id, text } => {
                let row: Option<(i64, String, bool, String)> = tx
                    .query_row(
                        "SELECT rowid, text, indexed, created_at FROM messages WHERE thread_id = ?1
                           AND message_id = ?2 AND run_id = ''",
                        params![thread, id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                documents::queue::deliver(tx, thread, id)?;
                let named = match &row {
                    Some((_, _, true, _)) => Vec::new(),
                    Some((_, pending, false, _)) => named(pending),
                    None => text.as_deref().map(named).unwrap_or_default(),
                };
                // With the time of its message, which is when the input was accepted.
                let sent = row.as_ref().map_or(at, |(_, _, _, sent)| sent);
                enqueue(tx, thread, id, "", "user", sent, &named, true)?;
                match row {
                    Some((_, _, true, _)) => {}
                    Some((rowid, pending, false, _)) => {
                        if is_message_text(&pending) {
                            tx.execute(
                                "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                                params![rowid, pending],
                            )?;
                            let bigrams = index_pairs(tx, rowid, &pending)?;
                            tx.execute(
                                "UPDATE messages SET indexed = 1, cjk_bigrams = ?2 WHERE rowid = ?1",
                                params![rowid, bigrams],
                            )?;
                        } else {
                            tx.execute("DELETE FROM messages WHERE rowid = ?1", [rowid])?;
                        }
                    }
                    // Accepted in lines this index lacks (a thread the backfill has not reached):
                    // the text from before the append.
                    None => {
                        if let Some(text) = text.as_deref().filter(|t| is_message_text(t)) {
                            let rowid = alloc_rowid(tx, at)?;
                            let bigrams = index_pairs(tx, rowid, text)?;
                            tx.execute(
                                "INSERT INTO messages
                                   (rowid, thread_id, message_id, role, created_at, text, indexed, cjk_bigrams)
                                 VALUES (?1, ?2, ?3, 'user', ?4, ?5, 1, ?6)",
                                params![rowid, thread, id, at, text, bigrams],
                            )?;
                            tx.execute(
                                "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                                params![rowid, text],
                            )?;
                        }
                    }
                }
            }
            Op::Finished {
                id,
                run,
                role,
                text,
                attached,
            } => {
                delete_message(tx, thread, id, run)?;
                if *role == "user" {
                    documents::queue::deliver(tx, thread, id)?;
                } else {
                    documents::queue::remove_of_message(tx, thread, id, run)?;
                }
                enqueue(tx, thread, id, run, role, at, attached, true)?;
                enqueue(tx, thread, id, run, role, at, &named(text), true)?;
                if !is_message_text(text) {
                    continue;
                }
                let rowid = alloc_rowid(tx, at)?;
                let bigrams = index_pairs(tx, rowid, text)?;
                tx.execute(
                    "INSERT INTO messages
                       (rowid, thread_id, message_id, role, created_at, text, indexed, run_id, cjk_bigrams)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
                    params![rowid, thread, id, role, at, text, run, bigrams],
                )?;
                tx.execute(
                    "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                    params![rowid, text],
                )?;
            }
        }
    }
    Ok(())
}

/// A person's input text that is a message: not empty and not the attachment-only placeholder.
fn is_message_text(text: &str) -> bool {
    !text.trim().is_empty() && !rules::is_placeholder(text)
}

fn delete_message(conn: &Connection, thread: &str, id: &str, run: &str) -> SearchResult<()> {
    let old: Option<(i64, bool)> = conn
        .query_row(
            "SELECT rowid, indexed FROM messages WHERE thread_id = ?1 AND message_id = ?2
               AND run_id = ?3",
            params![thread, id, run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((rowid, indexed)) = old {
        if indexed {
            conn.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])?;
        }
        conn.execute("DELETE FROM messages WHERE rowid = ?1", [rowid])?;
    }
    Ok(())
}

fn delete_thread_rows(conn: &Connection, id: &str) -> SearchResult<()> {
    conn.execute(
        "DELETE FROM message_search WHERE rowid IN
           (SELECT rowid FROM messages WHERE thread_id = ?1 AND indexed = 1)",
        [id],
    )?;
    conn.execute("DELETE FROM messages WHERE thread_id = ?1", [id])?;
    documents::queue::remove_of_thread(conn, id)?;
    conn.execute("DELETE FROM threads WHERE thread_id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
impl SearchIndex {
    /// A thread's message rowids (tests).
    pub fn rowids(&self, thread: &str) -> Vec<i64> {
        let conn = lock(&self.write);
        let mut stmt = conn
            .prepare("SELECT rowid FROM messages WHERE thread_id = ?1 ORDER BY rowid")
            .unwrap();
        stmt.query_map([thread], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every message's time, in rowid order (tests).
    pub fn times_in_rowid_order(&self) -> Vec<String> {
        let conn = lock(&self.write);
        let mut stmt = conn
            .prepare("SELECT created_at FROM messages ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}
