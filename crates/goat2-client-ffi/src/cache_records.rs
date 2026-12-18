//! UniFFI records, enums, limits and errors for `ConversationCache` (part of `cache`).

use std::time::Duration;

use goat2_client_cache::{
    CacheConfig, CacheError, CacheWrite, CheckpointResult, Delta, Phase, QuiesceOutcome,
    QuiesceReport, ReadClass, ScopeSnapshot, WriteClass,
};

/// How long `did_enter_background` lets admitted writes finish before it cancels the rest and closes. A writer
/// transaction is bounded to p99 <= 20 ms by the crate's per-write limits.
pub const DEFAULT_DRAIN_BUDGET_MS: u64 = 20;
/// Upper bound for `drain_budget_ms` (well inside iOS's background time).
pub const MAX_DRAIN_BUDGET_MS: u64 = 5_000;
/// Upper bound for `max_readers`.
pub const MAX_CACHE_READERS: u32 = 8;
/// Upper bound for `busy_timeout_ms` and the drain: a busy wait is one interrupt slice of a drain.
pub const MAX_BUSY_TIMEOUT_MS: u64 = 1_000;
/// Upper bound for `write_retry_budget_ms`.
pub const MAX_WRITE_RETRY_BUDGET_MS: u64 = 10_000;

/// Limits of one conversation cache. `default_conversation_cache_config()` gives the values below.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConversationCacheConfig {
    /// Reader connections open at once (2; 1..=8).
    pub max_readers: u32,
    /// SQLite busy_timeout on every connection (50 ms; 1..=1000).
    pub busy_timeout_ms: u64,
    /// How long one write keeps retrying while another process holds the write lock (2000 ms; 0..=10000).
    pub write_retry_budget_ms: u64,
    /// The persisted WAL is truncated to this size after a checkpoint resets it (4 MiB; at most i64::MAX).
    pub journal_size_limit_bytes: u64,
    /// The background drain's budget before it cancels admitted work (20 ms; 0..=5000).
    pub drain_budget_ms: u64,
}

impl Default for ConversationCacheConfig {
    fn default() -> Self {
        let cache = CacheConfig::default();
        Self {
            max_readers: u32::try_from(cache.max_readers).unwrap_or(2),
            busy_timeout_ms: u64::try_from(cache.busy_timeout.as_millis()).unwrap_or(50),
            write_retry_budget_ms: u64::try_from(cache.write_retry_budget.as_millis())
                .unwrap_or(2_000),
            journal_size_limit_bytes: u64::try_from(cache.journal_size_limit_bytes)
                .unwrap_or(4 * 1024 * 1024),
            drain_budget_ms: DEFAULT_DRAIN_BUDGET_MS,
        }
    }
}

impl ConversationCacheConfig {
    pub(super) fn validate(&self) -> Result<CacheConfig, String> {
        if !(1..=MAX_CACHE_READERS).contains(&self.max_readers) {
            return Err(format!("max_readers must be 1..={MAX_CACHE_READERS}"));
        }
        if !(1..=MAX_BUSY_TIMEOUT_MS).contains(&self.busy_timeout_ms) {
            return Err(format!("busy_timeout_ms must be 1..={MAX_BUSY_TIMEOUT_MS}"));
        }
        if self.write_retry_budget_ms > MAX_WRITE_RETRY_BUDGET_MS {
            return Err(format!(
                "write_retry_budget_ms must be at most {MAX_WRITE_RETRY_BUDGET_MS}"
            ));
        }
        if self.drain_budget_ms > MAX_DRAIN_BUDGET_MS {
            return Err(format!(
                "drain_budget_ms must be at most {MAX_DRAIN_BUDGET_MS}"
            ));
        }
        let journal_size_limit_bytes = i64::try_from(self.journal_size_limit_bytes)
            .map_err(|_| "journal_size_limit_bytes must be at most i64::MAX".to_owned())?;
        Ok(CacheConfig {
            max_readers: self.max_readers as usize,
            busy_timeout: Duration::from_millis(self.busy_timeout_ms),
            write_retry_budget: Duration::from_millis(self.write_retry_budget_ms),
            journal_size_limit_bytes,
        })
    }
}

/// The default limits (see [ConversationCacheConfig]).
#[uniffi::export]
pub fn default_conversation_cache_config() -> ConversationCacheConfig {
    ConversationCacheConfig::default()
}

