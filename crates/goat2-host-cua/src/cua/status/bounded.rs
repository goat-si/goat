//! OS permission checks can hang and Tokio cannot cancel running `spawn_blocking` work. Each
//! [ProbeSlot] owns one probe per permission kind. Waiters return [Bounded::Pending] after their
//! soft deadline or [Bounded::TimedOut] after the hard deadline measured from probe start. Neither
//! conveys a grant. Even a timed-out probe keeps its slot to prevent duplicates.
//!
//! If all waiters leave, the next caller may take the late result once within
//! [Deadlines::late_result_ttl]. Actions use [ProbeSlot::run_fresh] to join a running probe or
//! start one, never to reuse an earlier status result.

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
    /// The probe answered, along with the conservative monotonic instant captured when the probe
    /// started (before OS grant reads, driver shutdown, or async finalization).
    Ready {
        value: T,
        sampled_at: std::time::Instant,
    },
    /// The probe is still running; `waited` is how long it has run so far.
    Pending { waited: Duration },
    /// The probe ran past the hard deadline (or was lost) without answering, carrying the
    /// monotonic instant when that probe started.
    TimedOut {
        after: Duration,
        sampled_at: std::time::Instant,
    },
}

enum State<T> {
    Idle,
    Running {
        run: u64,
        started: Instant,
        sampled_at: std::time::Instant,
        done: watch::Receiver<Option<(std::time::Instant, T)>>,
    },
    Finished {
        run: u64,
        value: T,
        at: Instant,
        sampled_at: std::time::Instant,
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
        let (run, started, run_sampled_at, mut done) = {
            let mut inner = self.lock();
            match &inner.state {
                State::Finished {
                    value,
                    at,
                    sampled_at,
                    delivered: false,
                    ..
                } if take_late
                    && now.saturating_duration_since(*at) <= deadlines.late_result_ttl =>
                {
                    let value = value.clone();
                    let sampled_at = *sampled_at;
                    inner.state = State::Idle;
                    return Bounded::Ready { value, sampled_at };
                }
                State::Running {
                    run,
                    started,
                    sampled_at,
                    done,
                } => (*run, *started, *sampled_at, done.clone()),
                State::Idle | State::Finished { .. } => {
                    let run = inner.next_run;
                    inner.next_run += 1;
                    inner.started_probes += 1;
                    let sampled_at = std::time::Instant::now();
                    let (tx, rx) = watch::channel(None);
                    inner.state = State::Running {
                        run,
                        started: now,
                        sampled_at,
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
                                    sampled_at,
                                    delivered: false,
                                };
                            }
                        }
                        let _ = tx.send(Some((sampled_at, value)));
                    });
                    (run, now, sampled_at, rx)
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
            Ok(Some((sampled_at, value))) => {
                let mut inner = self.lock();
                if let State::Finished {
                    run: r, delivered, ..
                } = &mut inner.state
                    && *r == run
                {
                    *delivered = true;
                }
                Bounded::Ready { value, sampled_at }
            }
            // The owning task ended without a result: nothing was read.
            Ok(None) => Bounded::TimedOut {
                after: Instant::now().saturating_duration_since(started),
                sampled_at: run_sampled_at,
            },
            Err(_) => {
                let ran = Instant::now().saturating_duration_since(started);
                if ran >= deadlines.hard {
                    Bounded::TimedOut {
                        after: ran,
                        sampled_at: run_sampled_at,
                    }
                } else {
                    Bounded::Pending { waited: ran }
                }
            }
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn sampled_at_preserves_start_instant() {
    use tokio::task::yield_now;
    let (slot, gate) = (
        ProbeSlot::<u32>::new(),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (s, ms) = (Duration::from_secs, Duration::from_millis);
    let mk = |soft, hard| Deadlines {
        soft,
        hard,
        late_result_ttl: s(30),
    };
    let (dl, sh) = (mk(s(2), s(5)), mk(ms(20), ms(40)));
    let (g1, s1, s2) = (Arc::clone(&gate), slot.clone(), slot.clone());
    let w1 = tokio::spawn(async move {
        s1.run(dl, dl.soft, || async move {
            g1.notified().await;
            42
        })
        .await
    });
    while !matches!(slot.lock().state, State::Running { .. }) {
        yield_now().await;
    }
    let after = std::time::Instant::now();
    while std::time::Instant::now() <= after {
        yield_now().await;
    }
    let w2 = s2.run(dl, dl.soft, || async { 99 });
    tokio::pin!(w2);
    tokio::select! { biased; _ = &mut w2 => panic!(), _ = std::future::ready(()) => {} }
    gate.notify_one();
    let at = |r| match r {
        Bounded::Ready {
            value: 42,
            sampled_at,
        } => sampled_at,
        _ => panic!(),
    };
    let (t1, t2) = (at(w1.await.unwrap()), at(w2.await));
    assert!(t1 == t2 && t1 <= after);
    let hung = ProbeSlot::<u32>::new();
    let _ = hung.run(sh, Duration::ZERO, std::future::pending).await;
    let after_hung = std::time::Instant::now();
    while std::time::Instant::now() <= after_hung {
        yield_now().await;
    }
    match hung.run_fresh(sh, sh.hard, std::future::pending).await {
        Bounded::TimedOut { sampled_at, .. } => assert!(sampled_at <= after_hung),
        _ => panic!(),
    }
}
