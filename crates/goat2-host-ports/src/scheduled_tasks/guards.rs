//! The scheduled task runner's in-process bookkeeping: ticker backoff, the firings a deleted task
//! leaves queued, and the RAII guards for the ticker, in-flight firings and per-task dispatch.
//! Moved out of goat2-host-core's scheduled_tasks/runner.rs (host-core extraction Wave F).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{InputId, RunId, ThreadId};
use tokio::sync::Notify;

/// Upper bound on ticker sleep duration so injected clocks or external wakeups never stall long.
pub const MAX_TICK_SLEEP: Duration = Duration::from_secs(5);
/// Initial backoff delay when the ticker encounters a store error or an empty claim on a due task.
pub const TICK_ERROR_BACKOFF_INITIAL: Duration = Duration::from_millis(250);

pub fn next_tick_backoff(current: Option<Duration>) -> Duration {
    match current {
        None => TICK_ERROR_BACKOFF_INITIAL.min(MAX_TICK_SLEEP),
        Some(prev) => prev.saturating_mul(2).min(MAX_TICK_SLEEP),
    }
}

/// The ticker's first wait after a Hub timer claim fails; it doubles per failure in a row.
pub const HUB_CLAIM_BACKOFF_FIRST_MS: i64 = 15_000;
/// The longest the ticker waits before asking the Hub again.
pub const HUB_CLAIM_BACKOFF_MAX_MS: i64 = 60_000;

/// Bot timers wait out a failed Hub claim instead of asking every [MAX_TICK_SLEEP]: each claim
/// can hold the Hub's copy lock and export the whole Hub, and a Hub that keeps refusing turned
/// that into a CPU loop (devlog 2026-12-21-host-cpu-autohub-livelock). The timers stay due.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HubClaimBackoff {
    failures: u32,
    retry_at_ms: i64,
}

impl HubClaimBackoff {
    /// Whether the ticker should leave bot timers due without asking the Hub at `now_ms`. A clock
    /// that moved back further than one full wait never blocks.
    pub fn blocked(&self, now_ms: i64) -> bool {
        self.failures > 0
            && now_ms < self.retry_at_ms
            && self.retry_at_ms - now_ms <= HUB_CLAIM_BACKOFF_MAX_MS
    }

    /// Record a Hub claim at `now_ms`: a sealed claim clears the wait, a failure doubles it
    /// (15 s, 30 s, then 60 s).
    pub fn record(&mut self, now_ms: i64, sealed: bool) {
        if sealed {
            *self = Self::default();
            return;
        }
        self.failures = self.failures.saturating_add(1);
        let wait = HUB_CLAIM_BACKOFF_FIRST_MS
            .saturating_mul(1 << (self.failures - 1).min(8))
            .min(HUB_CLAIM_BACKOFF_MAX_MS);
        self.retry_at_ms = now_ms.saturating_add(wait);
    }
}

/// A deleted task's firings that may still wait in a thread's queue: (thread, firing ids).
pub type ScheduleWakes = Vec<(ThreadId, Vec<String>)>;

pub fn add_wake(wakes: &mut ScheduleWakes, thread: ThreadId, firing: &str) {
    match wakes.iter_mut().find(|(t, _)| *t == thread) {
        Some((_, ids)) if ids.iter().any(|id| id == firing) => {}
        Some((_, ids)) => ids.push(firing.to_owned()),
        None => wakes.push((thread, vec![firing.to_owned()])),
    }
}

/// In-flight scheduled task firing tracked for recursive-create prevention and manual coalescing.
#[derive(Debug, Clone)]
pub struct ActiveScheduledRun {
    pub task_id: String,
    pub thread_id: ThreadId,
    pub input_id: Option<InputId>,
    pub run_id: Option<RunId>,
    pub fresh_thread: bool,
    pub webhook: bool,
    /// Internal runs that ended before the watcher settled this firing. A
    /// delayed watcher can still be missing its run id when the guard finishes.
    pub(super) withheld_runs: HashSet<RunId>,
}

/// RAII guard clearing `ScheduledTaskService::running` when the ticker task exits or is aborted.
pub struct RunningGuard(pub Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// RAII guard tracking an in-flight scheduled firing so recursive `schedule.create` is blocked
/// throughout the run and cleaned up automatically when the run settles or is aborted.
pub struct ActiveRunGuard {
    pub map: Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
    pub firing_id: String,
}

impl ActiveRunGuard {
    pub fn register(
        map: &Arc<Mutex<HashMap<String, ActiveScheduledRun>>>,
        task_id: String,
        firing_id: String,
        thread_id: ThreadId,
        fresh_thread: bool,
        webhook: bool,
    ) -> Self {
        let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(
            firing_id.clone(),
            ActiveScheduledRun {
                task_id,
                thread_id,
                input_id: None,
                run_id: None,
                fresh_thread,
                webhook,
                withheld_runs: HashSet::new(),
            },
        );
        Self {
            map: Arc::clone(map),
            firing_id,
        }
    }

    pub fn set_input_and_run(&self, input_id: &InputId, run_id: Option<&RunId>) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.get_mut(&self.firing_id) {
            entry.input_id = Some(input_id.clone());
            if let Some(rid) = run_id {
                entry.run_id = Some(rid.clone());
            }
        }
    }

    pub fn set_run_id(&self, run_id: &RunId) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.get_mut(&self.firing_id) {
            entry.run_id = Some(run_id.clone());
        }
    }
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.firing_id);
    }
}

/// RAII guard preventing concurrent dispatches of the same scheduled task ID.
pub struct DispatchGuard {
    pub set: Arc<Mutex<HashSet<String>>>,
    pub done: Arc<Notify>,
    pub task_id: String,
}

impl DispatchGuard {
    pub fn acquire(
        set: &Arc<Mutex<HashSet<String>>>,
        done: &Arc<Notify>,
        task_id: &str,
    ) -> Option<Self> {
        let mut guard = set.lock().unwrap_or_else(|p| p.into_inner());
        if guard.insert(task_id.to_owned()) {
            Some(Self {
                set: Arc::clone(set),
                done: Arc::clone(done),
                task_id: task_id.to_owned(),
            })
        } else {
            None
        }
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        {
            let mut guard = self.set.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(&self.task_id);
        }
        self.done.notify_waiters();
    }
}
