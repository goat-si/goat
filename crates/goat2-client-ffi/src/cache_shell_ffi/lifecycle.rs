//! Lock-safe OS suspension lifecycle driver and lazy-open/reopen coordination for `CacheShellHandle`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_client_cache::LifecycleOutcome;
use goat2_client_cache::kv::MAX_SIBLING_GENERATION;
use goat2_client_cache::legacy_import::SiblingShellStore;

use crate::cache::{
    CacheLifecycleOutcome, CachePhase, CacheQuiesceOutcome, CacheQuiesceReport, CacheTransition,
    MAX_DRAIN_BUDGET_MS,
};
use crate::cache_shell_ffi::CacheShellHandle;
use crate::cache_shell_ffi::convert::{early_quiesce_report, quiesce_report_from_crate};
use crate::cache_shell_ffi::types::{CacheShellError, CacheShellStats};
use crate::cache_shell_ffi::write_queue::ShellWriteQueue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LifecycleDriver {
    pub(crate) generation: u64,
    pub(crate) resigned: bool,
    pub(crate) backgrounded: bool,
}

impl LifecycleDriver {
    pub(crate) fn new() -> Self {
        Self {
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

    fn enter_foreground(&mut self) -> Option<u64> {
        if !self.backgrounded {
            return None;
        }
        let next = self
            .generation
            .checked_add(1)
            .filter(|&g| g <= MAX_SIBLING_GENERATION)?;
        self.backgrounded = false;
        self.resigned = false;
        self.generation = next;
        Some(self.generation)
    }

    fn become_active(&mut self) -> Option<u64> {
        if !self.resigned && !self.backgrounded {
            return None;
        }
        let next = self
            .generation
            .checked_add(1)
            .filter(|&g| g <= MAX_SIBLING_GENERATION)?;
        self.backgrounded = false;
        self.resigned = false;
        self.generation = next;
        Some(self.generation)
    }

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

pub(crate) struct HandleState {
    pub(crate) driver: LifecycleDriver,
    pub(crate) store: Option<Arc<SiblingShellStore>>,
    pub(crate) closed: bool,
    pub(crate) shell_write_queue: Arc<ShellWriteQueue>,
}

impl HandleState {
    pub(crate) fn new(driver: LifecycleDriver) -> Self {
        Self {
            driver,
            store: None,
            closed: false,
            shell_write_queue: Arc::new(ShellWriteQueue::new()),
        }
    }
}

impl Drop for HandleState {
    fn drop(&mut self) {
        self.shell_write_queue.begin_shutdown();
        if let Some(store) = self.store.as_ref() {
            let _ = store.quiesce_and_close(self.driver.generation, 50);
        }
        let _ = self
            .shell_write_queue
            .wait_idle_until(Instant::now() + Duration::from_millis(50));
        self.shell_write_queue.join_if_idle();
    }
}

fn lock(mutex: &Mutex<HandleState>) -> MutexGuard<'_, HandleState> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn map_lifecycle_outcome(outcome: LifecycleOutcome) -> CacheLifecycleOutcome {
    match outcome {
        LifecycleOutcome::Applied => CacheLifecycleOutcome::Applied,
        LifecycleOutcome::Deferred => CacheLifecycleOutcome::Deferred,
        LifecycleOutcome::NoChange | LifecycleOutcome::Stale => CacheLifecycleOutcome::NoChange,
    }
}

impl CacheShellHandle {
    fn phase_of_snapshot(
        closed: bool,
        store: Option<Arc<SiblingShellStore>>,
        idle: CachePhase,
    ) -> CachePhase {
        if closed {
            return CachePhase::Closed;
        }
        match store {
            Some(store) => store.phase().into(),
            None => idle,
        }
    }

    pub(crate) fn generation_impl(&self) -> u64 {
        lock(&self.state).driver.generation
    }

    pub(crate) fn shell_write_queue(&self) -> Arc<ShellWriteQueue> {
        Arc::clone(&lock(&self.state).shell_write_queue)
    }

    pub(crate) fn phase_impl(&self) -> CachePhase {
        let (closed, store, idle) = {
            let state = lock(&self.state);
            (state.closed, state.store.clone(), state.driver.idle_phase())
        };
        Self::phase_of_snapshot(closed, store, idle)
    }

    pub(crate) fn open_connection_count_impl(&self) -> u32 {
        lock(&self.state)
            .store
            .as_ref()
            .map_or(0, |s| s.open_connection_count())
    }

    pub(crate) fn active_transaction_count_impl(&self) -> u32 {
        lock(&self.state)
            .store
            .as_ref()
            .map_or(0, |s| s.active_transaction_count())
    }

    pub(crate) fn stats_impl(&self) -> CacheShellStats {
        let (store, closed, idle, generation) = {
            let state = lock(&self.state);
            (
                state.store.clone(),
                state.closed,
                state.driver.idle_phase(),
                state.driver.generation,
            )
        };
        match store {
            Some(store) => {
                let s = store.stats();
                let phase = if closed {
                    CachePhase::Closed
                } else {
                    s.phase.into()
                };
                CacheShellStats {
                    phase,
                    generation,
                    opened: s.opened,
                    open_connections: s.open_connections,
                    active_transactions: s.active_transactions,
                    pending_writes: s.pending_writes,
                    active_reads: s.active_reads,
                    committed_writes: s.committed_writes,
                    close_failures: s.close_failures,
                }
            }
            None => CacheShellStats {
                phase: Self::phase_of_snapshot(closed, None, idle),
                generation,
                opened: false,
                open_connections: 0,
                active_transactions: 0,
                pending_writes: 0,
                active_reads: 0,
                committed_writes: 0,
                close_failures: 0,
            },
        }
    }

    /// Returns the store for work stamped with `generation`, lazily initializing it while the app
    /// is out of the background. Refused optional work never touches disk.
    pub(crate) fn store_for_impl(
        &self,
        generation: u64,
        admitted_while_resigning: bool,
    ) -> Result<Arc<SiblingShellStore>, CacheShellError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(CacheShellError::Closed);
        }
        let current = state.driver.generation;
        if generation != current {
            return Err(CacheShellError::StaleGeneration {
                submitted: generation,
                current,
            });
        }
        if let Some(store) = &state.store {
            return Ok(Arc::clone(store));
        }
        if state.driver.backgrounded {
            return Err(CacheShellError::Suspended);
        }
        if state.driver.resigned && !admitted_while_resigning {
            return Err(CacheShellError::Paused);
        }
        let store = SiblingShellStore::open_lazy(&self.path, generation, self.config.clone());
        if state.driver.resigned {
            store.pause_writes(generation);
        }
        let store = Arc::new(store);
        state.store = Some(Arc::clone(&store));
        Ok(store)
    }

