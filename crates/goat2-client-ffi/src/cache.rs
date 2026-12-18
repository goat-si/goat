//! The conversation cache (Part 12 P12-15): `goat2-client-cache` for Swift and Kotlin, driven by the app lifecycle.
//!
//! iOS terminates a suspended app with `0xdead10cc` when it still holds a file lock, and an open SQLite WAL connection
//! always holds one. [ConversationCache] therefore owns the lifecycle generation and opens the cache only while the
//! app is out of the background, and the native lifecycle hooks drive it through five calls:
//!
//! | iOS | Android | call | cache |
//! |---|---|---|---|
//! | willResignActive | process ON_PAUSE | [ConversationCache::will_resign_active] | optional work refused (Quiescing) |
//! | didEnterBackground | process ON_STOP | [ConversationCache::did_enter_background] | drain (20 ms), close every connection (Quiescent) |
//! | background task expiration | none | [ConversationCache::background_time_expiring] | close now; joins a drain running on another thread |
//! | willEnterForeground | process ON_START | [ConversationCache::will_enter_foreground] | generation + 1; reopens on first use |
//! | didBecomeActive | process ON_RESUME | [ConversationCache::did_become_active] | generation + 1 only after a resign that never reached the background |
//!
//! The generation moves once per return to the foreground, so foreground work stamped right after the return is
//! never refused by a second bump. Work methods take the generation the work began under; work stamped before a return
//! gets `StaleGeneration` and never commits, including a write whose COMMIT the return overtakes. The phone hosts stamp
//! each call when it runs (`generation()` on their work queue): they write whole baselines, which stay valid across a
//! return, so the fence they need is the one inside the call.
//!
//! Locking: one facade mutex covers the generation, the lazy open (the writer connection and the schema check, bounded
//! by the 50 ms busy timeout) and the non-blocking crate calls `pause_writes` / `resume_writes` (so the generation and
//! the cache's epoch move together). It is never held across a drain, a write or a read, so an expiration call from
//! another thread never waits behind the drain it shortens (iOS's NativeSuspension calls it on its lifecycle queue,
//! after the bounded drain), and no foreign callback exists. Every method blocks: call it from a background queue or
//! thread, never the main thread.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_client_cache::{
    CacheConfig, CacheError, CacheWrite, CheckpointResult, ClientCache, Delta, LifecycleOutcome,
    Phase, QuiesceOutcome, QuiesceReport, ReadClass, ScopeSnapshot, WriteClass,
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
    fn validate(&self) -> Result<CacheConfig, String> {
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
    fn from_crate(report: QuiesceReport, phase: CachePhase) -> Self {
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

    fn untouched(outcome: CacheQuiesceOutcome, generation: u64, phase: CachePhase) -> Self {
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

/// The app's place in its lifecycle, as the five native calls report it. Pure: no I/O, no lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Driver {
    generation: u64,
    /// willResignActive (or host pause) since the last return.
    resigned: bool,
    /// didEnterBackground (or process stop) since the last return.
    backgrounded: bool,
}

impl Driver {
    fn new() -> Self {
        Driver {
            generation: 1,
            resigned: false,
            backgrounded: false,
        }
    }

    fn resign(&mut self) {
        self.resigned = true;
    }

    fn background(&mut self) {
        self.resigned = true;
        self.backgrounded = true;
    }

    /// willEnterForeground: a new generation when the app comes back from the background.
    fn enter_foreground(&mut self) -> Option<u64> {
        if !self.backgrounded {
            return None;
        }
        self.backgrounded = false;
        self.resigned = false;
        self.generation += 1;
        Some(self.generation)
    }

    /// didBecomeActive: a new generation only when no willEnterForeground already gave one for this return.
    fn become_active(&mut self) -> Option<u64> {
        if !self.resigned && !self.backgrounded {
            return None;
        }
        self.backgrounded = false;
        self.resigned = false;
        self.generation += 1;
        Some(self.generation)
    }

    /// The phase of a cache that is not open.
    fn idle_phase(&self) -> CachePhase {
        if self.backgrounded {
            CachePhase::Quiescent
        } else if self.resigned {
            CachePhase::Quiescing
        } else {
            CachePhase::Active
        }
    }
}

struct State {
    driver: Driver,
    /// Opened lazily by the first admitted operation while the app is not in the background.
    cache: Option<Arc<ClientCache>>,
    closed: bool,
}

/// One SQLite cache file of conversation baselines and deltas, closed whenever the app may be suspended.
#[derive(uniffi::Object)]
pub struct ConversationCache {
    path: PathBuf,
    config: CacheConfig,
    drain_budget_ms: u64,
    state: Mutex<State>,
}

fn lock(mutex: &Mutex<State>) -> MutexGuard<'_, State> {
    // The state is plain data updated in single assignments; a panic elsewhere never leaves it half-written.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ConversationCache {
    fn phase_of(state: &State) -> CachePhase {
        if state.closed {
            return CachePhase::Closed;
        }
        match &state.cache {
            Some(cache) => cache.phase().into(),
            None => state.driver.idle_phase(),
        }
    }

    /// The open cache for work stamped with `generation`, opening it when the app is out of the background. Refused
    /// optional work never opens the file.
    fn cache_for(
        &self,
        generation: u64,
        admitted_while_resigning: bool,
    ) -> Result<Arc<ClientCache>, ConversationCacheError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(ConversationCacheError::Closed);
        }
        let current = state.driver.generation;
        if generation != current {
            return Err(ConversationCacheError::StaleGeneration {
                submitted: generation,
                current,
            });
        }
        if let Some(cache) = &state.cache {
            return Ok(cache.clone());
        }
        if state.driver.backgrounded {
            return Err(ConversationCacheError::Suspended);
        }
        if state.driver.resigned && !admitted_while_resigning {
            return Err(ConversationCacheError::Paused);
        }
        let cache = ClientCache::open(&self.path, generation, self.config.clone())?;
        if state.driver.resigned {
            cache.pause_writes(generation);
        }
        let cache = Arc::new(cache);
        state.cache = Some(cache.clone());
        Ok(cache)
    }

    fn transition(state: &State, outcome: CacheLifecycleOutcome) -> CacheTransition {
        CacheTransition {
            generation: state.driver.generation,
            outcome,
            phase: Self::phase_of(state),
        }
    }

    /// A return (`generation` is the new one): the cache's epoch moves under the facade lock with the generation.
    fn resume(state: &State, generation: Option<u64>) -> CacheTransition {
        let outcome = match (generation, &state.cache) {
            (None, _) => CacheLifecycleOutcome::NoChange,
            (Some(_), None) => CacheLifecycleOutcome::Applied,
            (Some(generation), Some(cache)) => match cache.resume_writes(generation) {
                LifecycleOutcome::Applied => CacheLifecycleOutcome::Applied,
                LifecycleOutcome::Deferred => CacheLifecycleOutcome::Deferred,
                LifecycleOutcome::NoChange | LifecycleOutcome::Stale => {
                    CacheLifecycleOutcome::NoChange
                }
            },
        };
        Self::transition(state, outcome)
    }

    fn quiesce(
        &self,
        cache: Option<Arc<ClientCache>>,
        generation: u64,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        match cache {
            Some(cache) => {
                let report = cache.quiesce_and_close(generation, deadline_ms);
                let phase = Self::phase_of(&lock(&self.state));
                CacheQuiesceReport::from_crate(report, phase)
            }
            None => {
                let state = lock(&self.state);
                CacheQuiesceReport::untouched(
                    CacheQuiesceOutcome::NothingOpen,
                    state.driver.generation,
                    Self::phase_of(&state),
                )
            }
        }
    }
}

