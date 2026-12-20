//! Reversible 60-second archive teardown grace coordinator.
//!
//! Schedules resource teardown (terminals, device leases, workspace handles) after a configurable
//! grace window (default 60 s) when a thread or workspace is archived, deduplicates repeated
//! archive requests, cancels pending or in-flight teardown cleanly on unarchive/reopen (reverse
//! state), and runs a demand-armed bounded teardown loop that wakes only when work is due.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::cancel::CancellationToken;

/// Default grace period before an archived thread or workspace's runtime resources are torn down.
pub const DEFAULT_ARCHIVE_TEARDOWN_GRACE: Duration = Duration::from_secs(60);
/// Default upper bound for a single teardown callback execution so one wedged daemon never stalls others.
pub const DEFAULT_ARCHIVE_TEARDOWN_STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum number of concurrently pending archive teardowns held in memory.
pub const MAX_PENDING_ARCHIVE_TEARDOWNS: usize = 4096;
/// Default number of due targets claimed per sweep batch.
pub const DEFAULT_ARCHIVE_TEARDOWN_BATCH_SIZE: usize = 64;

/// Result of scheduling an archive teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleOutcome {
    /// Newly queued for teardown after the grace window.
    Scheduled { generation: u64, due_at: Instant },
    /// Target already has a pending teardown; existing generation and deadline were preserved.
    AlreadyScheduled { generation: u64, due_at: Instant },
    /// Pending queue reached its hard capacity ceiling.
    CapacityExceeded { max_pending: usize },
    /// Empty or whitespace-only target identifier.
    InvalidTarget,
}

/// Result of cancelling a scheduled or in-flight archive teardown on unarchive/reopen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelOutcome {
    /// Pending grace timer was removed before teardown started.
    CancelledPending { generation: u64 },
    /// Teardown had already started; its per-item cancellation token was signalled.
    CancelledInFlight { generation: u64 },
    /// No pending or in-flight teardown existed for this target.
    NotPending,
}

/// One due teardown item claimed by [`ArchiveTeardownScheduler::drain_due_at`].
#[derive(Debug, Clone)]
pub struct DueTeardown {
    pub target_id: String,
    pub generation: u64,
    pub archived_at: Instant,
    pub due_at: Instant,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    generation: u64,
    archived_at: Instant,
    due_at: Instant,
}

#[derive(Debug, Clone)]
struct InFlightEntry {
    generation: u64,
    cancel: CancellationToken,
}

#[derive(Debug, Default)]
struct SchedulerState {
    pending: HashMap<String, PendingEntry>,
    in_flight: HashMap<String, InFlightEntry>,
}

/// Deterministic-clock, demand-armed coordinator for reversible 60 s archive teardown grace.
#[derive(Debug)]
pub struct ArchiveTeardownScheduler {
    grace: Duration,
    max_pending: usize,
    next_generation: AtomicU64,
    state: Mutex<SchedulerState>,
    wake: Notify,
    shutdown: CancellationToken,
}

impl Default for ArchiveTeardownScheduler {
    fn default() -> Self {
        Self::new(DEFAULT_ARCHIVE_TEARDOWN_GRACE)
    }
}

impl ArchiveTeardownScheduler {
    /// Creates a scheduler with the given grace duration and default capacity cap.
    pub fn new(grace: Duration) -> Self {
        Self::with_limits(grace, MAX_PENDING_ARCHIVE_TEARDOWNS)
    }

    /// Creates a shared [`Arc`] scheduler with the given grace duration and default capacity cap.
    pub fn new_arc(grace: Duration) -> Arc<Self> {
        Arc::new(Self::new(grace))
    }

    /// Creates a scheduler with explicit grace duration and bounded pending capacity.
    pub fn with_limits(grace: Duration, max_pending: usize) -> Self {
        Self {
            grace,
            max_pending: max_pending.max(1),
            next_generation: AtomicU64::new(1),
            state: Mutex::new(SchedulerState::default()),
            wake: Notify::new(),
            shutdown: CancellationToken::new(),
        }
    }

    pub const fn grace(&self) -> Duration {
        self.grace
    }

    pub const fn max_pending(&self) -> usize {
        self.max_pending
    }

