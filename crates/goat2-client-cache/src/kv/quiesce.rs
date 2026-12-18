//! OS suspension lifecycle state machine for `SiblingDbEngine`:
//! `pause_writes`, `quiesce_and_close`, `resume_writes`, and generation-fenced admission.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::error::CacheError;
use crate::kv::MAX_SIBLING_GENERATION;
use crate::kv::engine::{SiblingDbEngine, State, lock};
use crate::{LifecycleOutcome, Phase, QuiesceOutcome, QuiesceReport, ReadClass};

const REINTERRUPT_EVERY: Duration = Duration::from_millis(5);
const MIN_CHECKPOINT_BUDGET: Duration = Duration::from_millis(5);

pub(crate) struct DrainState {
    pub(crate) deadline: Instant,
    pub(crate) completed: u32,
    pub(crate) cancelled: u32,
    pub(crate) interrupted_reads: u32,
    pub(crate) expired: bool,
    pub(crate) resume_pending: bool,
}

impl DrainState {
    pub(crate) fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            completed: 0,
            cancelled: 0,
            interrupted_reads: 0,
            expired: false,
            resume_pending: false,
        }
    }
}

pub(crate) fn admit(st: &State, generation: u64, essential: bool) -> Result<(), CacheError> {
    if st.phase == Phase::Faulted {
        return Err(CacheError::Faulted);
    }
    if generation != st.epoch {
        return Err(CacheError::StaleGeneration {
            submitted: generation,
            current: st.epoch,
        });
    }
    match st.phase {
        Phase::Active | Phase::Resuming => Ok(()),
        Phase::Quiescing if essential => Ok(()),
        Phase::Quiescing => Err(CacheError::Paused),
        Phase::Draining | Phase::Quiescent | Phase::Faulted => Err(CacheError::Suspended),
    }
}

impl SiblingDbEngine {
    /// `willResignActive`: stops admitting optional writes and speculative reads.
    pub fn pause_writes(&self, generation: u64) -> LifecycleOutcome {
        let mut st = lock(&self.shared.state);
        if generation < st.epoch || generation > MAX_SIBLING_GENERATION {
            return LifecycleOutcome::Stale;
        }
        if st.phase == Phase::Faulted {
            return LifecycleOutcome::NoChange;
        }
        if generation > st.epoch {
            self.shared.set_epoch(&mut st, generation);
        }
        let outcome = match st.phase {
            Phase::Active | Phase::Resuming => {
                st.phase = Phase::Quiescing;
                LifecycleOutcome::Applied
            }
            Phase::Quiescing | Phase::Draining | Phase::Quiescent | Phase::Faulted => {
                LifecycleOutcome::NoChange
            }
        };
        self.shared.cv.notify_all();
        outcome
    }