    fn early_report_unlocked(&self, outcome: CacheQuiesceOutcome) -> CacheQuiesceReport {
        let (store, generation, closed, idle) = {
            let state = lock(&self.state);
            (
                state.store.clone(),
                state.driver.generation,
                state.closed,
                state.driver.idle_phase(),
            )
        };
        let (phase, open_conns, active_txs, close_failures) = match store {
            Some(store) => {
                let s = store.stats();
                let phase = if closed {
                    CachePhase::Closed
                } else {
                    s.phase.into()
                };
                (
                    phase,
                    s.open_connections,
                    s.active_transactions,
                    s.close_failures,
                )
            }
            None => (Self::phase_of_snapshot(closed, None, idle), 0, 0, 0),
        };
        early_quiesce_report(
            outcome,
            generation,
            phase,
            open_conns,
            active_txs,
            close_failures,
        )
    }

    /// Non-blocking step 1 of `will_resign_active`: updates in-memory driver under `self.state`
    /// (~50ns) and returns inputs to run `store.pause_writes` completely unlocked.
    pub(crate) fn begin_resign(&self) -> (Option<Arc<SiblingShellStore>>, u64, bool, bool) {
        let mut state = lock(&self.state);
        if state.closed {
            return (None, state.driver.generation, true, false);
        }
        let changed = !state.driver.resigned && !state.driver.backgrounded;
        state.driver.resign();
        (state.store.clone(), state.driver.generation, false, changed)
    }

    /// Unlocked step 2 of `will_resign_active`: calls into `SiblingShellStore` without holding
    /// `self.state` or `MegazordInner.lifecycle`.
    pub(crate) fn finish_resign(
        &self,
        prep: (Option<Arc<SiblingShellStore>>, u64, bool, bool),
    ) -> CacheTransition {
        let (store, generation, closed, changed) = prep;
        if closed {
            return CacheTransition {
                generation,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: CachePhase::Closed,
            };
        }
        let outcome = match store {
            Some(store) => map_lifecycle_outcome(store.pause_writes(generation)),
            None if changed => CacheLifecycleOutcome::Applied,
            None => CacheLifecycleOutcome::NoChange,
        };
        CacheTransition {
            generation,
            outcome,
            phase: self.phase_impl(),
        }
    }

    /// Non-blocking step 1 of foreground/active resume: bumps `driver.generation` under
    /// `self.state` (~50ns) and returns inputs to run `store.resume_writes` completely unlocked.
    pub(crate) fn begin_resume_any(
        &self,
    ) -> (Option<Arc<SiblingShellStore>>, Option<u64>, u64, bool) {
        let mut state = lock(&self.state);
        if state.closed {
            return (None, None, state.driver.generation, true);
        }
        let bumped = state
            .driver
            .enter_foreground()
            .or_else(|| state.driver.become_active());
        (state.store.clone(), bumped, state.driver.generation, false)
    }

