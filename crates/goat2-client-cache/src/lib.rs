//! GOAT 2 mobile client cache: thread baselines and stream cursors in SQLite (WAL), behind a suspension
//! lifecycle that closes every connection before iOS suspends the app.
//!
//! iOS terminates a suspended app with `0xdead10cc` when it still holds a file lock in a shared container
//! (Apple TN2408). An open SQLite WAL connection always holds such locks: a SHARED lock on the database file
//! and the DMS lock on `-shm`, even when idle. So the safety invariant here is "no connection open" while
//! suspended, not "no statement running": `quiesce_and_close` ends with `open_connection_count() == 0`.
//!
//! - One writer actor (a dedicated OS thread, never an async runtime worker) owns the only read-write connection
//!   and runs one short `BEGIN IMMEDIATE` transaction per write; a small pool of `query_only` readers serves
//!   reads. No caller code runs while a transaction is open.
//! - Every connection: `journal_mode=WAL` (`DELETE` in a folder shared with a virtual machine), `busy_timeout` 50 ms, `SQLITE_FCNTL_PERSIST_WAL`,
//!   `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, `locking_mode` NORMAL (never EXCLUSIVE).
//! - Lifecycle: `Active -> Quiescing (pause_writes) -> Draining -> Quiescent (quiesce_and_close) -> Resuming
//!   (resume_writes) -> Active (first admitted operation)`. Every call carries the native lifecycle generation;
//!   older lifecycle calls are ignored and work stamped with an older generation never commits.
//!
//! See README.md for the native hook contract.

mod cache;
mod cache_shell;
mod connection;
mod error;
pub mod fts;
pub mod kv;
mod kv_store;
pub mod legacy_import;
mod model;
mod saved_page;
// The same source goat2-host-kit compiles: this crate depends on no goat2 crate.
#[path = "../../goat2-host-kit/src/sqlite_journal/shared_fs.rs"]
mod shared_fs;
pub mod shell_cards;
mod shell_store;
pub mod sibling_store;
mod stats;
mod store;
mod writer;

#[cfg(test)]
mod saved_page_tests;
#[cfg(test)]
mod tests;

use std::time::Duration;

pub use cache::ClientCache;
pub use error::CacheError;
pub use model::{
    CacheWrite, CardQueryCursor, CardQueryFilter, ConsistencyViolation, Delta, KvEntry,
    LauncherCardSummary, MAX_DELTAS_PER_APPEND, MAX_KV_KEY_BYTES, MAX_KV_LIST_LIMIT,
    MAX_KV_VALUE_BYTES, MAX_OPS_PER_BATCH, MAX_PAYLOAD_BYTES_PER_WRITE, MAX_SHELL_CARDS_PAGE,
    MAX_SHELL_CARDS_PER_WRITE, MAX_THREAD_BASELINE_ORDINARY_SCOPES,
    MAX_THREAD_BASELINE_TOTAL_BYTES, MachineCardSummary, PRIORITY_FLAG_ACTIVE_OVERRIDE,
    PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PINNED, PRIORITY_FLAG_PROVIDER_WAIT,
    PRIORITY_FLAG_REMOTE_DELEGATED, PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD,
    PRIORITY_FLAG_WOKE, PRIORITY_RESCUE_MASK, ProjectRootSummary, ReadClass, ScopeSnapshot,
    ShellCardKey, ShellCardRecord, ShellCardsPage, ShellSummary, Stamped, WriteClass, WriteReceipt,
    card_child_sort_rank, card_is_priority, effective_priority_flags,
};
pub use saved_page::{MAX_THREAD_PAGE_BYTES, SavedPage, SavedPageMeta};
pub use sibling_store::{
    CONVERSATION_SCHEMA_VERSION, MAX_SIBLING_SCHEMA_VERSION, SHELL_STORE_FILENAME, SchemaHook,
    SiblingStoreLayout, configure_sibling_wal_connection, ensure_sibling_schema,
};

