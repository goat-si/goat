//! Bounded, single-owner permission probes (PR-074).
//!
//! A permission read can block inside the OS (an Automation check waiting on a busy target, a
//! helper whose Accessibility or Screen Recording read hangs). Tokio cannot cancel a
//! `spawn_blocking` task, so the status path never owns the probe directly: a [ProbeSlot] owns at
//! most one running probe per permission kind, and each caller only waits on it for a bounded
//! time.
//!
//! - Before the soft deadline a caller waits; after it the caller answers [Bounded::Pending]
//!   while the probe keeps running.
//! - Past the hard deadline (measured from the probe's start) a caller answers
//!   [Bounded::TimedOut]. The stuck probe stays the slot's only probe: later callers reuse it and
//!   never start a second one.
//! - A probe that finishes after every waiter gave up records its result; the next caller (within
//!   [Deadlines::late_result_ttl]) takes it once instead of starting another probe.
//! - [ProbeSlot::run_fresh] (computer use readiness for an app action) never takes such a late
//!   result: it joins a running probe or starts one, so a grant read for an earlier status
//!   answer is never an action's answer.
//!
//! Neither [Bounded::Pending] nor [Bounded::TimedOut] carries a value, so no caller can read a
//! grant out of a probe that has not answered.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// The bounds one kind of probe runs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Deadlines {
    /// How long a status answer waits for the probe before it answers [Bounded::Pending].
    pub soft: Duration,
    /// From the probe's start: past this every answer is [Bounded::TimedOut] until it returns.
    pub hard: Duration,
    /// How long a result that arrived after every waiter left is kept for the next caller.
    pub late_result_ttl: Duration,
}

/// What one caller got from a [ProbeSlot].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bounded<T> {
    /// The probe answered.
    Ready(T),
    /// The probe is still running; `waited` is how long it has run so far.
    Pending { waited: Duration },
    /// The probe ran past the hard deadline (or was lost) without answering.
    TimedOut { after: Duration },
}

enum State<T> {
    Idle,
    Running {
        run: u64,
        started: Instant,
        done: watch::Receiver<Option<T>>,
    },
    Finished {
        run: u64,
        value: T,
        at: Instant,
        /// True once a waiter of this run took the value: it is then not handed out again.
        delivered: bool,
    },
}

struct Inner<T> {
    state: State<T>,
    next_run: u64,
    started_probes: u64,
}

/// One permission kind's probe owner (see the module docs). Clones share the same slot.
pub(crate) struct ProbeSlot<T> {
    inner: Arc<Mutex<Inner<T>>>,
}

impl<T> Clone for ProbeSlot<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> Default for ProbeSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the slot to idle when its owning task ends without a result (panic, runtime
/// shutdown), so a lost probe never holds the slot forever.
struct ResetIfLost<T> {
    inner: Arc<Mutex<Inner<T>>>,
    run: u64,
    armed: bool,
}

impl<T> Drop for ResetIfLost<T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(inner.state, State::Running { run, .. } if run == self.run) {
            inner.state = State::Idle;
        }
    }
}

impl<T> ProbeSlot<T> {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: State::Idle,
                next_run: 0,
                started_probes: 0,
            })),
        }
    }

    /// True when no probe runs and no late result waits to be taken.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        matches!(
            self.lock().state,
            State::Idle
                | State::Finished {
                    delivered: true,
                    ..
                }
        )
    }

    /// How many probes this slot has started.
    #[cfg(test)]
    pub(crate) fn started_probes(&self) -> u64 {
        self.lock().started_probes
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone + Send + Sync + 'static> ProbeSlot<T> {
    /// Answers from the slot's probe, starting one with `start` only when none runs and no fresh
    /// late result waits. Waits at most `wait` and never past the probe's hard deadline.
    pub(crate) async fn run<F, Fut>(
        &self,
        deadlines: Deadlines,
        wait: Duration,
        start: F,
    ) -> Bounded<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        self.run_taking(deadlines, wait, true, start).await
    }

    /// Like [Self::run], but a late result never answers: the caller joins the running probe or
    /// starts one (replacing the late result), so its answer was read after it asked.
    pub(crate) async fn run_fresh<F, Fut>(
        &self,
        deadlines: Deadlines,
        wait: Duration,
        start: F,
    ) -> Bounded<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        self.run_taking(deadlines, wait, false, start).await
    }

    async fn run_taking<F, Fut>(
        &self,
        deadlines: Deadlines,
        wait: Duration,
        take_late: bool,
        start: F,
    ) -> Bounded<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let now = Instant::now();
        let (run, started, mut done) = {
            let mut inner = self.lock();
            match &inner.state {
                State::Finished {
                    value,
                    at,
                    delivered: false,
                    ..
                } if take_late
                    && now.saturating_duration_since(*at) <= deadlines.late_result_ttl =>
                {
                    let value = value.clone();
                    inner.state = State::Idle;
                    return Bounded::Ready(value);
                }
                State::Running { run, started, done } => (*run, *started, done.clone()),
                State::Idle | State::Finished { .. } => {
                    let run = inner.next_run;
                    inner.next_run += 1;
                    inner.started_probes += 1;
                    let (tx, rx) = watch::channel(None);
                    inner.state = State::Running {
                        run,
                        started: now,
                        done: rx.clone(),
                    };
                    let probe = start();
                    let owner = Arc::clone(&self.inner);
                    tokio::spawn(async move {
                        let mut guard = ResetIfLost {
                            inner: Arc::clone(&owner),
                            run,
                            armed: true,
                        };
                        let value = probe.await;
                        guard.armed = false;
                        {
                            let mut inner = owner.lock().unwrap_or_else(PoisonError::into_inner);
                            if matches!(inner.state, State::Running { run: r, .. } if r == run) {
                                inner.state = State::Finished {
                                    run,
                                    value: value.clone(),
                                    at: Instant::now(),
                                    delivered: false,
                                };
                            }
                        }
                        let _ = tx.send(Some(value));
                    });
                    (run, now, rx)
                }
            }
        };
        let until = (Instant::now() + wait).min(started + deadlines.hard);
        let answered = tokio::time::timeout_at(until, async {
            done.wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|v| Option::clone(&v))
        })
        .await;
        match answered {
            Ok(Some(value)) => {
                let mut inner = self.lock();
                if let State::Finished {
                    run: r, delivered, ..
                } = &mut inner.state
                    && *r == run
                {
                    *delivered = true;
                }
                Bounded::Ready(value)
            }
            // The owning task ended without a result: nothing was read.
            Ok(None) => Bounded::TimedOut {
                after: Instant::now().saturating_duration_since(started),
            },
            Err(_) => {
                let ran = Instant::now().saturating_duration_since(started);
                if ran >= deadlines.hard {
                    Bounded::TimedOut { after: ran }
                } else {
                    Bounded::Pending { waited: ran }
                }
            }
        }
    }

    /// Waits, without a deadline, until the slot's running probe (if any) has returned. Tests use
    /// it to know a late result was recorded without sleeping.
    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        let done = match &self.lock().state {
            State::Running { done, .. } => Some(done.clone()),
            _ => None,
        };
        if let Some(mut done) = done {
            let _ = done.wait_for(Option::is_some).await;
        }
    }
}

#[cfg(test)]
#[path = "bounded_tests.rs"]
mod tests;
