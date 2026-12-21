//! Time a task spends inside `poll`, apart from the wall time it waits ([PollMeter]). The stall
//! recorder (`super`) records an actor message from it only when the message held a runtime
//! thread, so awaiting an admission or an engine start is no stall.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// The time of one [PollWindow], from [PollWindow::finish].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollTimes {
    /// From the window's start to its finish, awaits included.
    pub wall: Duration,
    /// Spent inside `poll` in that window, which is the time the task held a runtime thread.
    pub poll: Duration,
    /// The longest single poll in that window (the part of it inside the window).
    pub max_poll: Duration,
}

/// Measures the time a task spends inside `poll`, apart from the wall time it waits.
/// [PollMeter::run] wraps the task, and the task opens one [PollWindow] at a time from its own
/// meter, for example one per actor message. A window started while another is open restarts the
/// longest-poll count, so windows are used one after another and never nested.
#[derive(Clone)]
pub struct PollMeter {
    state: Arc<Mutex<MeterState>>,
    clock: fn() -> Instant,
}

#[derive(Default)]
struct MeterState {
    /// Time inside the polls that ended.
    busy: Duration,
    /// The start of the poll in progress.
    polling: Option<Instant>,
    /// The longest poll that ended since the open window started.
    longest: Duration,
    /// The start of the open window.
    window: Option<Instant>,
}

impl Default for PollMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl PollMeter {
    pub fn new() -> Self {
        Self::with_clock(Instant::now)
    }

    /// A meter that reads another clock (tests use a paused runtime clock).
    pub fn with_clock(clock: fn() -> Instant) -> Self {
        Self {
            state: Arc::default(),
            clock,
        }
    }

    fn state(&self) -> MutexGuard<'_, MeterState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The future `make` returns, with every poll of it measured by this meter, which `make`
    /// gets to open its windows.
    pub fn run<F: Future>(self, make: impl FnOnce(PollMeter) -> F) -> Polled<F> {
        Polled {
            inner: Box::pin(make(self.clone())),
            meter: self,
        }
    }

    /// Start a window now. Called from inside the measured task, it counts the rest of the
    /// current poll and every later poll until [PollWindow::finish].
    pub fn window(&self) -> PollWindow {
        let now = (self.clock)();
        let mut state = self.state();
        let busy = state.busy + state.polling.map_or(Duration::ZERO, |p| now - p.min(now));
        state.longest = Duration::ZERO;
        state.window = Some(now);
        drop(state);
        PollWindow {
            meter: self.clone(),
            started: now,
            busy,
        }
    }
}

/// One measured stretch of a task, from [PollMeter::window].
#[must_use = "a window measures nothing until it is finished"]
pub struct PollWindow {
    meter: PollMeter,
    started: Instant,
    /// The meter's time inside `poll` when the window started.
    busy: Duration,
}

impl PollWindow {
    pub fn finish(self) -> PollTimes {
        let now = (self.meter.clock)();
        let mut state = self.meter.state();
        let (in_poll, open) = state.polling.map_or((Duration::ZERO, Duration::ZERO), |p| {
            (now - p.min(now), now - p.max(self.started).min(now))
        });
        let times = PollTimes {
            wall: now - self.started.min(now),
            poll: (state.busy + in_poll).saturating_sub(self.busy),
            max_poll: state.longest.max(open),
        };
        state.window = None;
        times
    }
}

/// A future measured by a [PollMeter], from [PollMeter::run].
pub struct Polled<F> {
    inner: Pin<Box<F>>,
    meter: PollMeter,
}

impl<F: Future> Future for Polled<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.get_mut();
        let start = (this.meter.clock)();
        this.meter.state().polling = Some(start);
        let out = this.inner.as_mut().poll(cx);
        let end = (this.meter.clock)();
        let mut state = this.meter.state();
        state.polling = None;
        state.busy += end - start.min(end);
        let from = state.window.map_or(start, |w| w.max(start)).min(end);
        state.longest = state.longest.max(end - from);
        out
    }
}