#[uniffi::export]
impl ConversationCache {
    /// A cache for the SQLite file at `path` (its directory must exist). Does no I/O: the file is opened by the first
    /// operation the lifecycle admits, never while the app is in the background.
    #[uniffi::constructor]
    pub fn new(
        path: String,
        config: ConversationCacheConfig,
    ) -> Result<Arc<Self>, ConversationCacheError> {
        let cache_config = config
            .validate()
            .map_err(|reason| ConversationCacheError::InvalidConfig { reason })?;
        if path.is_empty() {
            return Err(ConversationCacheError::InvalidInput {
                reason: "empty path".to_owned(),
            });
        }
        Ok(Arc::new(ConversationCache {
            path: PathBuf::from(path),
            config: cache_config,
            drain_budget_ms: config.drain_budget_ms,
            state: Mutex::new(State {
                driver: Driver::new(),
                cache: None,
                closed: false,
            }),
        }))
    }

    pub fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// The generation new work must carry: read it when the work begins.
    pub fn generation(&self) -> u64 {
        lock(&self.state).driver.generation
    }

    pub fn phase(&self) -> CachePhase {
        Self::phase_of(&lock(&self.state))
    }

    /// SQLite connections open now. 0 means no file handle and no file lock.
    pub fn open_connection_count(&self) -> u32 {
        lock(&self.state)
            .cache
            .as_ref()
            .map_or(0, |cache| cache.open_connection_count())
    }

