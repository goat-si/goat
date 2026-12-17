//! The injected clock every timer of this crate runs on, so backoff and deadlines are tested without sleeping, plus
//! the cancellation token that stands in for Go's `context.Context` cancellation.
//!
//! Owner: lane P1-D (net). Ports: the timers of `pen/internal/relay` and `pen/internal/pathrace`.
//!
//! Production code takes a [`SharedClock`] ([`SystemClock`] runs on tokio's timers). Tests take a [`ManualClock`]: time
//! moves only when the test calls [`ManualClock::advance`], and [`ManualClock::wait_for_sleepers`] lets a test wait,
//! without any real sleep, until the code under test is parked on the timer it means to fire.

use futures_util::future::BoxFuture;
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{Notify, oneshot};

/// A source of time: a monotonic reading, a wall reading and sleeps.
pub trait Clock: Send + Sync + 'static {
    /// The monotonic reading (Go's `time.Now()` with its monotonic part).
    fn now(&self) -> Instant;
    /// The wall reading (Go's `time.Now().Round(0)`).
    fn wall(&self) -> SystemTime;
    /// A future that completes once `d` has passed on this clock.
    fn sleep(&self, d: Duration) -> BoxFuture<'static, ()>;
}

/// The clock handle every type of this crate holds.
pub type SharedClock = Arc<dyn Clock>;

/// The real clock: tokio timers and the system wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(d))
    }
}

/// The system clock as a [`SharedClock`].
pub fn system_clock() -> SharedClock {
    Arc::new(SystemClock)
}

/// Runs `fut` until it completes or `d` passes on `clock`; `None` when the time ran out first.
pub async fn timeout<T>(clock: &dyn Clock, d: Duration, fut: impl Future<Output = T>) -> Option<T> {
    let sleep = clock.sleep(d);
    tokio::select! {
        v = fut => Some(v),
        () = sleep => None,
    }
}

/// A clock that moves only when told to. Sleeps registered on it complete when [`ManualClock::advance`] passes their
/// deadline, in deadline order.
pub struct ManualClock {
    base: Instant,
    base_wall: SystemTime,
    state: Mutex<ManualState>,
    changed: Arc<Notify>,
}

#[derive(Default)]
struct ManualState {
    offset: Duration,
    wall_offset: Duration,
    seq: u64,
    sleepers: BTreeMap<(Duration, u64), oneshot::Sender<()>>,
}

impl ManualState {
    fn live(&self) -> usize {
        self.sleepers.values().filter(|tx| !tx.is_closed()).count()
    }
}

impl std::fmt::Debug for ManualClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.lock();
        f.debug_struct("ManualClock")
            .field("offset", &st.offset)
            .field("sleepers", &st.live())
            .finish()
    }
}