    /// Unlocked step 2 of resume: calls `store.resume_writes` and `phase_impl` without holding
    /// `self.state` or `MegazordInner.lifecycle`.
    pub(crate) fn finish_resume(
        &self,
        prep: (Option<Arc<SiblingShellStore>>, Option<u64>, u64, bool),
    ) -> CacheTransition {
        let (store, bumped, generation, closed) = prep;
        if closed {
            return CacheTransition {
                generation,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: CachePhase::Closed,
            };
        }
        let outcome = match (bumped, store) {
            (None, _) => CacheLifecycleOutcome::NoChange,
            (Some(_), None) => CacheLifecycleOutcome::Applied,
            (Some(next_gen), Some(store)) => map_lifecycle_outcome(store.resume_writes(next_gen)),
        };
        CacheTransition {
            generation,
            outcome,
            phase: self.phase_impl(),
        }
    }

    pub(crate) fn pause_writes_impl(&self, generation: u64) -> CacheTransition {
        let (store, cur_gen, rejected, changed) = {
            let mut state = lock(&self.state);
            if state.closed
                || generation < state.driver.generation
                || generation > MAX_SIBLING_GENERATION
            {
                (None, state.driver.generation, true, false)
            } else {
                let was_resigned = state.driver.resigned;
                let was_bg = state.driver.backgrounded;
                if generation > state.driver.generation {
                    state.driver.generation = generation;
                }
                state.driver.resign();
                (
                    state.store.clone(),
                    state.driver.generation,
                    false,
                    !(was_resigned || was_bg),
                )
            }
        };
        if rejected {
            return CacheTransition {
                generation: cur_gen,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: self.phase_impl(),
            };
        }
        let outcome = match store {
            Some(store) => map_lifecycle_outcome(store.pause_writes(generation)),
            None if changed => CacheLifecycleOutcome::Applied,
            None => CacheLifecycleOutcome::NoChange,
        };
        CacheTransition {
            generation: cur_gen,
            outcome,
            phase: self.phase_impl(),
        }
    }

    /// Crate-internal step 1 of coordinated dual-SQLite quiesce: atomically marks the driver
    /// backgrounded under lock (non-blocking) and snapshots `(store, generation, closed)`.
    pub(crate) fn begin_background_quiesce(&self) -> (Option<Arc<SiblingShellStore>>, u64, bool) {
        let mut state = lock(&self.state);
        state.shell_write_queue.clear_queued();
        if state.closed {
            let nothing_open = state.store.is_none();
            return (state.store.clone(), state.driver.generation, nothing_open);
        }
        state.driver.background();
        let nothing_open = state.store.is_none();
        (state.store.clone(), state.driver.generation, nothing_open)
    }

    /// Crate-internal step 2 of coordinated dual-SQLite quiesce: runs the blocking drain unlocked.
    pub(crate) fn finish_background_quiesce(
        &self,
        store: Option<Arc<SiblingShellStore>>,
        generation: u64,
        nothing_open: bool,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        if nothing_open && store.is_none() {
            return self.early_report_unlocked(CacheQuiesceOutcome::NothingOpen);
        }
        let clamped = deadline_ms.min(MAX_DRAIN_BUDGET_MS);
        self.run_quiesce(store, generation, clamped)
    }

