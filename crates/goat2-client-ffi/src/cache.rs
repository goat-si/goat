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
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_client_cache::{CacheConfig, CacheWrite, ClientCache, LifecycleOutcome};

#[path = "cache_records.rs"]
mod records;
pub use records::*;
mod cursor_fence;
use cursor_fence::CursorFence;
pub(crate) use cursor_fence::{CARD_CURSOR_PREFIX, card_cursor_machine, remove_card_cursor};

/// Canonical native thread baseline scope key (`"{environment_id}:{thread_id}"`).
#[uniffi::export]
pub fn thread_baseline_scope_key(environment_id: String, thread_id: String) -> String {
    format!("{environment_id}:{thread_id}")
}

/// Legacy RN thread baseline scope key (`JSON.stringify([environment_id, thread_id])`).
#[uniffi::export]
pub fn legacy_thread_baseline_scope_key(environment_id: String, thread_id: String) -> String {
    serde_json::to_string(&(&environment_id, &thread_id))
        .unwrap_or_else(|_| format!("{environment_id}:{thread_id}"))
}

fn check_tid(env: &str, tid: &str) -> Result<(), ConversationCacheError> {
    if env.trim().is_empty() || env.contains('\0') || tid.trim().is_empty() || tid.contains('\0') {
        let reason = "environment_id and thread_id must be non-empty without NUL".into();
        return Err(ConversationCacheError::InvalidInput { reason });
    }
    Ok(())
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
    /// Count of unlocked `ClientCache::open` calls currently in flight (keeps suspension checks
    /// honest and prevents `begin_background_quiesce` from stalling behind `sqlite3_busy_timeout`).
    opening_count: u32,
    closed: bool,
}

/// One SQLite cache file of conversation baselines and deltas, closed whenever the app may be suspended.
#[derive(uniffi::Object)]
pub struct ConversationCache {
    path: PathBuf,
    config: CacheConfig,
    drain_budget_ms: u64,
    /// Single-flight mutex serializing slow-path `ClientCache::open` calls so concurrent callers
    /// never open duplicate SQLite handles. NEVER acquired by lifecycle/quiesce/stats methods.
    open_gate: Mutex<()>,
    /// Notified whenever `State::opening_count` drops to 0 after an unlocked `ClientCache::open`
    /// finishes (or closes its extra handle).
    open_cv: Condvar,
    /// Lock-free mirror of `State::opening_count` so timeout/expiration paths never need to lock
    /// `self.state`.
    opening_atomic: AtomicU32,
    state: Mutex<State>,
    cursor_fence: CursorFence,
}