impl ManualClock {
    /// A clock at an arbitrary fixed start (the wall reading starts at 2026-01-01T00:00:00Z).
    pub fn new() -> Arc<Self> {
        Self::with_wall(SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600))
    }

    /// A clock whose wall reading starts at `wall`.
    pub fn with_wall(wall: SystemTime) -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            base_wall: wall,
            state: Mutex::new(ManualState::default()),
            changed: Arc::new(Notify::new()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ManualState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// How far the monotonic reading has moved since the clock was made.
    pub fn elapsed(&self) -> Duration {
        self.lock().offset
    }

    /// Moves both readings by `d` and completes every sleep whose deadline has passed.
    pub fn advance(&self, d: Duration) {
        let due = {
            let mut st = self.lock();
            st.offset += d;
            st.wall_offset += d;
            let now = st.offset;
            let later = st.sleepers.split_off(&(now, u64::MAX));
            std::mem::replace(&mut st.sleepers, later)
        };
        for (_, tx) in due {
            let _ = tx.send(());
        }
        self.changed.notify_waiters();
    }

    /// Moves the wall reading alone by `d`: a device that slept, where Go's monotonic reading stood still.
    pub fn advance_wall(&self, d: Duration) {
        self.lock().wall_offset += d;
        self.changed.notify_waiters();
    }

    /// Sets the wall reading back by `d` (a wall clock set back by the user or NTP).
    pub fn rewind_wall(&self, d: Duration) {
        let mut st = self.lock();
        st.wall_offset = st.wall_offset.saturating_sub(d);
    }

    /// The sleeps still waiting (dropped ones excluded).
    pub fn sleepers(&self) -> usize {
        self.lock().live()
    }

    /// The deadline of the earliest live sleep, as time left from now.
    pub fn next_sleep(&self) -> Option<Duration> {
        let st = self.lock();
        st.sleepers
            .iter()
            .find(|(_, tx)| !tx.is_closed())
            .map(|((at, _), _)| at.saturating_sub(st.offset))
    }

    /// Waits until at least `n` sleeps are waiting. Waking is event driven: no real time passes in a test that uses it.
    pub async fn wait_for_sleepers(&self, n: usize) {
        loop {
            let changed = self.changed.notified();
            if self.sleepers() >= n {
                return;
            }
            changed.await;
        }
    }

    /// Waits until the earliest live sleep is due exactly `d` from now (sleeps registered and dropped wake it).
    pub async fn wait_for_next_sleep(&self, d: Duration) {
        loop {
            let changed = self.changed.notified();
            if self.next_sleep() == Some(d) {
                return;
            }
            changed.await;
        }
    }

    /// Waits until at most `n` sleeps are waiting (a dropped sleep wakes it).
    pub async fn wait_for_at_most_sleepers(&self, n: usize) {
        loop {
            let changed = self.changed.notified();
            if self.sleepers() <= n {
                return;
            }
            changed.await;
        }
    }

    /// Waits until the earliest live sleep is due exactly `left` from now, then fires it.
    pub async fn advance_to_next(&self) -> Duration {
        self.wait_for_sleepers(1).await;
        let left = self.next_sleep().unwrap_or_default();
        self.advance(left);
        left
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        self.base + self.lock().offset
    }

    fn wall(&self) -> SystemTime {
        self.base_wall + self.lock().wall_offset
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'static, ()> {
        let (tx, rx) = oneshot::channel();
        {
            let mut st = self.lock();
            if d.is_zero() {
                let _ = tx.send(());
            } else {
                st.seq += 1;
                let key = (st.offset + d, st.seq);
                st.sleepers.insert(key, tx);
            }
        }
        self.changed.notify_waiters();
        let dropped = DropNotify(self.changed.clone());
        Box::pin(async move {
            let _dropped = dropped;
            let _ = rx.await;
        })
    }
}

/// Wakes the clock's waiters when a sleep ends or is dropped, so a test can wait for timers to go away.
struct DropNotify(Arc<Notify>);

impl Drop for DropNotify {
    fn drop(&mut self) {
        self.0.notify_waiters();
    }
}

/// Go's context cancellation: a token that ends once, wakes every waiter and ends every child made from it.
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelInner>);

#[derive(Default)]
struct CancelInner {
    done: AtomicBool,
    notify: Notify,
    children: Mutex<Vec<Weak<CancelInner>>>,
}

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cancel")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl CancelInner {
    fn cancel(&self) {
        if self.done.swap(true, Ordering::SeqCst) {
            return;
        }
        self.notify.notify_waiters();
        let children = std::mem::take(
            &mut *self
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for child in children {
            if let Some(c) = child.upgrade() {
                c.cancel();
            }
        }
    }
}

impl Cancel {
    /// A fresh token.
    pub fn new() -> Self {
        Self::default()
    }

    /// A token that ends with this one (or on its own).
    pub fn child(&self) -> Self {
        let child = Self::new();
        {
            let mut children = self
                .0
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !self.is_cancelled() {
                if children.len() >= 64 {
                    children.retain(|w| w.strong_count() > 0);
                }
                children.push(Arc::downgrade(&child.0));
                return child;
            }
        }
        child.cancel();
        child
    }

