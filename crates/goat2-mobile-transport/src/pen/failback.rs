//! Live failback of a phone socket to its node's primary relay (ported from the Go phone client's
//! `failback.go`, deleted in mobile Pen L3-B).
//!
//! A dial gives the node's primary relay a head start, but a socket keeps the path it won for its whole life: one
//! that landed on another relay while the primary blinked stays there. While a socket runs on a relay other than the
//! primary, the scheduler asks the primary whether it carries the node now (one control client socket, `ping`, a
//! `pong` before any close; the node sees a race loser's OPEN and CLOSE and no phone slot is taken). After
//! [`FAILBACK_NEEDED`] good answers in a row the socket is closed with the retryable redial code
//! [`REDIAL_CLOSE_CODE`]; the app dials again at once and lands on the primary.
//!
//! Go runs one loop per socket. A phone may hold sockets to 20 or more machines, so this scheduler keeps the radio
//! and the relays calm instead:
//! - one driver task per scheduler, alive only while some socket sits on a non-primary relay (no timer otherwise);
//! - one probe schedule per (node, primary), shared by all of that node's sockets;
//! - probes are coalesced by delay only: the driver wakes [`COALESCE_DELAY`] after the earliest due probe and
//!   runs every probe due by then (never one early), at most [`MAX_CONCURRENT_PROBES`] at a time;
//! - k failed probes in a row wait `min(60 s x 2^(k-1), 30 min)` (Go waits 60 s forever);
//! - moves of different nodes are spaced [`MOVE_SPACING`] plus jitter apart, so sockets to many machines whose
//!   shared primary came back never redial at once;
//! - [`FailbackScheduler::set_paused`] stops every timer and probe while the app is in the background.
//!
//! Every wait goes through an injected [`FailbackClock`] (tests drive a manual clock; nothing waits in real
//! time). A probe is bounded by [`FAILBACK_PROBE_TIMEOUT`] in real time, a bound on network I/O.

use crate::pen::client::{PenClientError, probe_relay};
use crate::pen::wire::relay_key;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;

/// The wait between two probes (Go `failbackEvery`).
pub const FAILBACK_EVERY: Duration = Duration::from_secs(60);
/// Up to this much is added at random to every probe wait (Go `failbackJitter`).
pub const FAILBACK_JITTER: Duration = Duration::from_secs(10);
/// Good probes in a row that move a node's sockets (Go `failbackNeeded`).
pub const FAILBACK_NEEDED: u32 = 2;
/// Bound of one probe (Go `failbackProbeTimeoutMs`).
pub const FAILBACK_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a node's last failback counts for the doubling of its next first wait (Go `failbackForget`).
pub const FAILBACK_FORGET: Duration = Duration::from_secs(10 * 60);
/// The longest wait before a probe (Go `failbackMaxWait`).
pub const FAILBACK_MAX_WAIT: Duration = Duration::from_secs(30 * 60);
/// Probes due within this delay after the earliest due one share its wake.
pub const COALESCE_DELAY: Duration = Duration::from_secs(5);
/// Probes in flight at once.
pub const MAX_CONCURRENT_PROBES: usize = 4;
/// Least time between the moves of two nodes; up to [`MOVE_SPACING_JITTER`] more at random.
pub const MOVE_SPACING: Duration = Duration::from_secs(2);
pub const MOVE_SPACING_JITTER: Duration = Duration::from_secs(2);
/// The book of past failbacks is pruned of forgotten records once it holds more nodes than this (Go: 256).
pub const FAILBACK_BOOK_PRUNE_AT: usize = 256;
/// The close code that makes the app dial its machine again at once (`apps/mobile/src/connection/penSocket.ts`
/// `PEN_REDIAL_CLOSE_CODE`): retryable, never a refusal.
pub const REDIAL_CLOSE_CODE: u16 = 4000;
/// The close reason of a failback (Go `failbackLoop`).
pub const REDIAL_REASON: &str = "moving to the primary relay";

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Time for the scheduler: a monotonic `now`, a sleep until a point of it, and the jitter source.
pub trait FailbackClock: Send + Sync + 'static {
    /// Monotonic time since the clock's origin.
    fn now(&self) -> Duration;
    /// Completes once `now() >= at`.
    fn sleep_until(&self, at: Duration) -> BoxFuture<()>;
    /// A uniform random duration in `[0, max)`; zero when `max` is zero.
    fn jitter(&self, max: Duration) -> Duration;
}

/// The production clock: tokio timers on a fixed origin and jitter from the OS random source.
pub struct SystemClock {
    origin: std::time::Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: std::time::Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl FailbackClock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep_until(&self, at: Duration) -> BoxFuture<()> {
        let deadline = tokio::time::Instant::from_std(self.origin + at);
        Box::pin(tokio::time::sleep_until(deadline))
    }