fn lock(mutex: &Mutex<State>) -> MutexGuard<'_, State> {
    // The state is plain data updated in single assignments; a panic elsewhere never leaves it half-written.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ConversationCache {
    fn phase_of_snapshot(
        closed: bool,
        cache: Option<Arc<ClientCache>>,
        idle: CachePhase,
    ) -> CachePhase {
        if closed {
            return CachePhase::Closed;
        }
        match cache {
            Some(cache) => cache.phase().into(),
            None => idle,
        }
    }

    fn snapshot_phase_inputs(&self) -> (bool, Option<Arc<ClientCache>>, CachePhase) {
        let state = lock(&self.state);
        (state.closed, state.cache.clone(), state.driver.idle_phase())
    }

    /// The open cache for work stamped with `generation`, opening it when the app is out of the background. Refused
    /// optional work never opens the file.
    pub(crate) fn cache_for(
        &self,
        generation: u64,
        admitted_while_resigning: bool,
    ) -> Result<Arc<ClientCache>, ConversationCacheError> {
        // Fast path: already open or immediately refused under `self.state`.
        {
            let state = lock(&self.state);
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
        }

        // Slow path: serialize first-open with `open_gate` (never acquired by lifecycle/quiesce)
        // so concurrent callers never race to open duplicate SQLite handles, while keeping
        // `self.state` unlocked across `ClientCache::open` so `background_time_expiring` never
        // stalls behind `sqlite3_busy_timeout`.
        let _open_gate = self
            .open_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        {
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
            state.opening_count = state.opening_count.saturating_add(1);
            self.opening_atomic.fetch_add(1, Ordering::SeqCst);
        }

        struct OpeningGuard<'a> {
            state: &'a Mutex<State>,
            atomic: &'a AtomicU32,
            cv: &'a Condvar,
        }
        impl Drop for OpeningGuard<'_> {
            fn drop(&mut self) {
                let mut st = lock(self.state);
                st.opening_count = st.opening_count.saturating_sub(1);
                self.atomic.fetch_sub(1, Ordering::SeqCst);
                if st.opening_count == 0 {
                    self.cv.notify_all();
                }
            }
        }
        let _opening = OpeningGuard {
            state: &self.state,
            atomic: &self.opening_atomic,
            cv: &self.open_cv,
        };
        let opened = ClientCache::open(&self.path, generation, self.config.clone())?;

        enum InstallAction {
            Use(Arc<ClientCache>),
            CloseAndErr(ClientCache, ConversationCacheError),
            CloseDuplicateAndUse(ClientCache, Arc<ClientCache>),
        }

        let action = {
            let mut state = lock(&self.state);
            if state.closed {
                InstallAction::CloseAndErr(opened, ConversationCacheError::Closed)
            } else if state.driver.generation != generation {
                let current = state.driver.generation;
                InstallAction::CloseAndErr(
                    opened,
                    ConversationCacheError::StaleGeneration {
                        submitted: generation,
                        current,
                    },
                )
            } else if state.driver.backgrounded {
                InstallAction::CloseAndErr(opened, ConversationCacheError::Suspended)
            } else if let Some(existing) = &state.cache {
                InstallAction::CloseDuplicateAndUse(opened, existing.clone())
            } else {
                if state.driver.resigned {
                    opened.pause_writes(generation);
                }
                let cache = Arc::new(opened);
                state.cache = Some(cache.clone());
                InstallAction::Use(cache)
            }
        };

        match action {
            InstallAction::Use(cache) => Ok(cache),
            InstallAction::CloseAndErr(extra, err) => {
                let _ = extra.quiesce_and_close(generation, 0);
                Err(err)
            }
            InstallAction::CloseDuplicateAndUse(extra, existing) => {
                let _ = extra.quiesce_and_close(generation, 0);
                Ok(existing)
            }
        }
    }

    /// Non-blocking step 1 of `will_resign_active`: updates in-memory driver state under
    /// `self.state` (~50ns) and returns inputs to run `cache.pause_writes` completely unlocked.
    pub(crate) fn begin_resign(&self) -> (Option<Arc<ClientCache>>, u64, bool, bool) {
        let mut state = lock(&self.state);
        if state.closed {
            return (None, state.driver.generation, true, false);
        }
        let changed = !state.driver.resigned;
        state.driver.resign();
        (state.cache.clone(), state.driver.generation, false, changed)
    }

    /// Unlocked step 2 of `will_resign_active`: calls into `goat2-client-cache` without holding
    /// `self.state` or `MegazordInner.lifecycle`.
    pub(crate) fn finish_resign(
        &self,
        prep: (Option<Arc<ClientCache>>, u64, bool, bool),
    ) -> CacheTransition {
        let (cache, generation, closed, changed) = prep;
        if closed {
            return CacheTransition {
                generation,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: CachePhase::Closed,
            };
        }
        let outcome = match cache {
            Some(cache) => match cache.pause_writes(generation) {
                LifecycleOutcome::Applied => CacheLifecycleOutcome::Applied,
                LifecycleOutcome::NoChange
                | LifecycleOutcome::Stale
                | LifecycleOutcome::Deferred => CacheLifecycleOutcome::NoChange,
            },
            None if changed => CacheLifecycleOutcome::Applied,
            None => CacheLifecycleOutcome::NoChange,
        };
        CacheTransition {
            generation,
            outcome,
            phase: self.phase(),
        }
    }

    /// Non-blocking step 1 of foreground/active resume: bumps `driver.generation` under
    /// `self.state` (~50ns) and returns inputs to run `cache.resume_writes` completely unlocked.
    pub(crate) fn begin_resume_any(&self) -> (Option<Arc<ClientCache>>, Option<u64>, u64, bool) {
        let mut state = lock(&self.state);
        if state.closed {
            return (None, None, state.driver.generation, true);
        }
        let bumped = state
            .driver
            .enter_foreground()
            .or_else(|| state.driver.become_active());
        (state.cache.clone(), bumped, state.driver.generation, false)
    }

    /// Unlocked step 2 of resume: calls `cache.resume_writes` and `phase` without holding
    /// `self.state` or `MegazordInner.lifecycle`.
    pub(crate) fn finish_resume(
        &self,
        prep: (Option<Arc<ClientCache>>, Option<u64>, u64, bool),
    ) -> CacheTransition {
        let (cache, bumped, generation, closed) = prep;
        if closed {
            return CacheTransition {
                generation,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: CachePhase::Closed,
            };
        }
        let outcome = match (bumped, cache) {
            (None, _) => CacheLifecycleOutcome::NoChange,
            (Some(_), None) => CacheLifecycleOutcome::Applied,
            (Some(next_gen), Some(cache)) => match cache.resume_writes(next_gen) {
                LifecycleOutcome::Applied => CacheLifecycleOutcome::Applied,
                LifecycleOutcome::Deferred => CacheLifecycleOutcome::Deferred,
                LifecycleOutcome::NoChange | LifecycleOutcome::Stale => {
                    CacheLifecycleOutcome::NoChange
                }
            },
        };
        CacheTransition {
            generation,
            outcome,
            phase: self.phase(),
        }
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
                let phase = self.phase();
                CacheQuiesceReport::from_crate(report, phase)
            }
            None => {
                let mut state = lock(&self.state);
                if state.opening_count > 0 && deadline_ms > 0 {
                    let deadline = Instant::now() + Duration::from_millis(deadline_ms);
                    while state.opening_count > 0 {
                        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                            break;
                        };
                        let (guard, res) = self
                            .open_cv
                            .wait_timeout(state, rem)
                            .unwrap_or_else(PoisonError::into_inner);
                        state = guard;
                        if res.timed_out() {
                            break;
                        }
                    }
                }
                if state.opening_count > 0 {
                    return CacheQuiesceReport {
                        outcome: CacheQuiesceOutcome::Joined,
                        generation: state.driver.generation,
                        phase: CachePhase::Draining,
                        drained_writes: 0,
                        cancelled_writes: 0,
                        interrupted_reads: 0,
                        deadline_expired: true,
                        checkpoint: None,
                        resumed_during_drain: false,
                        open_connections_after: state.opening_count,
                        active_transactions_after: state.opening_count,
                        close_failures: 0,
                        elapsed_micros: 0,
                    };
                }
                if let Some(opened_now) = state.cache.clone() {
                    drop(state);
                    let report = opened_now.quiesce_and_close(generation, deadline_ms);
                    let phase = self.phase();
                    return CacheQuiesceReport::from_crate(report, phase);
                }
                let (cur_gen, closed, idle) = (
                    state.driver.generation,
                    state.closed,
                    state.driver.idle_phase(),
                );
                drop(state);
                CacheQuiesceReport::untouched(
                    CacheQuiesceOutcome::NothingOpen,
                    cur_gen,
                    Self::phase_of_snapshot(closed, None, idle),
                )
            }
        }
    }
    pub(crate) fn commit(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        op: CacheWrite,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let restarted = self.cursor_fence.admit(&op)?;
        let cache = self.cache_for(generation, kind == CacheWriteClass::Essential)?;
        let receipt = cache.write(generation, kind.into(), op)?;
        self.cursor_fence.release(&restarted);
        Ok(CacheWriteReceipt {
            generation: receipt.generation,
            tx_micros: receipt.tx_micros,
        })
    }

    /// Crate-internal step 1 of coordinated dual-SQLite quiesce: atomically marks the driver
    /// backgrounded under lock (non-blocking) and snapshots `(cache, generation, nothing_open)` so
    /// concurrent `resume_writes` can never split pools and in-flight `shutdown`/`open` remains observable.
    pub(crate) fn begin_background_quiesce(&self) -> (Option<Arc<ClientCache>>, u64, bool) {
        let mut state = lock(&self.state);
        if state.closed {
            let nothing_open = state.cache.is_none() && state.opening_count == 0;
            return (state.cache.clone(), state.driver.generation, nothing_open);
        }
        state.driver.background();
        let nothing_open = state.cache.is_none() && state.opening_count == 0;
        (state.cache.clone(), state.driver.generation, nothing_open)
    }

    /// Crate-internal step 2 of coordinated dual-SQLite quiesce: runs the blocking drain unlocked
    /// using the snapshot captured by [`Self::begin_background_quiesce`].
    pub(crate) fn finish_background_quiesce(
        &self,
        cache: Option<Arc<ClientCache>>,
        generation: u64,
        nothing_open: bool,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        if nothing_open && cache.is_none() {
            let (opening, closed, cache_now, idle) = {
                let state = lock(&self.state);
                (
                    state.opening_count,
                    state.closed,
                    state.cache.clone(),
                    state.driver.idle_phase(),
                )
            };
            if opening > 0 {
                return CacheQuiesceReport {
                    outcome: CacheQuiesceOutcome::Joined,
                    generation,
                    phase: CachePhase::Draining,
                    drained_writes: 0,
                    cancelled_writes: 0,
                    interrupted_reads: 0,
                    deadline_expired: true,
                    checkpoint: None,
                    resumed_during_drain: false,
                    open_connections_after: opening,
                    active_transactions_after: opening,
                    close_failures: 0,
                    elapsed_micros: 0,
                };
            }
            return CacheQuiesceReport::untouched(
                CacheQuiesceOutcome::NothingOpen,
                generation,
                Self::phase_of_snapshot(closed, cache_now, idle),
            );
        }
        let clamped = deadline_ms.min(MAX_DRAIN_BUDGET_MS);
        let mut rep = self.quiesce(cache, generation, clamped);
        let opening = self.opening_atomic.load(Ordering::SeqCst);
        if opening > 0 {
            rep.open_connections_after = rep.open_connections_after.max(opening);
            rep.active_transactions_after = rep.active_transactions_after.max(opening);
            rep.phase = CachePhase::Draining;
        }
        rep
    }

    /// Crate-internal wait-free snapshot of an unfinished drain when the caller's bounded wait
    /// budget expired (or thread spawn failed) while SQLite is stuck inside an external busy
    /// timeout. Acquires ZERO mutexes (neither `self.state` nor the core engine mutex).
    pub(crate) fn unfinished_quiesce_report_for(
        &self,
        cache: Option<&Arc<ClientCache>>,
        generation: u64,
    ) -> CacheQuiesceReport {
        let opening = self.opening_atomic.load(Ordering::SeqCst);
        let (open_conns, active_txs) = match cache {
            Some(c) => (c.open_connection_count(), c.active_transaction_count()),
            None => (0, 0),
        };
        let open_conns = open_conns.max(opening).max(1);
        let active_txs = active_txs.max(opening);
        CacheQuiesceReport {
            outcome: CacheQuiesceOutcome::Joined,
            generation,
            phase: CachePhase::Draining,
            drained_writes: 0,
            cancelled_writes: 0,
            interrupted_reads: 0,
            deadline_expired: true,
            checkpoint: None,
            resumed_during_drain: false,
            open_connections_after: open_conns,
            active_transactions_after: active_txs,
            close_failures: 0,
            elapsed_micros: 0,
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
            open_gate: Mutex::new(()),
            open_cv: Condvar::new(),
            opening_atomic: AtomicU32::new(0),
            state: Mutex::new(State {
                driver: Driver::new(),
                cache: None,
                opening_count: 0,
                closed: false,
            }),
            cursor_fence: CursorFence::default(),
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
        let (closed, cache, idle) = self.snapshot_phase_inputs();
        Self::phase_of_snapshot(closed, cache, idle)
    }

    /// SQLite connections open now. 0 means no file handle and no file lock.
    pub fn open_connection_count(&self) -> u32 {
        let state = lock(&self.state);
        state
            .cache
            .as_ref()
            .map_or(0, |cache| cache.open_connection_count())
            .saturating_add(state.opening_count)
    }

    /// Transactions open (or waiting on another process's lock) now.
    pub fn active_transaction_count(&self) -> u32 {
        let state = lock(&self.state);
        state
            .cache
            .as_ref()
            .map_or(0, |cache| cache.active_transaction_count())
            .saturating_add(state.opening_count)
    }

    pub fn stats(&self) -> ConversationCacheStats {
        let (cache, closed, idle, generation) = {
            let state = lock(&self.state);
            (
                state.cache.clone(),
                state.closed,
                state.driver.idle_phase(),
                state.driver.generation,
            )
        };
        match cache {
            Some(cache) => {
                let stats = cache.stats();
                let phase = if closed {
                    CachePhase::Closed
                } else {
                    stats.phase.into()
                };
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
                phase: Self::phase_of_snapshot(closed, None, idle),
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
        self.commit(generation, kind, op.into())
    }

    /// Commits every op in one transaction (at most 1024 ops, 256 deltas per append, 8 MiB of payload).
    pub fn write_batch(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        ops: Vec<CacheWriteOp>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let batch = CacheWrite::Batch(ops.into_iter().map(CacheWrite::from).collect());
        self.commit(generation, kind, batch)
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

    /// Reads a thread baseline checking `"{env}:{thread}"` then legacy RN `JSON.stringify([env,thread])`.
    pub fn load_thread_baseline(
        &self,
        generation: u64,
        kind: CacheReadClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<Option<CachedScope>, ConversationCacheError> {
        check_tid(&environment_id, &thread_id)?;
        let key = format!("{environment_id}:{thread_id}");
        if let Some(hit) = self.load_scope(generation, kind, key)? {
            return Ok(Some(hit));
        }
        let leg = legacy_thread_baseline_scope_key(environment_id, thread_id);
        self.load_scope(generation, kind, leg)
    }

    /// Persists a thread baseline under `"{env}:{thread}"` with bounded LRU eviction (24 ordinary + bots, 3 MiB).
    pub fn save_thread_baseline(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        environment_id: String,
        thread_id: String,
        seq: u64,
        payload: Vec<u8>,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        check_tid(&environment_id, &thread_id)?;
        let scope = format!("{environment_id}:{thread_id}");
        self.commit(
            generation,
            kind,
            CacheWrite::ReplaceBaseline {
                scope,
                seq,
                payload,
            },
        )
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
        let prep = self.begin_resign();
        self.finish_resign(prep)
    }

    /// didEnterBackground / process stop: lets admitted writes finish for `drain_budget_ms`, cancels the rest, and
    /// closes every connection. Returns once none is open (see the report). Nothing opens again until a return.
    pub fn did_enter_background(&self) -> CacheQuiesceReport {
        let (cache, generation) = {
            let mut state = lock(&self.state);
            if state.closed {
                if state.cache.is_none() && state.opening_count == 0 {
                    return CacheQuiesceReport::untouched(
                        CacheQuiesceOutcome::NothingOpen,
                        state.driver.generation,
                        CachePhase::Closed,
                    );
                }
                (state.cache.clone(), state.driver.generation)
            } else {
                state.driver.background();
                (state.cache.clone(), state.driver.generation)
            }
        };
        self.quiesce(cache, generation, self.drain_budget_ms)
    }

    /// The background task's expiration handler: closes now (deadline 0), shortening and joining a running drain.
    /// Does nothing when the app is no longer in the background.
    pub fn background_time_expiring(&self) -> CacheQuiesceReport {
        let (cache, generation, stale_idle) = {
            let state = lock(&self.state);
            if state.closed {
                if state.cache.is_none() && state.opening_count == 0 {
                    return CacheQuiesceReport::untouched(
                        CacheQuiesceOutcome::NothingOpen,
                        state.driver.generation,
                        CachePhase::Closed,
                    );
                }
                (state.cache.clone(), state.driver.generation, None)
            } else if !state.driver.backgrounded {
                (
                    state.cache.clone(),
                    state.driver.generation,
                    Some(state.driver.idle_phase()),
                )
            } else {
                (state.cache.clone(), state.driver.generation, None)
            }
        };
        if let Some(idle) = stale_idle {
            return CacheQuiesceReport::untouched(
                CacheQuiesceOutcome::Stale,
                generation,
                Self::phase_of_snapshot(false, cache, idle),
            );
        }
        self.quiesce(cache, generation, 0)
    }

    /// willEnterForeground / process start: the next generation when the app was in the background.
    pub fn will_enter_foreground(&self) -> CacheTransition {
        let prep = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, None, state.driver.generation, true)
            } else {
                let bumped = state.driver.enter_foreground();
                (state.cache.clone(), bumped, state.driver.generation, false)
            }
        };
        self.finish_resume(prep)
    }

    /// didBecomeActive / host resume: the next generation after a resign that never reached the background.
    pub fn did_become_active(&self) -> CacheTransition {
        let prep = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, None, state.driver.generation, true)
            } else {
                let bumped = state.driver.become_active();
                (state.cache.clone(), bumped, state.driver.generation, false)
            }
        };
        self.finish_resume(prep)
    }

    /// Closes every connection now (deadline 0) and refuses all later work.
    pub fn shutdown(&self) -> CacheQuiesceReport {
        let (cache, generation) = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.driver.background();
            // Keep `state.cache` observable until shutdown completes so concurrent
            // `open_connection_count()` / `background_time_expiring()` never report false 0s
            // while an in-flight write or drain is still closing SQLite descriptors.
            (state.cache.clone(), state.driver.generation)
        };
        match cache {
            Some(cache) => {
                let mut rep = CacheQuiesceReport::from_crate(
                    cache.quiesce_and_close(generation, 0),
                    CachePhase::Closed,
                );
                let mut state = lock(&self.state);
                if state.opening_count > 0 {
                    rep.open_connections_after =
                        rep.open_connections_after.max(state.opening_count);
                    rep.active_transactions_after =
                        rep.active_transactions_after.max(state.opening_count);
                } else if rep.open_connections_after == 0
                    && rep.active_transactions_after == 0
                    && cache.open_connection_count() == 0
                    && cache.active_transaction_count() == 0
                {
                    state.cache = None;
                }
                rep
            }
            None => {
                let state = lock(&self.state);
                if state.opening_count > 0 {
                    return CacheQuiesceReport {
                        outcome: CacheQuiesceOutcome::Joined,
                        generation,
                        phase: CachePhase::Closed,
                        drained_writes: 0,
                        cancelled_writes: 0,
                        interrupted_reads: 0,
                        deadline_expired: true,
                        checkpoint: None,
                        resumed_during_drain: false,
                        open_connections_after: state.opening_count,
                        active_transactions_after: state.opening_count,
                        close_failures: 0,
                        elapsed_micros: 0,
                    };
                }
                CacheQuiesceReport::untouched(
                    CacheQuiesceOutcome::NothingOpen,
                    generation,
                    CachePhase::Closed,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_bump_per_return_whatever_the_order() {
        let mut d = Driver::new();
        d.resign();
        d.background();
        assert_eq!((d.enter_foreground(), d.become_active()), (Some(2), None));
        d.resign();
        assert_eq!((d.enter_foreground(), d.become_active()), (None, Some(3)));
        d.background();
        assert_eq!((d.become_active(), d.enter_foreground()), (Some(4), None));
    }
}