    /// Transactions open (or waiting on another process's lock) now.
    pub fn active_transaction_count(&self) -> u32 {
        lock(&self.state)
            .cache
            .as_ref()
            .map_or(0, |cache| cache.active_transaction_count())
    }

    pub fn stats(&self) -> ConversationCacheStats {
        let (cache, phase, generation) = {
            let state = lock(&self.state);
            (
                state.cache.clone(),
                Self::phase_of(&state),
                state.driver.generation,
            )
        };
        match cache {
            Some(cache) => {
                let stats = cache.stats();
                ConversationCacheStats {
                    phase,
                    generation,
                    opened: true,
                    open_connections: stats.open_connections,
                    active_transactions: stats.active_transactions,
                    pending_writes: stats.pending_writes,
                    active_reads: stats.active_reads,
                    committed_writes: stats.committed_writes,
                    tx_p99_micros: stats.tx_p99_micros,
                    tx_max_micros: stats.tx_max_micros,
                    close_failures: stats.close_failures,
                    wal_bytes: stats.wal_bytes,
                    incomplete_checkpoints: stats.incomplete_checkpoints,
                    wal_truncations: stats.wal_truncations,
                }
            }
            None => ConversationCacheStats {
                phase,
                generation,
                opened: false,
                open_connections: 0,
                active_transactions: 0,
                pending_writes: 0,
                active_reads: 0,
                committed_writes: 0,
                tx_p99_micros: 0,
                tx_max_micros: 0,
                close_failures: 0,
                wal_bytes: 0,
                incomplete_checkpoints: 0,
                wal_truncations: 0,
            },
        }
    }

    /// Memory pressure (iOS memory warning, Android onTrimMemory): closes idle readers, frees pages, truncates the
    /// `-wal` file to zero bytes when no other process holds WAL frames, and releases SQLite's spare heap. Never opens
    /// the file and never throws; waits for queued writes ahead of it, so call it from the cache's work queue.
    pub fn trim_memory(&self) -> CacheTrimReport {
        let cache = lock(&self.state).cache.clone();
        let report = cache.map(|cache| cache.trim_memory());
        match report {
            Some(report) => CacheTrimReport {
                ran: report.ran,
                closed_readers: report.closed_readers,
                checkpoint: report.checkpoint.map(CacheCheckpoint::from),
                vacuumed_pages: report.vacuumed_pages,
                wal_bytes_before: report.wal_bytes_before,
                wal_bytes_after: report.wal_bytes_after,
            },
            None => CacheTrimReport {
                ran: false,
                closed_readers: 0,
                checkpoint: None,
                vacuumed_pages: 0,
                wal_bytes_before: 0,
                wal_bytes_after: 0,
            },
        }
    }

