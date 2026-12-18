//! Lock-safe OS suspension lifecycle driver and lazy-open/reopen coordination for `CacheShellHandle`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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
}

impl HandleState {
    pub(crate) fn new(driver: LifecycleDriver) -> Self {
        Self {
            driver,
            store: None,
            closed: false,
        }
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
    fn phase_of(state: &HandleState) -> CachePhase {
        if state.closed {
            return CachePhase::Closed;
        }
        match &state.store {
            Some(store) => store.phase().into(),
            None => state.driver.idle_phase(),
        }
    }

    fn transition(state: &HandleState, outcome: CacheLifecycleOutcome) -> CacheTransition {
        CacheTransition {
            generation: state.driver.generation,
            outcome,
            phase: Self::phase_of(state),
        }
    }

    pub(crate) fn generation_impl(&self) -> u64 {
        lock(&self.state).driver.generation
    }

    pub(crate) fn phase_impl(&self) -> CachePhase {
        Self::phase_of(&lock(&self.state))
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
        let (store, phase, generation) = {
            let state = lock(&self.state);
            (
                state.store.clone(),
                Self::phase_of(&state),
                state.driver.generation,
            )
        };
        match store {
            Some(store) => {
                let s = store.stats();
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
                phase,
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

    fn early_report(state: &HandleState, outcome: CacheQuiesceOutcome) -> CacheQuiesceReport {
        let (open_conns, active_txs, close_failures) = match &state.store {
            Some(store) => {
                let s = store.stats();
                (s.open_connections, s.active_transactions, s.close_failures)
            }
            None => (0, 0, 0),
        };
        early_quiesce_report(
            outcome,
            state.driver.generation,
            Self::phase_of(state),
            open_conns,
            active_txs,
            close_failures,
        )
    }

    pub(crate) fn pause_writes_impl(&self, generation: u64) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed
            || generation < state.driver.generation
            || generation > MAX_SIBLING_GENERATION
        {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let was_resigned = state.driver.resigned;
        if generation > state.driver.generation {
            state.driver.generation = generation;
        }
        state.driver.resign();
        let outcome = match &state.store {
            Some(store) => map_lifecycle_outcome(store.pause_writes(generation)),
            None if was_resigned || state.driver.backgrounded => CacheLifecycleOutcome::NoChange,
            None => CacheLifecycleOutcome::Applied,
        };
        Self::transition(&state, outcome)
    }

    pub(crate) fn quiesce_and_close_impl(
        &self,
        generation: u64,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        let clamped_deadline = deadline_ms.min(MAX_DRAIN_BUDGET_MS);
        let (store, stale_or_closed) = {
            let mut state = lock(&self.state);
            if state.closed {
                return Self::early_report(&state, CacheQuiesceOutcome::NothingOpen);
            }
            if generation < state.driver.generation || generation > MAX_SIBLING_GENERATION {
                (
                    None,
                    Some(Self::early_report(&state, CacheQuiesceOutcome::Stale)),
                )
            } else {
                if generation > state.driver.generation {
                    state.driver.generation = generation;
                }
                state.driver.background();
                (state.store.clone(), None)
            }
        };
        if let Some(early) = stale_or_closed {
            return early;
        }
        self.run_quiesce(store, generation, clamped_deadline)
    }

    pub(crate) fn resume_writes_impl(&self, generation: u64) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed
            || generation <= state.driver.generation
            || generation > MAX_SIBLING_GENERATION
        {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        state.driver.generation = generation;
        state.driver.backgrounded = false;
        state.driver.resigned = false;
        let outcome = match &state.store {
            Some(store) => map_lifecycle_outcome(store.resume_writes(generation)),
            None => CacheLifecycleOutcome::Applied,
        };
        Self::transition(&state, outcome)
    }

    pub(crate) fn will_resign_active_impl(&self) -> CacheTransition {
        let generation = lock(&self.state).driver.generation;
        self.pause_writes_impl(generation)
    }

    pub(crate) fn did_enter_background_impl(&self) -> CacheQuiesceReport {
        let (store, generation) = {
            let mut state = lock(&self.state);
            if state.closed {
                return Self::early_report(&state, CacheQuiesceOutcome::NothingOpen);
            }
            state.driver.background();
            (state.store.clone(), state.driver.generation)
        };
        self.run_quiesce(store, generation, self.drain_budget_ms)
    }

    pub(crate) fn background_time_expiring_impl(&self) -> CacheQuiesceReport {
        let (store, generation) = {
            let state = lock(&self.state);
            if state.closed {
                return Self::early_report(&state, CacheQuiesceOutcome::NothingOpen);
            }
            if !state.driver.backgrounded {
                return Self::early_report(&state, CacheQuiesceOutcome::Stale);
            }
            (state.store.clone(), state.driver.generation)
        };
        self.run_quiesce(store, generation, 0)
    }

    pub(crate) fn will_enter_foreground_impl(&self) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let next = state.driver.enter_foreground();
        Self::apply_resume(&state, next)
    }

    pub(crate) fn did_become_active_impl(&self) -> CacheTransition {
        let mut state = lock(&self.state);
        if state.closed {
            return Self::transition(&state, CacheLifecycleOutcome::NoChange);
        }
        let next = state.driver.become_active();
        Self::apply_resume(&state, next)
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
        let (store, generation) = {
            let mut state = lock(&self.state);
            state.closed = true;
            state.driver.background();
            (state.store.clone(), state.driver.generation)
        };
        self.run_quiesce(store, generation, self.drain_budget_ms)
    }

    fn apply_resume(state: &HandleState, generation: Option<u64>) -> CacheTransition {
        let outcome = match (generation, &state.store) {
            (None, _) => CacheLifecycleOutcome::NoChange,
            (Some(_), None) => CacheLifecycleOutcome::Applied,
            (Some(generation), Some(store)) => {
                map_lifecycle_outcome(store.resume_writes(generation))
            }
        };
        Self::transition(state, outcome)
    }

    fn run_quiesce(
        &self,
        store: Option<Arc<SiblingShellStore>>,
        generation: u64,
        deadline_ms: u64,
    ) -> CacheQuiesceReport {
        match store {
            Some(store) => {
                let report = store.quiesce_and_close(generation, deadline_ms);
                let phase = Self::phase_of(&lock(&self.state));
                quiesce_report_from_crate(report, phase)
            }
            None => {
                let state = lock(&self.state);
                Self::early_report(&state, CacheQuiesceOutcome::NothingOpen)
            }
        }
    }
}