    /// Signals the background [`Self::run_loop`] (if any) to exit promptly.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
        self.wake.notify_waiters();
    }

    /// True once [`Self::shutdown`] has been requested.
    pub fn is_shutdown(&self) -> bool {
        self.shutdown.is_cancelled()
    }

    /// Schedules teardown for `target_id` at `now + grace`.
    ///
    /// Repeated archive calls for an already-pending `target_id` are deduplicated (preserving the
    /// original `generation` and `due_at`), even when the pending table is at `max_pending`.
    pub fn schedule_at(&self, target_id: impl Into<String>, now: Instant) -> ScheduleOutcome {
        let target_id = target_id.into();
        if target_id.trim().is_empty() {
            return ScheduleOutcome::InvalidTarget;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = state.pending.get(&target_id) {
            return ScheduleOutcome::AlreadyScheduled {
                generation: existing.generation,
                due_at: existing.due_at,
            };
        }
        if state.pending.len() >= self.max_pending {
            return ScheduleOutcome::CapacityExceeded {
                max_pending: self.max_pending,
            };
        }
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let due_at = now + self.grace;
        state.pending.insert(
            target_id,
            PendingEntry {
                generation,
                archived_at: now,
                due_at,
            },
        );
        drop(state);
        self.wake.notify_one();
        ScheduleOutcome::Scheduled { generation, due_at }
    }

    /// Wall-clock convenience wrapper around [`Self::schedule_at`].
    pub fn schedule(&self, target_id: impl Into<String>) -> ScheduleOutcome {
        self.schedule_at(target_id, Instant::now())
    }

    /// Reverses pending (and signals any in-flight) archive teardown when a thread/workspace is
    /// unarchived or reopened.
    pub fn cancel(&self, target_id: &str) -> CancelOutcome {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed_pending = state.pending.remove(target_id);
        let active_in_flight = state.in_flight.get(target_id).cloned();
        drop(state);

        if removed_pending.is_some() {
            self.wake.notify_one();
        }
        if let Some(active) = active_in_flight {
            active.cancel.cancel();
            return CancelOutcome::CancelledInFlight {
                generation: active.generation,
            };
        }
        if let Some(removed) = removed_pending {
            return CancelOutcome::CancelledPending {
                generation: removed.generation,
            };
        }
        CancelOutcome::NotPending
    }

    /// Earliest `due_at` across pending entries, or `None` when idle.
    pub fn next_due(&self) -> Option<Instant> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending.values().map(|e| e.due_at).min()
    }

    /// Claims up to `max_batch` due targets (`due_at <= now`) in deterministic `(due_at, generation)`
    /// order and tracks them as in-flight until [`Self::complete_in_flight`] is called.
    pub fn drain_due_at(&self, now: Instant, max_batch: usize) -> Vec<DueTeardown> {
        let limit = max_batch.max(1);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut due_keys: Vec<(Instant, u64, String)> = state
            .pending
            .iter()
            .filter(|(_, entry)| entry.due_at <= now)
            .map(|(k, entry)| (entry.due_at, entry.generation, k.clone()))
            .collect();
        due_keys.sort_by_key(|a| (a.0, a.1));
        due_keys.truncate(limit);

        let mut out = Vec::with_capacity(due_keys.len());
        for (_, _, key) in due_keys {
            if let Some(entry) = state.pending.remove(&key) {
                let cancel = self.shutdown.child_token();
                state.in_flight.insert(
                    key.clone(),
                    InFlightEntry {
                        generation: entry.generation,
                        cancel: cancel.clone(),
                    },
                );
                out.push(DueTeardown {
                    target_id: key,
                    generation: entry.generation,
                    archived_at: entry.archived_at,
                    due_at: entry.due_at,
                    cancel,
                });
            }
        }
        out
    }

    /// Marks an in-flight teardown finished if its generation still matches (ABA-safe).
    pub fn complete_in_flight(&self, target_id: &str, generation: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .in_flight
            .get(target_id)
            .is_some_and(|active| active.generation == generation)
        {
            state.in_flight.remove(target_id);
        }
    }

    pub fn pending_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .len()
    }

    pub fn is_pending(&self, target_id: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .contains_key(target_id)
    }

    pub fn pending_due_at(&self, target_id: &str) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .get(target_id)
            .map(|e| e.due_at)
    }

    /// Spawns [`Self::run_loop`] with the default per-step timeout and batch size.
    pub fn spawn_default_loop<F, Fut>(self: Arc<Self>, executor: F) -> tokio::task::JoinHandle<()>
    where
        F: FnMut(DueTeardown) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        tokio::spawn(self.run_loop(
            DEFAULT_ARCHIVE_TEARDOWN_STEP_TIMEOUT,
            DEFAULT_ARCHIVE_TEARDOWN_BATCH_SIZE,
            executor,
        ))
    }

    /// Runs the demand-armed teardown loop until [`Self::shutdown`] is called.
    ///
    /// Sleeps indefinitely when no archive teardowns are pending, wakes immediately on new
    /// schedules or cancellations, and executes each due item bounded by `step_timeout`.
    pub async fn run_loop<F, Fut>(
        self: Arc<Self>,
        step_timeout: Duration,
        max_batch: usize,
        mut executor: F,
    ) where
        F: FnMut(DueTeardown) -> Fut,
        Fut: Future<Output = ()>,
    {
        loop {
            if self.shutdown.is_cancelled() {
                return;
            }
            let due = self.drain_due_at(Instant::now(), max_batch);
            if !due.is_empty() {
                let mut iter = due.into_iter();
                while let Some(item) = iter.next() {
                    if self.shutdown.is_cancelled() {
                        self.complete_in_flight(&item.target_id, item.generation);
                        for remaining in iter {
                            self.complete_in_flight(&remaining.target_id, remaining.generation);
                        }
                        return;
                    }
                    let target = item.target_id.clone();
                    let generation = item.generation;
                    let item_cancel = item.cancel.clone();
                    let run = executor(item);
                    tokio::pin!(run);
                    tokio::select! {
                        _ = tokio::time::timeout(step_timeout, &mut run) => {}
                        _ = item_cancel.cancelled() => {}
                    }
                    self.complete_in_flight(&target, generation);
                }
                continue;
            }

            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let next_due = self.next_due();
            let now = Instant::now();
            match next_due {
                Some(at) if at <= now => continue,
                Some(at) => {
                    let wait = at.saturating_duration_since(now);
                    tokio::select! {
                        _ = self.shutdown.cancelled() => return,
                        _ = &mut notified => {}
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
                None => {
                    tokio::select! {
                        _ = self.shutdown.cancelled() => return,
                        _ = &mut notified => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn schedules_with_60s_grace_deduplicates_and_drains_when_due() {
        let sched = ArchiveTeardownScheduler::default();
        assert_eq!(sched.grace(), Duration::from_secs(60));
        let t0 = Instant::now();

        let first = sched.schedule_at("thr_1", t0);
        let ScheduleOutcome::Scheduled { generation, due_at } = first else {
            panic!("expected Scheduled, got {first:?}");
        };
        assert_eq!(due_at, t0 + Duration::from_secs(60));
        assert!(sched.is_pending("thr_1"));
        assert_eq!(sched.pending_count(), 1);

        // Repeated archive calls deduplicate without resetting generation or due_at.
        let dup = sched.schedule_at("thr_1", t0 + Duration::from_secs(20));
        assert_eq!(
            dup,
            ScheduleOutcome::AlreadyScheduled { generation, due_at }
        );
        assert_eq!(sched.pending_count(), 1);

        // Not due before 60s.
        assert!(
            sched
                .drain_due_at(t0 + Duration::from_secs(59), 16)
                .is_empty()
        );
        assert_eq!(sched.pending_count(), 1);

        // Due right at 60s.
        let due = sched.drain_due_at(t0 + Duration::from_secs(60), 16);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].target_id, "thr_1");
        assert_eq!(due[0].generation, generation);
        assert_eq!(sched.pending_count(), 0);
        sched.complete_in_flight("thr_1", generation);
    }

    #[test]
    fn unarchive_reverses_pending_teardown_and_rearchive_bumps_generation() {
        let sched = ArchiveTeardownScheduler::new(Duration::from_secs(60));
        let t0 = Instant::now();

        let ScheduleOutcome::Scheduled { generation: g1, .. } = sched.schedule_at("thr_undo", t0)
        else {
            panic!("expected Scheduled");
        };

        // Unarchive within grace window cancels pending teardown cleanly.
        assert_eq!(
            sched.cancel("thr_undo"),
            CancelOutcome::CancelledPending { generation: g1 }
        );
        assert!(!sched.is_pending("thr_undo"));
        assert_eq!(sched.cancel("thr_undo"), CancelOutcome::NotPending);

        // Even well past the original 60s deadline, nothing executes.
        assert!(
            sched
                .drain_due_at(t0 + Duration::from_secs(120), 16)
                .is_empty()
        );

        // Re-archiving later assigns a strictly higher generation and fresh 60s window.
        let t_re = t0 + Duration::from_secs(30);
        let ScheduleOutcome::Scheduled {
            generation: g2,
            due_at,
        } = sched.schedule_at("thr_undo", t_re)
        else {
            panic!("expected Scheduled");
        };
        assert!(g2 > g1);
        assert_eq!(due_at, t_re + Duration::from_secs(60));
    }

    #[test]
    fn capacity_bounds_still_allow_idempotent_deduplication_and_in_flight_cancel_is_aba_safe() {
        let sched = ArchiveTeardownScheduler::with_limits(Duration::from_secs(60), 1);
        let t0 = Instant::now();

        let ScheduleOutcome::Scheduled {
            generation: g1,
            due_at,
        } = sched.schedule_at("t1", t0)
        else {
            panic!("expected Scheduled");
        };
        // Deduplicating existing key succeeds even at capacity.
        assert_eq!(
            sched.schedule_at("t1", t0 + Duration::from_secs(5)),
            ScheduleOutcome::AlreadyScheduled {
                generation: g1,
                due_at
            }
        );
        // Distinct key is refused while at capacity.
        assert_eq!(
            sched.schedule_at("t2", t0 + Duration::from_secs(5)),
            ScheduleOutcome::CapacityExceeded { max_pending: 1 }
        );

        // Drain into in-flight and verify unarchive signals the in-flight cancel token.
        let due = sched.drain_due_at(t0 + Duration::from_secs(60), 1);
        assert_eq!(due.len(), 1);
        assert!(!due[0].cancel.is_cancelled());
        assert_eq!(
            sched.cancel("t1"),
            CancelOutcome::CancelledInFlight { generation: g1 }
        );
        assert!(due[0].cancel.is_cancelled());

        // Re-archive and drain again; completing stale g1 must NOT erase active g2.
        let ScheduleOutcome::Scheduled { generation: g2, .. } =
            sched.schedule_at("t1", t0 + Duration::from_secs(61))
        else {
            panic!("expected Scheduled");
        };
        let due2 = sched.drain_due_at(t0 + Duration::from_secs(121), 1);
        assert_eq!(due2[0].generation, g2);
        sched.complete_in_flight("t1", g1);
        assert_eq!(
            sched.cancel("t1"),
            CancelOutcome::CancelledInFlight { generation: g2 }
        );
        sched.complete_in_flight("t1", g2);
        assert_eq!(sched.cancel("t1"), CancelOutcome::NotPending);
    }

    #[test]
    fn cancel_signals_in_flight_even_when_target_was_also_rearchived_into_pending() {
        let sched = ArchiveTeardownScheduler::new(Duration::from_secs(60));
        let t0 = Instant::now();

        let ScheduleOutcome::Scheduled { generation: g1, .. } = sched.schedule_at("t1", t0) else {
            panic!("expected Scheduled");
        };
        let due = sched.drain_due_at(t0 + Duration::from_secs(60), 1);
        assert_eq!(due.len(), 1);
        assert!(!due[0].cancel.is_cancelled());

        // Repeat archive arrives while g1 is still in-flight, queuing g2 in pending.
        let ScheduleOutcome::Scheduled { generation: g2, .. } =
            sched.schedule_at("t1", t0 + Duration::from_secs(61))
        else {
            panic!("expected second Scheduled");
        };
        assert!(g2 > g1);
        assert!(sched.is_pending("t1"));

        // Unarchive must clear pending g2 AND cancel in-flight g1.
        assert_eq!(
            sched.cancel("t1"),
            CancelOutcome::CancelledInFlight { generation: g1 }
        );
        assert!(!sched.is_pending("t1"));
        assert!(due[0].cancel.is_cancelled());
        sched.complete_in_flight("t1", g1);
        assert_eq!(sched.cancel("t1"), CancelOutcome::NotPending);
    }

    #[tokio::test]
    async fn run_loop_executes_due_with_step_timeout_and_stops_on_shutdown() {
        let sched = Arc::new(ArchiveTeardownScheduler::new(Duration::from_millis(20)));
        let ran = Arc::new(AtomicUsize::new(0));
        let done_notify = Arc::new(Notify::new());

        let loop_sched = Arc::clone(&sched);
        let ran_clone = Arc::clone(&ran);
        let done_clone = Arc::clone(&done_notify);
        let handle = tokio::spawn(async move {
            loop_sched
                .run_loop(Duration::from_millis(40), 8, move |item| {
                    let ran = Arc::clone(&ran_clone);
                    let done = Arc::clone(&done_clone);
                    async move {
                        if item.target_id == "hang" {
                            std::future::pending::<()>().await;
                        } else {
                            ran.fetch_add(1, Ordering::SeqCst);
                            done.notify_one();
                        }
                    }
                })
                .await;
        });

        sched.schedule("hang");
        sched.schedule("cancel_me");
        sched.schedule("good");
        assert!(matches!(
            sched.cancel("cancel_me"),
            CancelOutcome::CancelledPending { .. }
        ));

        tokio::time::timeout(Duration::from_secs(2), done_notify.notified())
            .await
            .expect("good item must execute even after hung item times out");
        assert_eq!(ran.load(Ordering::SeqCst), 1);

        sched.shutdown();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("loop exits promptly on shutdown")
            .expect("join");
    }
}