/// Where the cache is in its suspension lifecycle (`goat2_client_cache::Phase` plus `Closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CachePhase {
    /// Everything admitted (connections open, or opened by the first operation).
    Active,
    /// Resigning active: optional writes and speculative reads refused.
    Quiescing,
    /// The background drain is running: nothing admitted.
    Draining,
    /// No connection, no transaction, no file lock: safe to suspend.
    Quiescent,
    /// Back from the background; connections reopen on the first operation.
    Resuming,
    /// A connection failed to close; nothing is admitted for the life of this cache.
    Faulted,
    /// `shutdown()` ran: nothing is admitted again.
    Closed,
}

impl From<Phase> for CachePhase {
    fn from(phase: Phase) -> Self {
        match phase {
            Phase::Active => CachePhase::Active,
            Phase::Quiescing => CachePhase::Quiescing,
            Phase::Draining => CachePhase::Draining,
            Phase::Quiescent => CachePhase::Quiescent,
            Phase::Resuming => CachePhase::Resuming,
            Phase::Faulted => CachePhase::Faulted,
        }
    }
}

/// Whether a write is still admitted while the app resigns active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CacheWriteClass {
    /// Admitted while resigning (the flush on the way to the background); drained or cancelled by the drain.
    Essential,
    /// Refused from the resign on (cache fills while the app is in use).
    Optional,
}

impl From<CacheWriteClass> for WriteClass {
    fn from(class: CacheWriteClass) -> Self {
        match class {
            CacheWriteClass::Essential => WriteClass::Essential,
            CacheWriteClass::Optional => WriteClass::Optional,
        }
    }
}

/// Whether a read is still admitted while the app resigns active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CacheReadClass {
    Required,
    /// Refused from the resign on and interrupted at once by the drain.
    Speculative,
}