    /// Ends the token and its children; later calls do nothing.
    pub fn cancel(&self) {
        self.0.cancel();
    }

    /// Whether the token has ended.
    pub fn is_cancelled(&self) -> bool {
        self.0.done.load(Ordering::SeqCst)
    }

    /// Completes once the token has ended.
    pub async fn cancelled(&self) {
        loop {
            let n = self.0.notify.notified();
            if self.is_cancelled() {
                return;
            }
            n.await;
        }
    }
}

/// The jitter source of a backoff: `(n)` returns a uniform integer in `0..=n` (Go's `rand.Int64N(n+1)`).
pub type Jitter = Arc<dyn Fn(u64) -> u64 + Send + Sync>;

/// The process random source as a [`Jitter`].
pub fn random_jitter() -> Jitter {
    Arc::new(|n| {
        use rand::Rng;
        rand::rng().random_range(0..=n)
    })
}

/// A [`Jitter`] that always returns the same fraction of its range, in parts per thousand (tests): 0 is the bottom of
/// Go's half-to-full window, 1000 its top.
pub fn fixed_jitter(per_mille: u64) -> Jitter {
    Arc::new(move |n| n.saturating_mul(per_mille.min(1000)) / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manual_sleeps_fire_in_deadline_order_only_when_advanced() {
        let clock = ManualClock::new();
        let order = Arc::new(Mutex::new(Vec::new()));
        for (name, ms) in [("b", 200u64), ("a", 100), ("c", 300)] {
            let s = clock.sleep(Duration::from_millis(ms));
            let order = order.clone();
            tokio::spawn(async move {
                s.await;
                order.lock().expect("order").push(name);
            });
        }
        clock.wait_for_sleepers(3).await;
        clock.advance(Duration::from_millis(150));
        clock.wait_for_sleepers(2).await;
        tokio::task::yield_now().await;
        // Only the 100 ms sleep is due; the others wait.
        assert_eq!(clock.sleepers(), 2);
        clock.advance(Duration::from_millis(150));
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(*order.lock().expect("order"), vec!["a", "b", "c"]);
    }

    #[tokio::test]
    async fn timeout_reports_the_clock_running_out() {
        let clock = ManualClock::new();
        let c = clock.clone();
        let t = tokio::spawn(async move {
            timeout(&*c, Duration::from_secs(10), std::future::pending::<()>()).await
        });
        clock.wait_for_sleepers(1).await;
        assert_eq!(clock.next_sleep(), Some(Duration::from_secs(10)));
        clock.advance(Duration::from_secs(10));
        assert_eq!(t.await.expect("join"), None);
    }

    #[tokio::test]
    async fn cancelling_a_parent_ends_its_children_and_late_children() {
        let parent = Cancel::new();
        let child = parent.child();
        let grandchild = child.child();
        let waiter = tokio::spawn({
            let g = grandchild.clone();
            async move { g.cancelled().await }
        });
        parent.cancel();
        waiter.await.expect("join");
        assert!(child.is_cancelled() && grandchild.is_cancelled());
        assert!(parent.child().is_cancelled());
        let lone = Cancel::new();
        let lone_child = lone.child();
        lone_child.cancel();
        assert!(!lone.is_cancelled());
    }

    #[test]
    fn wall_moves_alone_for_a_device_sleep() {
        let clock = ManualClock::new();
        let (m, w) = (clock.now(), clock.wall());
        clock.advance_wall(Duration::from_secs(5));
        assert_eq!(clock.now(), m);
        assert_eq!(
            clock.wall().duration_since(w).expect("wall"),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn fixed_jitter_spans_go_s_range() {
        assert_eq!(fixed_jitter(0)(250), 0);
        assert_eq!(fixed_jitter(1000)(250), 250);
        assert_eq!(fixed_jitter(500)(250), 125);
    }
}
