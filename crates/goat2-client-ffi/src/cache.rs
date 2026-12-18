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

use goat2_client_cache::{CacheConfig, CacheWrite, ClientCache, LifecycleOutcome};

#[path = "cache_records.rs"]
mod records;
pub use records::*;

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
    pub(crate) fn cache_for(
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
    pub(crate) fn commit(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        op: CacheWrite,
    ) -> Result<CacheWriteReceipt, ConversationCacheError> {
        let cache = self.cache_for(generation, kind == CacheWriteClass::Essential)?;
        let receipt = cache.write(generation, kind.into(), op)?;
        Ok(CacheWriteReceipt {
            generation: receipt.generation,
            tx_micros: receipt.tx_micros,
        })
    }

    /// Crate-internal coordinated quiesce with explicit bounded deadline (`M1-INT` dual-SQLite
    /// `0xdead10cc` fanout). Marks the driver backgrounded under lock, then closes connections
    /// within `deadline_ms.min(MAX_DRAIN_BUDGET_MS)` without holding the facade mutex.
    pub(crate) fn quiesce_with_deadline(&self, deadline_ms: u64) -> CacheQuiesceReport {
        let clamped = deadline_ms.min(MAX_DRAIN_BUDGET_MS);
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
        self.quiesce(cache, generation, clamped)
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