    /// Commits `op` in one transaction.
    pub fn write(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        op: CacheWriteOp,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheWriteClass::Essential)?;
        let receipt = cache.write(generation, kind.into(), op.into())?;
        Ok(CacheWriteReceipt {
            generation: receipt.generation,
            tx_micros: receipt.tx_micros,
        })
    }

    /// Commits every op in one transaction (at most 1024 ops, 256 deltas per append, 8 MiB of payload).
    pub fn write_batch(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        ops: Vec<CacheWriteOp>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheWriteClass::Essential)?;
        let batch = CacheWrite::Batch(ops.into_iter().map(CacheWrite::from).collect());
        let receipt = cache.write(generation, kind.into(), batch)?;
        Ok(CacheWriteReceipt {
            generation: receipt.generation,
            tx_micros: receipt.tx_micros,
        })
    }

    /// Baseline, deltas and cursor of one scope from one read transaction; `None` when the scope is not stored.
    pub fn load_scope(
        &self,
        generation: u64,
        kind: CacheReadClass,
        scope: String,
    ) -> Result<Option<CachedScope>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        let stamped = cache.load_scope(generation, kind.into(), &scope)?;
        Ok(stamped.value.map(CachedScope::from))
    }

    pub fn list_scopes(
        &self,
        generation: u64,
        kind: CacheReadClass,
    ) -> Result<Vec<String>, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheReadClass::Required)?;
        Ok(cache.list_scopes(generation, kind.into())?.value)
    }

    /// Every scope whose cursor is not its baseline plus contiguous deltas. Empty when consistent.
    pub fn verify_consistency(
        &self,
        generation: u64,
    ) -> Result<Vec<CacheViolation>, ConversationCacheError> {
        let cache = self.cache_for(generation, true)?;
        Ok(cache
            .verify_consistency(generation)?
            .into_iter()
            .map(|violation| CacheViolation {
                scope: violation.scope,
                detail: violation.detail,
            })
            .collect())
    }

    /// willResignActive / host pause: optional work is refused from now on; admitted work continues.
    pub fn will_resign_active(&self) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let changed = !state.driver.resigned;
        state.driver.resign();
        let generation = state.driver.generation;
        let outcome = match &state.cache {
            Some(cache) => match cache.pause_writes(generation) {
                LifecycleOutcome::Applied => CacheLifecycleOutcome::Applied,
                LifecycleOutcome::NoChange
                | LifecycleOutcome::Stale
                | LifecycleOutcome::Deferred => CacheLifecycleOutcome::NoChange,
            },
            None if changed => CacheLifecycleOutcome::Applied,
            None => CacheLifecycleOutcome::NoChange,
        };
        Self::transition(&state, outcome)
    }

    /// didEnterBackground / process stop: lets admitted writes finish for `drain_budget_ms`, cancels the rest, and
    /// closes every connection. Returns once none is open (see the report). Nothing opens again until a return.
    pub fn did_enter_background(&self) -> CacheQuiesceReport {
        let (cache, generation) = {
            let mut state = lock(&self.state);
            if state.closed {
                return CacheQuiesceReport::untouched(
                    CacheQuiesceOutcome::NothingOpen,
                    state.driver.generation,
                    CachePhase::Closed,
                );
            }
            state.driver.background();
            (state.cache.clone(), state.driver.generation)
        };
        self.quiesce(cache, generation, self.drain_budget_ms)
    }

    /// The background task's expiration handler: closes now (deadline 0), shortening and joining a running drain.
    /// Does nothing when the app is no longer in the background.
    pub fn background_time_expiring(&self) -> CacheQuiesceReport {
        let (cache, generation) = {
            let state = lock(&self.state);
            if state.closed || !state.driver.backgrounded {
                let outcome = if state.closed {
                    CacheQuiesceOutcome::NothingOpen
                } else {
                    CacheQuiesceOutcome::Stale
                };
                return CacheQuiesceReport::untouched(
                    outcome,
                    state.driver.generation,
                    Self::phase_of(&state),
                );
            }
            (state.cache.clone(), state.driver.generation)
        };
        self.quiesce(cache, generation, 0)
    }

    /// willEnterForeground / process start: the next generation when the app was in the background.
    pub fn will_enter_foreground(&self) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let generation = state.driver.enter_foreground();
        Self::resume(&state, generation)
    }

    /// didBecomeActive / host resume: the next generation after a resign that never reached the background.
    pub fn did_become_active(&self) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let generation = state.driver.become_active();
        Self::resume(&state, generation)
    }

    /// Closes every connection now (deadline 0) and refuses all later work.
    pub fn shutdown(&self) -> CacheQuiesceReport {
        let (cache, generation) = {
            let mut state = lock(&self.state);
            if state.closed {
                return CacheQuiesceReport::untouched(
                    CacheQuiesceOutcome::NothingOpen,
                    state.driver.generation,
                    CachePhase::Closed,
                );
            }
            state.closed = true;
            (state.cache.take(), state.driver.generation)
        };
        match cache {
            Some(cache) => {
                let report = cache.quiesce_and_close(generation, 0);
                CacheQuiesceReport::from_crate(report, CachePhase::Closed)
            }
            None => CacheQuiesceReport::untouched(
                CacheQuiesceOutcome::NothingOpen,
                generation,
                CachePhase::Closed,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Driver;

    #[test]
    fn one_bump_per_return_whatever_the_order() {
        let mut d = Driver::new();
        d.resign();
        d.background();
        assert_eq!(d.enter_foreground(), Some(2));
        assert_eq!(d.become_active(), None);
        d.resign();
        assert_eq!(d.enter_foreground(), None);
        assert_eq!(d.become_active(), Some(3));
        // A background whose foreground call was missed still returns once, on activation.
        d.background();
        assert_eq!(d.become_active(), Some(4));
        assert_eq!(d.enter_foreground(), None);
    }
}
