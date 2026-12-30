//! Even idle SQLite WAL connections hold locks that can trigger iOS termination (0xdead10cc).
//! Before suspension, `quiesce_and_close` must leave `open_connection_count() == 0`.
//! A dedicated writer runs IMMEDIATE transactions without caller callbacks alongside
//! query-only readers. Older generations cannot commit after resume.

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
    /// WAL limit per handle and post-commit TRUNCATE threshold. Negative disables both.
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
    /// All frames copied and, for TRUNCATE, the WAL reset to zero bytes. A reader pinning
    /// frames can prevent completion because checkpoints never wait for readers.
    pub complete: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrimReport {
    /// False if no writer was open, the cache was draining or quiescent, or the trim was cancelled.
    pub ran: bool,
    /// Idle reader connections closed (each held up to 2 MiB of page cache). They reopen on the next read.
    pub closed_readers: u32,
    pub checkpoint: Option<CheckpointResult>,
    /// Pages returned by incremental vacuum, zero on files without incremental auto-vacuum.
    pub vacuumed_pages: u64,
    pub wal_bytes_before: u64,
    pub wal_bytes_after: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuiesceReport {
    pub outcome: QuiesceOutcome,
    pub generation: u64,
    pub phase: Phase,
    /// Admitted writes that finished (committed or failed on their own) during the drain.
    pub drained_writes: u32,
    /// Admitted writes failed with `Interrupted` at the deadline (rolled back, never committed).
    pub cancelled_writes: u32,
    pub interrupted_reads: u32,
    pub deadline_expired: bool,
    /// The optional TRUNCATE checkpoint before close.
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
    pub wal_bytes: u64,
    /// Repeated incomplete checkpoints can indicate a long-lived read transaction.
    pub incomplete_checkpoints: u64,
    /// TRUNCATE checkpoints that cut the `-wal` file to zero bytes.
    pub wal_truncations: u64,
}