impl From<CacheReadClass> for ReadClass {
    fn from(class: CacheReadClass) -> Self {
        match class {
            CacheReadClass::Required => ReadClass::Required,
            CacheReadClass::Speculative => ReadClass::Speculative,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CachedDelta {
    pub seq: u64,
    pub payload: Vec<u8>,
}

/// One write of a scope. A `write` or `write_batch` commits whole or not at all.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CacheWriteOp {
    /// Replace the scope's baseline: its deltas are dropped and its cursor becomes `seq`.
    ReplaceBaseline {
        scope: String,
        seq: u64,
        payload: Vec<u8>,
    },
    /// Append deltas `expected_cursor + 1 ..`; refused unchanged when the stored cursor differs or a seq skips.
    AppendDeltas {
        scope: String,
        expected_cursor: u64,
        deltas: Vec<CachedDelta>,
    },
    RemoveScope {
        scope: String,
    },
}

impl From<CacheWriteOp> for CacheWrite {
    fn from(op: CacheWriteOp) -> Self {
        match op {
            CacheWriteOp::ReplaceBaseline {
                scope,
                seq,
                payload,
            } => CacheWrite::ReplaceBaseline {
                scope,
                seq,
                payload,
            },
            CacheWriteOp::AppendDeltas {
                scope,
                expected_cursor,
                deltas,
            } => CacheWrite::AppendDeltas {
                scope,
                expected_cursor,
                deltas: deltas
                    .into_iter()
                    .map(|d| Delta {
                        seq: d.seq,
                        payload: d.payload,
                    })
                    .collect(),
            },
            CacheWriteOp::RemoveScope { scope } => CacheWrite::RemoveScope { scope },
        }
    }
}

/// A scope read in one read transaction: baseline, every delta after it, and the cursor.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CachedScope {
    pub scope: String,
    pub baseline_seq: u64,
    pub baseline: Vec<u8>,
    pub deltas: Vec<CachedDelta>,
    pub cursor_seq: u64,
    /// Generation of the write that last changed the scope.
    pub generation: u64,
}

impl From<ScopeSnapshot> for CachedScope {
    fn from(snap: ScopeSnapshot) -> Self {
        let ScopeSnapshot {
            scope,
            baseline_seq,
            baseline,
            deltas,
            cursor_seq,
            generation,
        } = snap;
        CachedScope {
            scope,
            baseline_seq,
            baseline,
            deltas: deltas
                .into_iter()
                .map(|Delta { seq, payload }| CachedDelta { seq, payload })
                .collect(),
            cursor_seq,
            generation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CacheWriteReceipt {
    pub generation: u64,
    /// Time from `BEGIN IMMEDIATE` returning to `COMMIT` returning.
    pub tx_micros: u64,
}

/// A scope whose stored cursor is not its baseline plus a contiguous run of deltas.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CacheViolation {
    pub scope: String,
    pub detail: String,
}

/// What a resign, return or activation did to the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CacheLifecycleOutcome {
    Applied,
    /// The cache was already in this state, or the call had nothing to return from.
    NoChange,
    /// A return during a drain: the drain closes first, then the cache reopens on first use.
    Deferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CacheTransition {
    /// The generation after the call: new work must carry it.
    pub generation: u64,
    pub outcome: CacheLifecycleOutcome,
    pub phase: CachePhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CacheQuiesceOutcome {
    /// This call drained and closed every connection.
    Closed,
    /// An `sqlite3_close` failed: a handle (and its locks) stays for the life of the process. The app is not
    /// safe to suspend; the cache is `Faulted`.
    CloseFailed,
    /// Another call was draining; this one shortened its deadline and waited for it.
    Joined,
    AlreadyQuiescent,
    /// The app is not in the background (a late expiration handler): nothing closed.
    Stale,
    /// The cache was never opened (or is closed): nothing to close, no file handle.
    NothingOpen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CacheCheckpoint {
    /// Every WAL frame was copied into the database.
    pub complete: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

impl From<CheckpointResult> for CacheCheckpoint {
    fn from(checkpoint: CheckpointResult) -> Self {
        CacheCheckpoint {
            complete: checkpoint.complete,
            log_frames: checkpoint.log_frames,
            checkpointed_frames: checkpoint.checkpointed_frames,
        }
    }
}

/// What a background, expiration or close call did. Safe to suspend when `open_connections_after` and
/// `active_transactions_after` are 0.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CacheQuiesceReport {
    pub outcome: CacheQuiesceOutcome,
    pub generation: u64,
    pub phase: CachePhase,
    /// Admitted writes that finished during the drain.
    pub drained_writes: u32,
    /// Admitted writes cancelled at the deadline (rolled back, never committed).
    pub cancelled_writes: u32,
    pub interrupted_reads: u32,
    pub deadline_expired: bool,
    pub checkpoint: Option<CacheCheckpoint>,
    /// A return arrived during the drain; the cache reopens on first use.
    pub resumed_during_drain: bool,
    pub open_connections_after: u32,
    pub active_transactions_after: u32,
    pub close_failures: u32,
    pub elapsed_micros: u64,
}

impl CacheQuiesceReport {
    pub(super) fn from_crate(report: QuiesceReport, phase: CachePhase) -> Self {
        let QuiesceReport {
            outcome,
            generation,
            phase: _,
            drained_writes,
            cancelled_writes,
            interrupted_reads,
            deadline_expired,
            checkpoint,
            resumed_during_drain,
            open_connections_after,
            active_transactions_after,
            close_failures,
            elapsed_micros,
        } = report;
        CacheQuiesceReport {
            outcome: match outcome {
                QuiesceOutcome::Closed => CacheQuiesceOutcome::Closed,
                QuiesceOutcome::CloseFailed => CacheQuiesceOutcome::CloseFailed,
                QuiesceOutcome::Joined => CacheQuiesceOutcome::Joined,
                QuiesceOutcome::AlreadyQuiescent => CacheQuiesceOutcome::AlreadyQuiescent,
                QuiesceOutcome::Stale => CacheQuiesceOutcome::Stale,
            },
            generation,
            phase,
            drained_writes,
            cancelled_writes,
            interrupted_reads,
            deadline_expired,
            checkpoint: checkpoint.map(CacheCheckpoint::from),
            resumed_during_drain,
            open_connections_after,
            active_transactions_after,
            close_failures,
            elapsed_micros,
        }
    }

    pub(super) fn untouched(
        outcome: CacheQuiesceOutcome,
        generation: u64,
        phase: CachePhase,
    ) -> Self {
        CacheQuiesceReport {
            outcome,
            generation,
            phase,
            drained_writes: 0,
            cancelled_writes: 0,
            interrupted_reads: 0,
            deadline_expired: false,
            checkpoint: None,
            resumed_during_drain: false,
            open_connections_after: 0,
            active_transactions_after: 0,
            close_failures: 0,
            elapsed_micros: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConversationCacheStats {
    pub phase: CachePhase,
    pub generation: u64,
    /// The SQLite file was opened at least once by this cache.
    pub opened: bool,
    pub open_connections: u32,
    pub active_transactions: u32,
    pub pending_writes: u32,
    pub active_reads: u32,
    pub committed_writes: u64,
    /// p99 of writer transaction time over the last 4096 commits.
    pub tx_p99_micros: u64,
    pub tx_max_micros: u64,
    pub close_failures: u32,
    /// Size of the persisted `-wal` file (0 before the file was opened by this cache).
    pub wal_bytes: u64,
    /// Checkpoints a reader kept from completing. A count that keeps growing means a read transaction stays open.
    pub incomplete_checkpoints: u64,
    /// TRUNCATE checkpoints that cut the `-wal` file to zero bytes (past `journal_size_limit_bytes`, on
    /// `did_enter_background` and on `trim_memory`).
    pub wal_truncations: u64,
}

/// What `ConversationCache::trim_memory` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CacheTrimReport {
    /// The cache was open and was trimmed. False when it was never opened, is closed, or the app is in the background
    /// (a trim never opens the file).
    pub ran: bool,
    /// Idle reader connections closed.
    pub closed_readers: u32,
    pub checkpoint: Option<CacheCheckpoint>,
    /// Free pages handed back to the file system.
    pub vacuumed_pages: u64,
    pub wal_bytes_before: u64,
    pub wal_bytes_after: u64,
}

/// Why a conversation cache call did not do its work. `Paused`, `Suspended`, `StaleGeneration`, `Interrupted`
/// and `Busy` are lifecycle refusals: the caller keeps the work and submits it again under the current generation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ConversationCacheError {
    #[error("the app is resigning active: optional work is not admitted")]
    Paused,
    #[error("the cache is closed for the background")]
    Suspended,
    #[error("generation {submitted} is not the current generation {current}")]
    StaleGeneration { submitted: u64, current: u64 },
    #[error("interrupted by the background deadline")]
    Interrupted,
    #[error("another connection held the write lock for {waited_ms} ms")]
    Busy { waited_ms: u64 },
    #[error("a connection failed to close; this cache admits nothing")]
    Faulted,
    #[error("the cache is closed")]
    Closed,
    #[error("scope {scope}: expected cursor {expected}, stored cursor {actual}")]
    CursorMismatch {
        scope: String,
        expected: u64,
        actual: u64,
    },
    #[error("scope {scope}: delta seq {got} does not follow cursor {expected_prev}")]
    SeqGap {
        scope: String,
        expected_prev: u64,
        got: u64,
    },
    #[error("scope {scope} has no baseline")]
    UnknownScope { scope: String },
    #[error("invalid input: {reason}")]
    InvalidInput { reason: String },
    #[error("invalid conversation cache config: {reason}")]
    InvalidConfig { reason: String },
    /// The file could not be opened, read or written (I/O, schema, SQLite).
    #[error("storage: {reason}")]
    Storage { reason: String },
}

impl From<CacheError> for ConversationCacheError {
    fn from(err: CacheError) -> Self {
        match err {
            CacheError::Paused => ConversationCacheError::Paused,
            CacheError::Suspended => ConversationCacheError::Suspended,
            CacheError::Faulted => ConversationCacheError::Faulted,
            CacheError::StaleGeneration { submitted, current } => {
                ConversationCacheError::StaleGeneration { submitted, current }
            }
            CacheError::Interrupted => ConversationCacheError::Interrupted,
            CacheError::Busy { waited_ms } => ConversationCacheError::Busy { waited_ms },
            CacheError::CursorMismatch {
                scope,
                expected,
                actual,
            } => ConversationCacheError::CursorMismatch {
                scope,
                expected,
                actual,
            },
            CacheError::SeqGap {
                scope,
                expected_prev,
                got,
            } => ConversationCacheError::SeqGap {
                scope,
                expected_prev,
                got,
            },
            CacheError::UnknownScope { scope } => ConversationCacheError::UnknownScope { scope },
            CacheError::InvalidInput(reason) => ConversationCacheError::InvalidInput { reason },
            err @ (CacheError::UnsupportedSchema(_)
            | CacheError::NotWal(_)
            | CacheError::NotNormalLocking(_)
            | CacheError::WriterGone
            | CacheError::Sqlite(_)
            | CacheError::Io(_)) => ConversationCacheError::Storage {
                reason: err.to_string(),
            },
        }
    }
}