    fn jitter(&self, max: Duration) -> Duration {
        let nanos = max.as_nanos().min(u128::from(u64::MAX)) as u64;
        if nanos == 0 {
            return Duration::ZERO;
        }
        let mut bytes = [0u8; 8];
        // Without OS randomness the jitter is zero: the schedule stays correct, only less spread.
        if getrandom::fill(&mut bytes).is_err() {
            return Duration::ZERO;
        }
        Duration::from_nanos(u64::from_le_bytes(bytes) % nanos)
    }
}

/// Asks a relay whether it carries a node right now.
pub trait RelayProber: Send + Sync + 'static {
    fn probe(
        &self,
        relay: String,
        node_id: String,
        timeout: Duration,
    ) -> BoxFuture<Result<(), PenClientError>>;
}

/// The production prober: one control client socket at the relay and a `ping` that must be answered with
/// `pong` ([`probe_relay`]).
#[derive(Debug, Default)]
pub struct WsRelayProber;

impl RelayProber for WsRelayProber {
    fn probe(
        &self,
        relay: String,
        node_id: String,
        timeout: Duration,
    ) -> BoxFuture<Result<(), PenClientError>> {
        Box::pin(async move { probe_relay(&relay, &node_id, timeout).await })
    }
}

/// What a socket does when its node moves: close with [`REDIAL_CLOSE_CODE`]. Returns whether the socket took
/// the move (false when it had already ended or was already closing for another reason).
pub type MoveFn = Box<dyn FnOnce() -> bool + Send>;

/// The failback scheduler of one transport manager.
pub struct FailbackScheduler {
    shared: Arc<Shared>,
}

struct Shared {
    clock: Arc<dyn FailbackClock>,
    prober: Arc<dyn RelayProber>,
    state: Mutex<State>,
    /// Wakes the driver (retained: a notify with no waiter is kept for the next wait).
    wake: Notify,
    /// Aborts probes in flight (pause, or the last watch went away). Signalled with `notify_waiters`, so a
    /// signal with no batch in flight is not kept for a later batch (results are fenced anyway).
    abort: Notify,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    book: HashMap<String, BookRecord>,
    next_id: u64,
    next_move_at: Option<Duration>,
    ready_seq: u64,
    driver: bool,
    paused: bool,
    handle: Option<Handle>,
}

#[derive(Clone, Copy)]
struct BookRecord {
    at: Duration,
    wait: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Waiting,
    Probing,
    Ready(u64),
}

struct Entry {
    generation: u64,
    node_id: String,
    primary: String,
    due: Duration,
    good: u32,
    failed: u32,
    phase: Phase,
    sockets: HashMap<u64, MoveFn>,
}

/// A socket's registration with the scheduler. Dropping it unwatches the socket; the last socket of a node ends
/// that node's schedule.
pub struct FailbackWatch {
    shared: Weak<Shared>,
    key: String,
    generation: u64,
    socket: u64,
}

impl Drop for FailbackWatch {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut st = lock(&shared.state);
        let mut emptied = false;
        if let Some(entry) = st.entries.get_mut(&self.key)
            && entry.generation == self.generation
        {
            entry.sockets.remove(&self.socket);
            if entry.sockets.is_empty() {
                st.entries.remove(&self.key);
                emptied = st.entries.is_empty();
            }
        }
        drop(st);
        if emptied {
            shared.abort.notify_waiters();
        }
        shared.wake.notify_one();
    }
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The wait before a new schedule of `node_id` probes for the first time (Go `failbackWait`).
fn failback_wait(book: &HashMap<String, BookRecord>, node_id: &str, now: Duration) -> Duration {
    match book.get(node_id) {
        Some(r) if now.saturating_sub(r.at) <= FAILBACK_FORGET => {
            (r.wait * 2).min(FAILBACK_MAX_WAIT)
        }
        _ => FAILBACK_EVERY,
    }
}

/// The wait after `failed` failed probes in a row (battery: doubling from 60 s up to 30 min).
fn failed_probe_wait(failed: u32) -> Duration {
    let shift = failed.saturating_sub(1).min(16);
    FAILBACK_EVERY
        .saturating_mul(1u32 << shift)
        .min(FAILBACK_MAX_WAIT)
}

fn note_failback(book: &mut HashMap<String, BookRecord>, node_id: &str, now: Duration) {
    let wait = failback_wait(book, node_id, now);
    book.insert(node_id.to_owned(), BookRecord { at: now, wait });
    if book.len() > FAILBACK_BOOK_PRUNE_AT {
        book.retain(|_, r| now.saturating_sub(r.at) <= FAILBACK_FORGET);
    }
}