#[derive(Clone, Debug)]
pub struct CacheConfig {
    /// Most reader connections open at once (at least 1).
    pub max_readers: usize,
    /// SQLite busy_timeout on every connection.
    pub busy_timeout: Duration,
    /// How long one write keeps retrying while another process holds the write lock before `CacheError::Busy`.
    pub write_retry_budget: Duration,
    /// `PRAGMA journal_size_limit` on every connection. The writer also checkpoints with TRUNCATE (cutting the
    /// `-wal` to zero bytes) after a commit leaves the file larger than this. Negative: no limit, no size trigger.
    pub journal_size_limit_bytes: i64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        CacheConfig {
            max_readers: 2,
            busy_timeout: Duration::from_millis(50),
            write_retry_budget: Duration::from_secs(2),
            journal_size_limit_bytes: 4 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Everything admitted; connections open.
    Active,
    /// `pause_writes` (willResignActive): optional writes and speculative reads refused.
    Quiescing,
    /// `quiesce_and_close` running (didEnterBackground): nothing admitted, admitted work finishing.
    Draining,
    /// No connection, no transaction, no file lock.
    Quiescent,
    /// `resume_writes` arrived after a close: everything admitted, connections reopen on first use.
    Resuming,
    /// An `sqlite3_close` failed: that handle (and its file locks) stays open and counted. Nothing is admitted and
    /// nothing reopens for the life of this `ClientCache`; drop it and open a new one.
    Faulted,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Active => "active",
            Phase::Quiescing => "quiescing",
            Phase::Draining => "draining",
            Phase::Quiescent => "quiescent",
            Phase::Resuming => "resuming",
            Phase::Faulted => "faulted",
        }
    }
}

/// What a `pause_writes` or `resume_writes` call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleOutcome {
    Applied,
    /// Older generation than the current one: ignored.
    Stale,
    /// The cache is already in this phase or a stricter one.
    NoChange,
    /// `resume_writes` during a drain: the close finishes first, then the cache is `Resuming`.
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuiesceOutcome {
    /// This call drained and closed the connections.
    Closed,
    /// This call drained, but an `sqlite3_close` failed: `open_connections_after` is not 0 and file locks may
    /// remain for the life of the process. The cache is `Faulted`: it admits nothing and `resume_writes` does not
    /// recover it. Drop it and open a new one; the app is not safe to suspend while `open_connection_count() != 0`.
    CloseFailed,
    /// Another call was draining; this one shortened its deadline (if earlier) and waited for it.
    Joined,
    AlreadyQuiescent,
    /// Older generation than the current one: ignored, nothing closed.
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointResult {
    /// Every WAL frame was copied into the database (`log_frames == checkpointed_frames`) and, for the TRUNCATE
    /// checkpoint run at close, on memory pressure and past `journal_size_limit`, the WAL was reset and the `-wal`
    /// file cut to zero bytes. Checkpoints never wait: another process holding part of the WAL leaves it incomplete.
    pub complete: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

/// What `ClientCache::trim_memory` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrimReport {
    /// The cache had its writer open and trimmed it. False when nothing was open (the file is never opened for a
    /// trim), the lifecycle is draining or quiescent, or the drain cancelled the trim before it ran.
    pub ran: bool,
    /// Idle reader connections closed (each held up to 2 MiB of page cache). They reopen on the next read.
    pub closed_readers: u32,
    /// The TRUNCATE checkpoint.
    pub checkpoint: Option<CheckpointResult>,
    /// Free pages handed back to the file system by `PRAGMA incremental_vacuum` (0 for a file created before
    /// incremental auto-vacuum).
    pub vacuumed_pages: u64,
    pub wal_bytes_before: u64,
    pub wal_bytes_after: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuiesceReport {
    pub outcome: QuiesceOutcome,
    pub generation: u64,
    /// Phase when the call returned.
    pub phase: Phase,
    /// Admitted writes that finished (committed or failed on their own) during the drain.
    pub drained_writes: u32,
    /// Admitted writes failed with `Interrupted` at the deadline (rolled back, never committed).
    pub cancelled_writes: u32,
    pub interrupted_reads: u32,
    pub deadline_expired: bool,
    /// The PASSIVE checkpoint run before close, when time allowed.
    pub checkpoint: Option<CheckpointResult>,
    /// `resume_writes` arrived during the drain; the cache is now `Resuming`.
    pub resumed_during_drain: bool,
    pub open_connections_after: u32,
    pub active_transactions_after: u32,
    /// Connections whose `sqlite3_close` failed (they stay open and counted). Always 0 in a healthy cache.
    pub close_failures: u32,
    pub elapsed_micros: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheStats {
    pub phase: Phase,
    pub generation: u64,
    pub open_connections: u32,
    pub active_transactions: u32,
    pub pending_writes: u32,
    pub active_reads: u32,
    pub committed_writes: u64,
    /// p99 of writer transaction time over the last 4096 commits.
    pub tx_p99_micros: u64,
    pub tx_max_micros: u64,
    pub close_failures: u32,
    /// Size of the persisted `-wal` file now.
    pub wal_bytes: u64,
    /// Checkpoints that left WAL frames behind because a reader still used them. A count that keeps growing means
    /// some connection holds a read transaction open.
    pub incomplete_checkpoints: u64,
    /// TRUNCATE checkpoints that cut the `-wal` file to zero bytes.
    pub wal_truncations: u64,
}