    /// Crate-internal wait-free snapshot of an unfinished drain when the caller's bounded wait
    /// budget expired (or thread spawn failed). Acquires ZERO mutexes (neither `self.state` nor
    /// the core engine mutex).
    pub(crate) fn unfinished_quiesce_report_for(
        store: Option<&Arc<SiblingShellStore>>,
        generation: u64,
    ) -> CacheQuiesceReport {
        let (open_conns, active_txs) = match store {
            Some(s) => (s.open_connection_count(), s.active_transaction_count()),
            None => (0, 0),
        };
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
            open_connections_after: open_conns.max(1),
            active_transactions_after: active_txs,
            close_failures: 0,
            elapsed_micros: 0,
        }
    }

    pub(crate) fn quiesce_and_close_impl(
        &self,
        generation: u64,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        let clamped_deadline = deadline_ms.min(MAX_DRAIN_BUDGET_MS);
        let (store, early_outcome) = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, Some(CacheQuiesceOutcome::NothingOpen))
            } else if generation < state.driver.generation || generation > MAX_SIBLING_GENERATION {
                (None, Some(CacheQuiesceOutcome::Stale))
            } else {
                if generation > state.driver.generation {
                    state.driver.generation = generation;
                }
                state.driver.background();
                (state.store.clone(), None)
            }
        };
        if let Some(outcome) = early_outcome {
            return self.early_report_unlocked(outcome);
        }
        self.run_quiesce(store, generation, clamped_deadline)
    }

    pub(crate) fn resume_writes_impl(&self, generation: u64) -> CacheTransition {
        let (store, cur_gen, rejected) = {
            let mut state = lock(&self.state);
            if state.closed
                || generation <= state.driver.generation
                || generation > MAX_SIBLING_GENERATION
            {
                (None, state.driver.generation, true)
            } else {
                state.driver.generation = generation;
                state.driver.backgrounded = false;
                state.driver.resigned = false;
                (state.store.clone(), state.driver.generation, false)
            }
        };
        if rejected {
            return CacheTransition {
                generation: cur_gen,
                outcome: CacheLifecycleOutcome::NoChange,
                phase: self.phase_impl(),
            };
        }
        let outcome = match store {
            Some(store) => map_lifecycle_outcome(store.resume_writes(generation)),
            None => CacheLifecycleOutcome::Applied,
        };
        CacheTransition {
            generation: cur_gen,
            outcome,
            phase: self.phase_impl(),
        }
    }

    pub(crate) fn will_resign_active_impl(&self) -> CacheTransition {
        let prep = self.begin_resign();
        self.finish_resign(prep)
    }

    pub(crate) fn did_enter_background_impl(&self) -> CacheQuiesceReport {
        let (store, generation, closed) = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, state.driver.generation, true)
            } else {
                state.driver.background();
                (state.store.clone(), state.driver.generation, false)
            }
        };
        if closed {
            return self.early_report_unlocked(CacheQuiesceOutcome::NothingOpen);
        }
        self.run_quiesce(store, generation, self.drain_budget_ms)
    }

    pub(crate) fn background_time_expiring_impl(&self) -> CacheQuiesceReport {
        let (store, generation, early) = {
            let state = lock(&self.state);
            if state.closed {
                (
                    None,
                    state.driver.generation,
                    Some(CacheQuiesceOutcome::NothingOpen),
                )
            } else if !state.driver.backgrounded {
                (
                    None,
                    state.driver.generation,
                    Some(CacheQuiesceOutcome::Stale),
                )
            } else {
                (state.store.clone(), state.driver.generation, None)
            }
        };
        if let Some(outcome) = early {
            return self.early_report_unlocked(outcome);
        }
        self.run_quiesce(store, generation, 0)
    }

    pub(crate) fn will_enter_foreground_impl(&self) -> CacheTransition {
        let prep = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, None, state.driver.generation, true)
            } else {
                let next = state.driver.enter_foreground();
                (state.store.clone(), next, state.driver.generation, false)
            }
        };
        self.finish_resume(prep)
    }

    pub(crate) fn did_become_active_impl(&self) -> CacheTransition {
        let prep = {
            let mut state = lock(&self.state);
            if state.closed {
                (None, None, state.driver.generation, true)
            } else {
                let next = state.driver.become_active();
                (state.store.clone(), next, state.driver.generation, false)
            }
        };
        self.finish_resume(prep)
    }

    pub(crate) fn trim_memory_impl(&self) -> Result<u32, CacheShellError> {
        let store = {
            let state = lock(&self.state);
            if state.closed {
                return Err(CacheShellError::Closed);
            }
            state.store.clone()
        };
        match store {
            Some(store) => Ok(store.trim_memory()?),
            None => Ok(0),
        }
    }

    pub(crate) fn shutdown_impl(&self) -> CacheQuiesceReport {
        let (store, generation, queue) = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.driver.background();
            (
                state.store.clone(),
                state.driver.generation,
                Arc::clone(&state.shell_write_queue),
            )
        };
        // Signal shutdown and drop queued jobs BEFORE quiescing, without joining yet, so
        // `run_quiesce` enters `Phase::Draining` and interrupts any in-flight SQLite op at t = 0.
        queue.begin_shutdown();
        let report = self.run_quiesce(store, generation, self.drain_budget_ms);
        queue.join_if_idle();
        report
    }

    fn run_quiesce(
        &self,
        store: Option<Arc<SiblingShellStore>>,
        generation: u64,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        let queue = self.shell_write_queue();
        queue.clear_queued();
        let deadline = Instant::now() + Duration::from_millis(deadline_ms);
        let report = match store {
            Some(store) => {
                // Enter `Phase::Draining`, reject new ops, and arm `sqlite3_interrupt`
                // immediately at t = 0 before waiting for any in-flight `goat-shell-writer` job.
                let report = store.quiesce_and_close(generation, deadline_ms);
                let phase = self.phase_impl();
                quiesce_report_from_crate(report, phase)
            }
            None => self.early_report_unlocked(CacheQuiesceOutcome::NothingOpen),
        };
        if deadline_ms > 0 {
            let _ = queue.wait_idle_until(deadline);
        }
        report
    }
}