impl FailbackScheduler {
    pub fn new(clock: Arc<dyn FailbackClock>, prober: Arc<dyn RelayProber>) -> Self {
        Self {
            shared: Arc::new(Shared {
                clock,
                prober,
                state: Mutex::new(State::default()),
                wake: Notify::new(),
                abort: Notify::new(),
            }),
        }
    }

    /// A scheduler on the system clock with the WebSocket prober.
    pub fn system() -> Self {
        Self::new(Arc::new(SystemClock::new()), Arc::new(WsRelayProber))
    }

    /// Watch a socket of `node_id` that runs on relay `used`: `None` (nothing to do) when `primary` is empty or
    /// names the same relay as `used` (same origin, whatever the spelling). The driver runs on `handle`.
    pub fn watch(
        &self,
        handle: &Handle,
        node_id: &str,
        primary: &str,
        used: &str,
        on_move: MoveFn,
    ) -> Option<FailbackWatch> {
        if primary.trim().is_empty() || relay_key(primary) == relay_key(used) {
            return None;
        }
        // One schedule per node: a later socket of the node joins it (its probes ask the schedule's primary), unless
        // it already runs on that relay.
        let key = node_id.to_owned();
        let now = self.shared.clock.now();
        let mut st = lock(&self.shared.state);
        if let Some(entry) = st.entries.get(&key)
            && relay_key(&entry.primary) == relay_key(used)
        {
            return None;
        }
        st.next_id += 1;
        let socket = st.next_id;
        if !st.entries.contains_key(&key) {
            st.next_id += 1;
            let generation = st.next_id;
            let due = now
                + failback_wait(&st.book, node_id, now)
                + self.shared.clock.jitter(FAILBACK_JITTER);
            st.entries.insert(
                key.clone(),
                Entry {
                    generation,
                    node_id: node_id.to_owned(),
                    primary: primary.to_owned(),
                    due,
                    good: 0,
                    failed: 0,
                    phase: Phase::Waiting,
                    sockets: HashMap::new(),
                },
            );
        }
        let entry = st.entries.get_mut(&key)?;
        entry.sockets.insert(socket, on_move);
        let generation = entry.generation;
        st.handle = Some(handle.clone());
        let spawn = !st.driver && !st.paused;
        if spawn {
            st.driver = true;
        }
        drop(st);
        if spawn {
            handle.spawn(drive(Arc::clone(&self.shared)));
        } else {
            self.shared.wake.notify_one();
        }
        Some(FailbackWatch {
            shared: Arc::downgrade(&self.shared),
            key,
            generation,
            socket,
        })
    }

    /// Pause (app in the background: every timer and probe in flight stops, good answers so far are dropped) or
    /// resume (schedules continue; probes that fell due meanwhile run together after the coalescing delay).
    pub fn set_paused(&self, paused: bool) {
        let mut st = lock(&self.shared.state);
        if st.paused == paused {
            return;
        }
        st.paused = paused;
        if paused {
            let now = self.shared.clock.now();
            for entry in st.entries.values_mut() {
                entry.good = 0;
                match entry.phase {
                    Phase::Probing => entry.phase = Phase::Waiting,
                    // A move decided before the background needs two fresh answers after it.
                    Phase::Ready(_) => {
                        entry.phase = Phase::Waiting;
                        entry.due = now;
                    }
                    Phase::Waiting => {}
                }
            }
            drop(st);
            self.shared.abort.notify_waiters();
            self.shared.wake.notify_one();
            return;
        }
        let spawn = !st.driver && !st.entries.is_empty();
        let handle = st.handle.clone();
        if spawn && handle.is_some() {
            st.driver = true;
        }
        drop(st);
        match handle {
            Some(h) if spawn => {
                h.spawn(drive(Arc::clone(&self.shared)));
            }
            _ => self.shared.wake.notify_one(),
        }
    }

    /// Nodes with a schedule now (sockets on a non-primary relay).
    pub fn watched_nodes(&self) -> usize {
        lock(&self.shared.state).entries.len()
    }

    /// Whether the driver task runs.
    pub fn driver_running(&self) -> bool {
        lock(&self.shared.state).driver
    }
}

struct ProbeJob {
    key: String,
    generation: u64,
    node_id: String,
    primary: String,
}

struct MoveJob {
    node_id: String,
    sockets: Vec<MoveFn>,
}

enum Step {
    Exit,
    /// Sleep until this point of the clock, or until woken (`None`: only a change can give work).
    Sleep(Option<Duration>),
}

