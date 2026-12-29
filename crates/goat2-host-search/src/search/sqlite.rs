//! The index file's SQLite connections: per-connection settings, the tokenizer check on open,
//! auto-vacuum and WAL maintenance.

use super::{SearchError, SearchIndex, SearchResult};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};

pub(super) const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;

/// Per-connection settings for both connections: ranking sorts and temporary b-trees stay in
/// memory, and a damaged file fails as an error the open path can recreate the cache from.
///
/// - `cell_size_check`: every b-tree page's cell sizes are checked as it is read, so a corrupt
///   page reports SQLITE_CORRUPT instead of reading past the cell.
/// - `mmap_size = 0`: reads go through read() and the page cache. With a memory map, an I/O error
///   or a file truncated under the map arrives as SIGBUS and takes the whole host down, where
///   read() returns an error.
/// - No `hard_heap_limit`: it is one limit for the whole process, shared with every other SQLite
///   database the host opens (thread store, memory, artifacts), so this cache cannot set it alone.
pub(super) fn configure_connection(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cell_size_check", true)?;
    conn.pragma_update(None, "mmap_size", 0)
}

/// The tokenizer [super::SCHEMA] gives `message_search`: substrings of any script, accents folded.
pub(super) const MESSAGE_TOKENIZER: &str = "trigram remove_diacritics 1";

/// True when an FTS5 table's `CREATE VIRTUAL TABLE` statement uses [MESSAGE_TOKENIZER], in any
/// case and spacing. A trigram table without diacritic folding would miss "fermee" in "fermée".
pub(super) fn is_trigram_table(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    let Some(at) = sql.find("tokenize") else {
        return false;
    };
    let rest = sql[at + "tokenize".len()..].trim_start();
    let Some(rest) = rest.strip_prefix('=') else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(quote) = rest.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
        return false;
    };
    let value = &rest[quote.len_utf8()..];
    let Some(end) = value.find(quote) else {
        return false;
    };
    value[..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        == MESSAGE_TOKENIZER
}

pub(super) const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
pub(super) const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
pub(super) const SEARCH_MAINTENANCE_WRITE_INTERVAL: u64 = 128;
pub(super) const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;
pub(super) const META_AUTO_VACUUM_MIGRATION_ATTEMPTED: &str = "auto_vacuum_migration_attempted";
/// Unix seconds when `compact_storage` last finished FTS5 optimize + incremental vacuum.
pub(super) const META_LAST_COMPACTED_AT: &str = "last_compacted_at";
/// Default cadence for periodic background FTS5 optimize/compaction (daily).
pub const PERIODIC_COMPACT_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// Minimum idle quiet window since the last index write before periodic compaction runs.
pub const PERIODIC_COMPACT_IDLE_QUIET: Duration = Duration::from_secs(30);
/// Bounded wall-clock budget per periodic background compaction pass.
pub const PERIODIC_COMPACT_BUDGET: Duration = Duration::from_secs(5);
/// Cooldown after a periodic pass that did not finish (budget exhausted / busy) so it never spins.
pub const PERIODIC_COMPACT_RETRY_BACKOFF: Duration = Duration::from_secs(60 * 60);

pub(super) fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Configures `auto_vacuum = INCREMENTAL` synchronously for brand-new databases (`page_count == 0`).
/// Returns `Ok(true)` if an existing database has `auto_vacuum != 2` so migration can run in the
/// background without blocking host startup.
pub(super) fn configure_auto_vacuum(conn: &Connection) -> Result<bool, rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(false);
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(false);
    }
    Ok(true)
}

/// Clears the SQLite progress handler on drop (before the transaction snapshot rolls back),
/// so subsequent queries and writes do not inherit a deadline.
pub(super) struct ProgressHandlerGuard<'a> {
    conn: &'a Connection,
}

impl<'a> ProgressHandlerGuard<'a> {
    pub(super) fn install(
        conn: &'a Connection,
        timeout: Duration,
        opcodes: i32,
    ) -> rusqlite::Result<Self> {
        let start = Instant::now();
        conn.progress_handler(opcodes.max(1), Some(move || start.elapsed() >= timeout))?;
        Ok(Self { conn })
    }
}

impl Drop for ProgressHandlerGuard<'_> {
    fn drop(&mut self) {
        let _ = self.conn.progress_handler(0, None::<fn() -> bool>);
    }
}