    /// `didEnterBackground` / expiration: drains admitted work up to `deadline_ms`, interrupts the
    /// rest, and closes every SQLite connection (`open_connection_count() == 0`).
    pub fn quiesce_and_close(&self, generation: u64, deadline_ms: u64) -> QuiesceReport {
        let started = Instant::now();
        let budget = Duration::from_millis(deadline_ms);
        let deadline = started + budget;
        let mut st = lock(&self.shared.state);
        if generation < st.epoch || generation > MAX_SIBLING_GENERATION {
            return self.report(&st, QuiesceOutcome::Stale, started);
        }
        if generation > st.epoch {
            self.shared.set_epoch(&mut st, generation);
        }
        match st.phase {
            Phase::Quiescent => return self.report(&st, QuiesceOutcome::AlreadyQuiescent, started),
            Phase::Faulted => return self.report(&st, QuiesceOutcome::CloseFailed, started),
            Phase::Draining => {
                st.drain.resume_pending = false;
                if deadline < st.drain.deadline {
                    st.drain.deadline = deadline;
                }
                self.shared.cv.notify_all();
                while st.phase == Phase::Draining {
                    let now = Instant::now();
                    if now >= deadline {
                        if let Some(closing) = st.closing.as_ref() {
                            closing.cancel_and_interrupt();
                        }
                        st = self.shared.wait_for(st, REINTERRUPT_EVERY);
                    } else {
                        st = self.shared.wait_for(st, deadline - now);
                    }
                }
                let mut report = st
                    .last_report
                    .clone()
                    .unwrap_or_else(|| self.report(&st, QuiesceOutcome::Joined, started));
                if report.outcome == QuiesceOutcome::Closed {
                    report.outcome = QuiesceOutcome::Joined;
                }
                report.phase = st.phase;
                report.generation = st.epoch;
                return report;
            }
            Phase::Active | Phase::Quiescing | Phase::Resuming => {}
        }
        st.phase = Phase::Draining;
        st.drain = DrainState::new(deadline);
        let mut interrupted = 0u32;
        for slot in st
            .reads
            .iter_mut()
            .filter(|slot| slot.class == ReadClass::Speculative)
        {
            interrupted += u32::from(slot.interrupt());
        }
        st.drain.interrupted_reads += interrupted;
        while st.pending_writes > 0
            || !st.reads.is_empty()
            || !st.external_ops.is_empty()
            || st.active_trims > 0
        {
            let now = Instant::now();
            if now >= st.drain.deadline {
                st.drain.expired = true;
                if let Some(inner) = st.inner.as_ref() {
                    inner.writer.canceller().cancel_and_interrupt();
                }
                for (_, cancel_flag) in &st.external_ops {
                    cancel_flag.store(true, Ordering::SeqCst);
                }
                let mut count = 0u32;
                for slot in st.reads.iter_mut() {
                    count += u32::from(slot.interrupt());
                }
                st.drain.interrupted_reads += count;
                st = self.shared.wait_for(st, REINTERRUPT_EVERY);
            } else {
                let left = st.drain.deadline - now;
                st = self.shared.wait_for(st, left);
            }
        }
        let inner = st.inner.take();
        let close_deadline = st.drain.deadline;
        let left = close_deadline.saturating_duration_since(Instant::now());
        let do_ckpt = !st.drain.expired && left >= MIN_CHECKPOINT_BUDGET.max(budget / 4);
        st.closing = inner.as_ref().map(|i| i.writer.canceller());
        drop(st);
        let checkpoint = inner.and_then(|i| i.close(do_ckpt, close_deadline));
        let mut st = lock(&self.shared.state);
        st.closing = None;
        let closed = self.open_connection_count() == 0;
        let resumed = closed && st.drain.resume_pending;
        st.phase = if !closed {
            Phase::Faulted
        } else if resumed {
            Phase::Resuming
        } else {
            Phase::Quiescent
        };
        let outcome = if closed {
            QuiesceOutcome::Closed
        } else {
            QuiesceOutcome::CloseFailed
        };
        let mut report = self.report(&st, outcome, started);
        report.checkpoint = checkpoint;
        report.resumed_during_drain = resumed;
        st.last_report = Some(report.clone());
        self.shared.cv.notify_all();
        report
    }

    /// `willEnterForeground`: advances generation and arms lazy reopen on next admitted operation.
    pub fn resume_writes(&self, generation: u64) -> LifecycleOutcome {
        let mut st = lock(&self.shared.state);
        if generation <= st.epoch || generation > MAX_SIBLING_GENERATION {
            return LifecycleOutcome::Stale;
        }
        if st.phase == Phase::Faulted {
            return LifecycleOutcome::NoChange;
        }
        self.shared.set_epoch(&mut st, generation);
        let outcome = match st.phase {
            Phase::Quiescing => {
                st.phase = Phase::Active;
                LifecycleOutcome::Applied
            }
            Phase::Quiescent => {
                st.phase = Phase::Resuming;
                LifecycleOutcome::Applied
            }
            Phase::Draining => {
                st.drain.resume_pending = true;
                LifecycleOutcome::Deferred
            }
            Phase::Active | Phase::Resuming => LifecycleOutcome::Applied,
            Phase::Faulted => LifecycleOutcome::NoChange,
        };
        self.shared.cv.notify_all();
        outcome
    }

    fn report(&self, st: &State, outcome: QuiesceOutcome, started: Instant) -> QuiesceReport {
        let closed = matches!(
            outcome,
            QuiesceOutcome::Closed | QuiesceOutcome::CloseFailed
        );
        QuiesceReport {
            outcome,
            generation: st.epoch,
            phase: st.phase,
            drained_writes: if closed { st.drain.completed } else { 0 },
            cancelled_writes: if closed { st.drain.cancelled } else { 0 },
            interrupted_reads: if closed {
                st.drain.interrupted_reads
            } else {
                0
            },
            deadline_expired: closed && st.drain.expired,
            checkpoint: None,
            resumed_during_drain: false,
            open_connections_after: self.open_connection_count(),
            active_transactions_after: self.active_transaction_count(),
            close_failures: self.shared.counters.close_failures.load(Ordering::SeqCst),
            elapsed_micros: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
        }
    }
}