async fn drive(shared: Arc<Shared>) {
    loop {
        let step = {
            let mut st = lock(&shared.state);
            if st.entries.is_empty() || st.paused {
                st.driver = false;
                Step::Exit
            } else {
                let mut at: Option<Duration> = None;
                if st
                    .entries
                    .values()
                    .any(|e| matches!(e.phase, Phase::Ready(_)))
                {
                    at = Some(st.next_move_at.unwrap_or(Duration::ZERO));
                }
                if let Some(due) = st
                    .entries
                    .values()
                    .filter(|e| e.phase == Phase::Waiting)
                    .map(|e| e.due)
                    .min()
                {
                    let wake = due + COALESCE_DELAY;
                    at = Some(at.map_or(wake, |a| a.min(wake)));
                }
                Step::Sleep(at)
            }
        };
        let at = match step {
            Step::Exit => return,
            Step::Sleep(at) => at,
        };
        match at {
            Some(at) if at > shared.clock.now() => {
                let sleep = shared.clock.sleep_until(at);
                tokio::select! {
                    () = sleep => {}
                    () = shared.wake.notified() => continue,
                }
            }
            Some(_) => {}
            None => {
                shared.wake.notified().await;
                continue;
            }
        }
        let now = shared.clock.now();
        if let Some(job) = take_move(&shared, now) {
            let mut accepted = false;
            for on_move in job.sockets {
                accepted |= on_move();
            }
            let mut st = lock(&shared.state);
            if accepted {
                note_failback(&mut st.book, &job.node_id, now);
                st.next_move_at =
                    Some(now + MOVE_SPACING + shared.clock.jitter(MOVE_SPACING_JITTER));
            }
            continue;
        }
        // Arm the abort before the batch is claimed, so a pause or the last unwatch in between still aborts it.
        let aborted = shared.abort.notified();
        tokio::pin!(aborted);
        aborted.as_mut().enable();
        let batch = take_probes(&shared, now);
        if batch.is_empty() {
            continue;
        }
        let prober = Arc::clone(&shared.prober);
        let probes = futures_util::stream::iter(batch)
            .map(|job| {
                let fut = prober.probe(
                    job.primary.clone(),
                    job.node_id.clone(),
                    FAILBACK_PROBE_TIMEOUT,
                );
                async move { (job, fut.await.is_ok()) }
            })
            .buffer_unordered(MAX_CONCURRENT_PROBES)
            .collect::<Vec<_>>();
        let results = tokio::select! {
            r = probes => r,
            () = &mut aborted => {
                let mut st = lock(&shared.state);
                for entry in st.entries.values_mut() {
                    if entry.phase == Phase::Probing {
                        entry.phase = Phase::Waiting;
                    }
                }
                continue;
            }
        };
        apply_results(&shared, results);
    }
}

fn take_move(shared: &Shared, now: Duration) -> Option<MoveJob> {
    let mut st = lock(&shared.state);
    if st.next_move_at.is_some_and(|t| now < t) {
        return None;
    }
    let key = st
        .entries
        .iter()
        .filter_map(|(k, e)| match e.phase {
            Phase::Ready(seq) => Some((seq, k.clone())),
            _ => None,
        })
        .min()?
        .1;
    let entry = st.entries.remove(&key)?;
    Some(MoveJob {
        node_id: entry.node_id,
        sockets: entry.sockets.into_values().collect(),
    })
}

fn take_probes(shared: &Shared, now: Duration) -> Vec<ProbeJob> {
    let mut st = lock(&shared.state);
    let mut out = Vec::new();
    // A pause between the driver's wake and this claim: claim nothing (the driver exits on its next turn).
    if st.paused {
        return out;
    }
    for (key, entry) in st.entries.iter_mut() {
        if entry.phase == Phase::Waiting && entry.due <= now {
            entry.phase = Phase::Probing;
            out.push(ProbeJob {
                key: key.clone(),
                generation: entry.generation,
                node_id: entry.node_id.clone(),
                primary: entry.primary.clone(),
            });
        }
    }
    out
}

