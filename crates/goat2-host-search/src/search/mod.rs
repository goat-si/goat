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
mod indexing;
mod maintenance;
mod peer_scope;
mod query;
pub mod rules;
mod schema;
pub mod scope;
mod types;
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

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_host_kit::sqlite_journal::Journal;
#[cfg(test)]
use rusqlite::params;
use rusqlite::{Connection, OptionalExtension};

pub use backfill::{LoadPressure, Pressure, Step};
use heal::META_DAMAGED;
#[cfg(test)]
use indexing::ops_of;
pub use indexing::{Delivered, delivered_texts};
use indexing::{
    Op, Prepared, ROWID_SLOTS, alloc_rowid, alloc_rowids_below, delete_thread_rows,
    is_message_text, prepare, rowid_base,
};
#[cfg(test)]
use schema::unindex_pairs;
use schema::{DROP_PAIR_TRIGGER_SQL, LEGACY_PAIR_TEXT_INDEX_SQL, SCHEMA, SCHEMA_VERSION};
pub use schema::{FILE_NAME, parse_ms, parse_us};
use schema::{
    PAIR_TRIGGER_SCHEMA, ensure_cjk_bigrams_column, index_pairs, kind_from, kind_text, read_row,
    status_from, status_text, write_row,
};
#[cfg(test)]
use sqlite::is_trigram_table;
use sqlite::{META_AUTO_VACUUM_MIGRATION_ATTEMPTED, SQLITE_WAL_AUTOCHECKPOINT_PAGES};
pub use sqlite::{
    PERIODIC_COMPACT_BUDGET, PERIODIC_COMPACT_IDLE_QUIET, PERIODIC_COMPACT_INTERVAL,
    PERIODIC_COMPACT_RETRY_BACKOFF, SearchStorageCompaction,
};
use sqlite::{
    SQLITE_BUSY_TIMEOUT_MS, configure_auto_vacuum, configure_connection, message_tokenizer_ok,
};
use types::store_err;
pub use types::{
    CONTEXT_MAX, CONTEXT_TEXT_CHARS, ContextMessage, HITS_PER_THREAD_MAX, MatchContext,
    MessageRole, Progress, SearchError, SearchMatch, SearchRequest, SearchResult, SearchResults,
    SyncReport,
};
pub use wrapper::SearchingStore;

/// How long a search waits for index writes handed off before it (a held index lock, a burst).
const SEARCH_WAITS_FOR_WRITES: Duration = Duration::from_secs(2);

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
    generation: AtomicU64,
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
    /// Optional weak wakeup hook into `SearchingStore`'s event-driven indexer thread so external
    /// `schedule_merges()` callers (backfill, documents) wake a parked indexer without keeping it
    /// alive past `SearchingStore::drop`.
    indexer_wake: Mutex<Option<std::sync::Weak<wrapper::IndexerQueue>>>,
    /// The documents messages carry and the thread that reads them.
    documents: documents::queue::Documents,
}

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
        write.execute_batch(LEGACY_PAIR_TEXT_INDEX_SQL)?;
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
            indexer_wake: Mutex::new(None),
            documents: documents::queue::Documents::default(),
            peer_search: std::sync::OnceLock::new(),
        })
    }

    fn set_indexer_wake(&self, wake: std::sync::Weak<wrapper::IndexerQueue>) {
        *lock(&self.indexer_wake) = Some(wake);
    }

    fn wake_indexer(&self) {
        let queue = lock(&self.indexer_wake)
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        if let Some(queue) = queue {
            queue.wake_for_merge();
        }
    }

    /// Attaches a peer search client for multi-machine fan-out (set once).
    pub fn set_peer_search(&self, client: Arc<dyn federated::PeerSearchClient>) {
        let _ = self.peer_search.set(client);
    }

    /// Returns the attached peer search client, if any.
    pub fn peer_search_client(&self) -> Option<Arc<dyn federated::PeerSearchClient>> {
        self.peer_search.get().cloned()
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

    /// Whether the background pass still has to look for second copies of pair terms. True after
    /// every open of an existing file: a build before this one can have written some meanwhile.
    fn pair_text_pending(&self) -> bool {
        self.pair_text_pending.load(Ordering::SeqCst)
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
}

/// One search on a blocking thread (the index reads SQLite), for every caller: the UI's
/// `search_threads` frame and `Host::search_threads`.
pub async fn run_search(
    index: Arc<SearchIndex>,
    req: SearchRequest,
) -> SearchResult<SearchResults> {
    tokio::task::spawn_blocking(move || index.search(&req))
        .await
        .unwrap_or_else(|e| Err(SearchError::Store(e.to_string())))
}

/// Start-up catch-up, awaited before the host takes commands (off the async runtime). It reads only the
/// threads the index is behind (usually the few the store settled at open), and nothing outlives
/// the host holding the store lock.
pub async fn catch_up_at_start(index: Arc<SearchIndex>, store: Arc<dyn crate::store::ThreadStore>) {
    match tokio::task::spawn_blocking(move || index.catch_up(&*store)).await {
        Ok(Ok(report)) => tracing::info!(?report, "search index caught up"),
        Ok(Err(why)) => tracing::warn!(%why, "search index catch-up failed"),
        Err(why) => tracing::warn!(%why, "search index catch-up stopped"),
    }
}

#[cfg(test)]
mod lineage_forwarding_tests {
    use super::*;
    use crate::store::{LaneAStore, ThreadStore};

    #[test]
    fn searching_store_forwards_event_log_lineage_and_rejects_ghost_event_log_id() {
        let dir = tempfile::tempdir().unwrap();
        let lane = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let idx = SearchIndex::open(dir.path()).unwrap();
        let w: Arc<dyn ThreadStore> = Arc::new(SearchingStore::new(lane.clone(), idx));
        let tid = goat2_contracts::ThreadId::from("thr-search-lineage");
        w.create(&tid, super::tests::created("l", None)).unwrap();
        let (id, bad) = (w.event_log_id().unwrap(), Some("deadbeefdeadbeef"));
        assert_eq!(id, lane.event_log_id().unwrap());
        assert!(w.holds_cursor(0, Some(&id)) && !w.holds_cursor(0, bad));
        assert!(w.holds_thread_cursor(&tid, 1, Some(&id)) && !w.holds_thread_cursor(&tid, 1, bad));
        let report = w.drain_write_pipeline(Duration::from_secs(1));
        assert!(report.completed_in_budget);
    }
}