const MERGE_PAGES: i32 = 8;
const MERGE_BUDGET: Duration = Duration::from_millis(40);
pub(super) const FTS_TABLES: usize = 4;
const MERGES: [&str; FTS_TABLES] = [
    "INSERT INTO message_search(message_search, rank) VALUES('merge', ?1)",
    "INSERT INTO pair_search(pair_search, rank) VALUES('merge', ?1)",
    "INSERT INTO document_search(document_search, rank) VALUES('merge', ?1)",
    "INSERT INTO document_pairs(document_pairs, rank) VALUES('merge', ?1)",
];
const OPTIMIZES: [&str; FTS_TABLES] = [
    "INSERT INTO message_search(message_search) VALUES('optimize')",
    "INSERT INTO pair_search(pair_search) VALUES('optimize')",
    "INSERT INTO document_search(document_search) VALUES('optimize')",
    "INSERT INTO document_pairs(document_pairs) VALUES('optimize')",
];

fn merge(conn: &Connection, sql: &str, pages: i32) -> rusqlite::Result<bool> {
    let before = conn.total_changes();
    conn.execute(sql, [pages])?;
    // The command itself counts as one change even when FTS5 had no work.
    Ok(conn.total_changes() - before >= 2)
}

fn vacuum(conn: &Connection, pages: u32) -> rusqlite::Result<bool> {
    // Zero means unbounded. Drain the result (one row per reclaimed page).
    if pages == 0 {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
    let mut rows = stmt.query([])?;
    let mut freed = 0;
    while rows.next()?.is_some() {
        freed += 1;
    }
    Ok(freed == pages)
}

fn nonblocking<T>(
    conn: &Connection,
    work: impl FnOnce() -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    conn.busy_timeout(Duration::ZERO)?;
    let result = work();
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    result
}

fn truncate_wal(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok(r.get::<_, i64>(0)? == 0)
    })
}

impl SearchIndex {
    /// Returns up to [SQLITE_INCREMENTAL_VACUUM_PAGES] free pages to the file system; whether there
    /// may be more. False at once for a file that is not incremental (its free pages are reused).
    pub(super) fn vacuum_step(&self) -> rusqlite::Result<bool> {
        let conn = super::lock(&self.write);
        vacuum(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES)
    }

    pub(super) fn has_merge_pending(&self) -> bool {
        self.merge_pending
            .iter()
            .any(|flag| flag.load(Ordering::Acquire))
    }

    pub(super) fn schedule_merges(&self) {
        for pending in &self.merge_pending {
            pending.store(true, Ordering::Release);
        }
        self.wake_indexer();
    }

    pub(super) fn merge_if_idle(&self) {
        if self.has_merge_pending()
            && let Ok(conn) = self.write.try_lock()
        {
            self.merge_step(&conn);
        }
    }

    // One small positive step per pending table, sharing a deadline. Another
    // idle tick can continue the merge without delaying the queued appends.
    pub(super) fn merge_step(&self, conn: &Connection) {
        let started = Instant::now();
        if let Err(why) = nonblocking(conn, || {
            let _guard = ProgressHandlerGuard::install(conn, MERGE_BUDGET, 256)?;
            for (sql, pending) in MERGES.into_iter().zip(&self.merge_pending) {
                if started.elapsed() >= MERGE_BUDGET {
                    break;
                }
                if pending.swap(false, Ordering::AcqRel) {
                    // Re-arm only when more merge work remains or a transient lock/deadline
                    // interrupted the step; permanent SQLite errors (corrupt, read-only, disk
                    // full) stay cleared so the idle indexer never spins.
                    let more = merge(conn, sql, MERGE_PAGES);
                    let rearm = match &more {
                        Ok(true) => true,
                        Ok(false) => false,
                        Err(err) => matches!(
                            err.sqlite_error_code(),
                            Some(
                                rusqlite::ErrorCode::OperationInterrupted
                                    | rusqlite::ErrorCode::DatabaseBusy
                                    | rusqlite::ErrorCode::DatabaseLocked
                            )
                        ),
                    };
                    if rearm {
                        pending.store(true, Ordering::Release);
                    }
                    more?;
                }
            }
            Ok(())
        }) {
            tracing::debug!(%why, "search index FTS maintenance deferred");
        }
    }
}

pub(super) fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    if let Err(why) = vacuum(conn, vacuum_pages) {
        tracing::debug!(%why, "search index incremental vacuum deferred");
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = nonblocking(conn, || truncate_wal(conn));
    }
}