fn apply_results(shared: &Shared, results: Vec<(ProbeJob, bool)>) {
    let now = shared.clock.now();
    let mut st = lock(&shared.state);
    let paused = st.paused;
    let mut ready_seq = st.ready_seq;
    for (job, ok) in results {
        let Some(entry) = st.entries.get_mut(&job.key) else {
            continue;
        };
        // A result belongs to the schedule that asked: a schedule removed and made again meanwhile ignores it,
        // and one paused meanwhile drops it and waits to probe again after the pause.
        if entry.generation != job.generation || entry.phase != Phase::Probing {
            continue;
        }
        if paused {
            entry.phase = Phase::Waiting;
            continue;
        }
        if ok {
            entry.good += 1;
            entry.failed = 0;
            if entry.good >= FAILBACK_NEEDED {
                ready_seq += 1;
                entry.phase = Phase::Ready(ready_seq);
                continue;
            }
            entry.due = now + FAILBACK_EVERY + shared.clock.jitter(FAILBACK_JITTER);
        } else {
            entry.good = 0;
            entry.failed = entry.failed.saturating_add(1);
            entry.due =
                now + failed_probe_wait(entry.failed) + shared.clock.jitter(FAILBACK_JITTER);
        }
        entry.phase = Phase::Waiting;
    }
    st.ready_seq = ready_seq;
}

/// A manual [`FailbackClock`] for tests: time moves only with [`ManualClock::advance`]; jitter is a fixed
/// fraction of its maximum.
#[cfg(any(test, feature = "manual-clock"))]
pub mod manual {
    use super::{BoxFuture, FailbackClock};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use tokio::sync::{Notify, watch};

    pub struct ManualClock {
        now: watch::Sender<Duration>,
        sleeps: Arc<Mutex<Vec<(u64, Duration)>>>,
        next_sleep: AtomicU64,
        armed_total: Arc<AtomicU64>,
        armed_notify: Notify,
        jitter_permille: AtomicU64,
    }

    struct SleepGuard {
        id: u64,
        sleeps: Arc<Mutex<Vec<(u64, Duration)>>>,
    }

    impl Drop for SleepGuard {
        fn drop(&mut self) {
            self.sleeps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(id, _)| *id != self.id);
        }
    }

    impl Default for ManualClock {
        fn default() -> Self {
            Self::new()
        }
    }

    impl ManualClock {
        pub fn new() -> Self {
            let (now, _) = watch::channel(Duration::ZERO);
            Self {
                now,
                sleeps: Arc::new(Mutex::new(Vec::new())),
                next_sleep: AtomicU64::new(0),
                armed_total: Arc::new(AtomicU64::new(0)),
                armed_notify: Notify::new(),
                jitter_permille: AtomicU64::new(0),
            }
        }

        /// Jitter returns `max * permille / 1000` (default 0).
        pub fn set_jitter_permille(&self, permille: u64) {
            self.jitter_permille
                .store(permille.min(999), Ordering::Relaxed);
        }

        pub fn advance(&self, by: Duration) {
            self.now.send_modify(|t| *t += by);
        }

        /// The earliest deadline a sleep waits for now.
        pub fn next_deadline(&self) -> Option<Duration> {
            self.sleeps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(_, at)| *at)
                .min()
        }

        /// Sleeps waiting now.
        pub fn armed(&self) -> usize {
            self.sleeps.lock().unwrap_or_else(|e| e.into_inner()).len()
        }

        /// Sleeps ever started (a test waits until this grows past a value it read before an advance).
        pub fn armed_total(&self) -> u64 {
            self.armed_total.load(Ordering::Acquire)
        }

        /// Waits until a sleep started after `armed_total()` read `total` (the driver went back to sleep).
        pub async fn wait_armed_after(&self, total: u64) {
            loop {
                let notified = self.armed_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.armed_total() > total {
                    return;
                }
                notified.await;
            }
        }

        /// Moves time to the earliest armed deadline; false when nothing sleeps.
        pub fn advance_to_next(&self) -> bool {
            let Some(at) = self.next_deadline() else {
                return false;
            };
            let now = *self.now.borrow();
            if at > now {
                self.advance(at - now);
            }
            true
        }
    }

    impl FailbackClock for ManualClock {
        fn now(&self) -> Duration {
            *self.now.borrow()
        }

        fn sleep_until(&self, at: Duration) -> BoxFuture<()> {
            let id = self.next_sleep.fetch_add(1, Ordering::AcqRel);
            self.sleeps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((id, at));
            self.armed_total.fetch_add(1, Ordering::AcqRel);
            self.armed_notify.notify_waiters();
            let guard = SleepGuard {
                id,
                sleeps: Arc::clone(&self.sleeps),
            };
            let mut rx = self.now.subscribe();
            Box::pin(async move {
                let _guard = guard;
                loop {
                    if *rx.borrow_and_update() >= at {
                        return;
                    }
                    if rx.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            })
        }

        fn jitter(&self, max: Duration) -> Duration {
            max.mul_f64(self.jitter_permille.load(Ordering::Relaxed) as f64 / 1000.0)
        }
    }
}

#[cfg(test)]
mod tests;