/// True unless `message_search` exists with a tokenizer other than [MESSAGE_TOKENIZER].
pub(super) fn message_tokenizer_ok(conn: &Connection) -> rusqlite::Result<bool> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'message_search'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    Ok(sql.is_none_or(|sql| is_trigram_table(&sql)))
}

/// Storage snapshots use SQLite's logical database length plus the on-disk WAL.
/// A busy WAL reader may defer truncation even when the other work finished.
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchStorageCompaction {
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub freelist_pages_before: u32,
    pub freelist_pages_after: u32,
    pub incremental_vacuum_enabled: bool,
    /// A legacy index exceeded the size cap for its one-time full VACUUM.
    pub migration_skipped_size: bool,
    pub wal_truncated: bool,
    pub finished: bool,
    /// The request deadline or an individual FTS step's time limit was reached.
    pub budget_exhausted: bool,
}

struct Snapshot {
    bytes: u64,
    free: u32,
    incremental: bool,
    migration_skipped_size: bool,
}

impl SearchIndex {
    /// Records that a mutating index operation occurred now (used for the periodic compaction
    /// idle guard).
    pub(super) fn note_index_write(&self) {
        self.last_index_write_at
            .store(unix_now_secs(), Ordering::Relaxed);
    }

    /// Unix timestamp (seconds) of the last completed storage compaction, if any.
    pub fn last_compacted_at(&self) -> Option<u64> {
        match self.last_compacted_at.load(Ordering::Acquire) {
            0 => None,
            ts => Some(ts),
        }
    }

    /// Bounded, non-blocking periodic FTS5 optimize/vacuum pass for background host schedulers.
    ///
    /// Returns `Ok(None)` without waiting or blocking live indexing/queries when:
    /// - initial backfill or pair migration is still incomplete,
    /// - the index had writes within `idle_quiet`,
    /// - a completed compaction ran within `interval` (persisted in `meta` across restarts),
    /// - an incomplete/busy periodic attempt ran within [`PERIODIC_COMPACT_RETRY_BACKOFF`], or
    /// - the compaction or writer lock is currently held.
    pub fn maybe_compact_periodically(
        &self,
        interval: Duration,
        idle_quiet: Duration,
        budget: Duration,
    ) -> SearchResult<Option<SearchStorageCompaction>> {
        self.maybe_compact_periodically_with_backoff(
            interval,
            idle_quiet,
            budget,
            PERIODIC_COMPACT_RETRY_BACKOFF,
        )
    }

    pub(crate) fn maybe_compact_periodically_with_backoff(
        &self,
        interval: Duration,
        idle_quiet: Duration,
        budget: Duration,
        retry_backoff: Duration,
    ) -> SearchResult<Option<SearchStorageCompaction>> {
        if !self.is_complete() || !self.pairs_complete() {
            return Ok(None);
        }
        let now = unix_now_secs();
        let last_write = self.last_index_write_at.load(Ordering::Relaxed);
        if last_write != 0 && now.saturating_sub(last_write) < idle_quiet.as_secs() {
            return Ok(None);
        }
        let last_compacted = self.last_compacted_at.load(Ordering::Acquire);
        if last_compacted != 0 && now.saturating_sub(last_compacted) < interval.as_secs() {
            return Ok(None);
        }
        let last_attempt = self.last_periodic_attempt.load(Ordering::Acquire);
        if last_attempt != 0 && now.saturating_sub(last_attempt) < retry_backoff.as_secs() {
            return Ok(None);
        }
        // Non-blocking idle check: if indexing or manual compaction holds either lock right now,
        // skip cleanly without waiting or starving writers.
        {
            let Ok(_writer_idle) = self.write.try_lock() else {
                return Ok(None);
            };
        }
        self.last_periodic_attempt.store(now, Ordering::Release);
        match self.compact_storage(budget) {
            Ok(report) => Ok(Some(report)),
            Err(SearchError::CompactionInProgress) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Run on a blocking worker. FTS and vacuum steps release the writer between
    /// transactions. SQLite deadlines are cooperative (a checkpoint or I/O may
    /// finish after the deadline). Readers retain their existing WAL snapshots.
    pub fn compact_storage(&self, budget: Duration) -> SearchResult<SearchStorageCompaction> {
        let _exclusive = self
            .compaction
            .try_lock()
            .map_err(|_| SearchError::CompactionInProgress)?;
        let work = Compactor {
            index: self,
            started: Instant::now(),
            budget,
        };
        let before = self.storage_snapshot()?;
        let truncated = work.run(before.incremental)?;
        let after = self.storage_snapshot()?;
        Ok(SearchStorageCompaction {
            bytes_before: before.bytes,
            bytes_after: after.bytes,
            freelist_pages_before: before.free,
            freelist_pages_after: after.free,
            incremental_vacuum_enabled: after.incremental,
            migration_skipped_size: after.migration_skipped_size,
            wal_truncated: truncated == Some(true),
            finished: truncated == Some(true) && after.free == 0 && after.incremental,
            budget_exhausted: truncated.is_none(),
        })
    }

    fn storage_snapshot(&self) -> SearchResult<Snapshot> {
        // Do not wait behind indexing or borrow the reader used by live searches.
        let writer = self.write.try_lock();
        let reader;
        let conn = match &writer {
            Ok(conn) => &**conn,
            Err(_) => {
                reader = Connection::open_with_flags(
                    &self.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                reader.busy_timeout(Duration::ZERO)?;
                configure_connection(&reader)?;
                &reader
            }
        };
        let pages: u32 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let page_size: u32 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let free = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
        let incremental =
            conn.pragma_query_value(None, "auto_vacuum", |r| Ok(r.get::<_, i64>(0)? == 2))?;
        let migration_skipped_size = !incremental
            && conn
                .prepare("SELECT 1 FROM meta WHERE key = ?1 AND value = 'skipped_size'")?
                .exists([META_AUTO_VACUUM_MIGRATION_ATTEMPTED])?;
        let mut wal = self.path.as_os_str().to_owned();
        wal.push("-wal");
        let wal_bytes = match std::fs::metadata(wal) {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        Ok(Snapshot {
            bytes: u64::from(pages) * u64::from(page_size) + wal_bytes,
            free,
            incremental,
            migration_skipped_size,
        })
    }
}

struct Compactor<'a> {
    index: &'a SearchIndex,
    started: Instant,
    budget: Duration,
}

impl Compactor<'_> {
    /// None means out of time. Some reports whether the WAL could be truncated.
    fn run(&self, incremental: bool) -> rusqlite::Result<Option<bool>> {
        if !incremental
            && self
                .step(self.budget, |conn| {
                    self.index.migrate_auto_vacuum_locked(conn)
                })?
                .is_none()
        {
            return Ok(None);
        }
        // https://sqlite.org/fts5.html#the_optimize_command: one statement per table, so a
        // deadline rolls it back whole. (Starting an incremental optimize with a negative merge
        // and continuing it with positive steps left a real 39 MB index larger than before.)
        for sql in OPTIMIZES {
            if self
                .step(self.budget, |conn| conn.execute(sql, []).map(|_| ()))?
                .is_none()
            {
                return Ok(None);
            }
        }
        loop {
            match self.step(self.budget, |conn| {
                vacuum(conn, SQLITE_INCREMENTAL_VACUUM_PAGES)
            })? {
                Some(true) => continue,
                Some(false) => break,
                None => return Ok(None),
            }
        }
        // Persist `last_compacted_at` AFTER optimize + vacuum finish and BEFORE `truncate_wal`
        // so unfinished vacuum passes still retry on backoff while `truncate_wal` leaves a 0-byte WAL.
        let now = unix_now_secs();
        if self
            .step(self.budget, |conn| {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    (META_LAST_COMPACTED_AT, now.to_string()),
                )
                .map(|_| ())
            })?
            .is_none()
        {
            return Ok(None);
        }
        self.index.last_compacted_at.store(now, Ordering::Release);
        self.step(self.budget, truncate_wal)
    }

    fn step<T>(
        &self,
        limit: Duration,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Option<T>> {
        let conn = loop {
            let remaining = self.budget.saturating_sub(self.started.elapsed());
            if remaining.is_zero() {
                return Ok(None);
            }
            match self.index.write.try_lock() {
                Ok(conn) => break conn,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(remaining.min(Duration::from_millis(1)))
                }
            }
        };
        let remaining = self.budget.saturating_sub(self.started.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        let result = nonblocking(&conn, || {
            let _guard = ProgressHandlerGuard::install(&conn, remaining.min(limit), 256)?;
            work(&conn)
        });
        match result {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}
