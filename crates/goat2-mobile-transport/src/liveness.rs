//! Whether a relay or direct link still lives, for every socket of the process.
//!
//! One signal ([`Liveness`]) tells all links in which mode the app runs and when to check at once: after a wake or a
//! change of the network path. Each link keeps its own [`Watchdog`] and [`LinkStats`].
//!
//! - Quiet: a text `ping` every 30 s and an end after 60 s of silence. The process starts here, and stays here in the
//!   background.
//! - Foreground: 10 s and 20 s.
//! - A check sends a ping at once and ends the link (4408) when no `pong` comes in three round trips, 3.5 s at least.
//!   Any message moves that deadline, only a `pong` ends the check. When an older ping was still waiting, the first
//!   `pong` may be its answer, read late after a suspend: the link then sends one more ping and waits for the next one.
//!   (Pongs are not counted, because the other end may answer two pings at once.)
//! - A direct link that was at rest is checked when something begins on it ([LinkWork]).
//! - A link that wrote [`UPLINK_BUSY_BYTES`] since its last answered ping is busy: its `pong` waits behind them, so it
//!   gets 30 s, and 60 s of silence.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};

use crate::pen::wire::{INBOUND_SILENCE_WATCHDOG, PING_INTERVAL};
use crate::svc::{ClockReading, SvcClock, SystemSvcClock, lock};

mod work;

pub use work::{LinkWork, REQUEST_WORK_MAX, WORK_HOLD};
pub(crate) use work::{WorkChange, WorkWatch};

pub const FOREGROUND_PING_INTERVAL: Duration = Duration::from_secs(10);
pub const FOREGROUND_INBOUND_SILENCE: Duration = Duration::from_secs(20);
/// A tunnel silent for this long takes no new session while the app is in the foreground.
pub const FOREGROUND_STALE_AFTER: Duration = Duration::from_secs(15);
/// Shortest wait for the answer to a check.
pub const PROBE_ANSWER_MIN: Duration = Duration::from_millis(3_500);
/// Wait for a check that one slow host caused: the other links did nothing wrong.
pub const PROBE_ANSWER_CAUTIOUS: Duration = Duration::from_secs(10);
const PROBE_ANSWER_MAX: Duration = Duration::from_secs(10);
const PROBE_ANSWER_REPEATED_MAX: Duration = Duration::from_secs(30);
/// Bytes written since the last answered ping that make an uplink busy.
pub const UPLINK_BUSY_BYTES: u64 = 64 * 1024;
const UPLINK_BUSY_ANSWER: Duration = Duration::from_secs(30);
const UPLINK_BUSY_SILENCE: Duration = Duration::from_secs(60);
/// Wall clock ahead of the monotonic clock by more than this: the device slept.
const SLEEP_GAP: Duration = Duration::from_secs(2);
/// Checks this close together are one: the shorter wait holds.
const PROBE_MERGE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivenessMode {
    Quiet,
    Foreground,
}

/// Timing of a link in Quiet. Foreground never waits longer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LinkTiming {
    pub(crate) ping_interval: Duration,
    pub(crate) inbound_silence: Duration,
}

impl Default for LinkTiming {
    fn default() -> Self {
        Self {
            ping_interval: PING_INTERVAL,
            inbound_silence: INBOUND_SILENCE_WATCHDOG,
        }
    }
}

impl LinkTiming {
    fn ping_every(&self, mode: LivenessMode) -> Duration {
        match mode {
            LivenessMode::Quiet => self.ping_interval,
            LivenessMode::Foreground => self.ping_interval.min(FOREGROUND_PING_INTERVAL),
        }
    }

    fn silence(&self, mode: LivenessMode) -> Duration {
        match mode {
            LivenessMode::Quiet => self.inbound_silence,
            LivenessMode::Foreground => self.inbound_silence.min(FOREGROUND_INBOUND_SILENCE),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Signal {
    mode: LivenessMode,
    /// Moves with every check.
    probe: u64,
    answer_min: Duration,
    /// [Liveness::doublings] when the check was sent.
    doublings: u32,
    probed_at: Option<Duration>,
}

/// The signal all links of one process follow. Clones share it.
#[derive(Clone)]
pub struct Liveness(Arc<Inner>);

struct Inner {
    signal: watch::Sender<Signal>,
    clock: Arc<dyn SvcClock>,
    links: AtomicUsize,
    /// Checks in a row that ended a link. More than one means a slow network, not a dead link.
    silent: AtomicU32,
    /// The last of these checks: all links of a phone die together, which counts once.
    silent_probe: AtomicU64,
}

impl std::fmt::Debug for Liveness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Liveness")
            .field("mode", &self.mode())
            .field("links", &self.links())
            .finish_non_exhaustive()
    }
}

impl Liveness {
    pub fn new(clock: Arc<dyn SvcClock>) -> Self {
        let (signal, _) = watch::channel(Signal {
            mode: LivenessMode::Quiet,
            probe: 0,
            answer_min: PROBE_ANSWER_MIN,
            doublings: 0,
            probed_at: None,
        });
        Self(Arc::new(Inner {
            signal,
            clock,
            links: AtomicUsize::new(0),
            silent: AtomicU32::new(0),
            silent_probe: AtomicU64::new(u64::MAX),
        }))
    }

    /// The one of this process.
    pub fn process() -> Self {
        static PROCESS: OnceLock<Liveness> = OnceLock::new();
        PROCESS
            .get_or_init(|| Self::new(Arc::new(SystemSvcClock::new())))
            .clone()
    }

    pub fn mode(&self) -> LivenessMode {
        self.0.signal.borrow().mode
    }

    /// Entering Foreground pings every link at once and gives it a fresh silence window.
    pub fn set_mode(&self, mode: LivenessMode) {
        self.0.signal.send_if_modified(|s| {
            let changed = s.mode != mode;
            s.mode = mode;
            changed
        });
    }

    /// Links open now.
    pub fn links(&self) -> usize {
        self.0.links.load(Ordering::Relaxed)
    }

    /// Asks every link for an answer, `answer_min` being the shortest wait. Returns how many links there are. Does nothing
    /// in Quiet: a phone that dozes may have no network for the answer.
    pub fn probe(&self, answer_min: Duration) -> usize {
        let now = self.0.clock.now().mono;
        let sent = self.0.signal.send_if_modified(|s| {
            if s.mode == LivenessMode::Quiet {
                return false;
            }
            let recent = s
                .probed_at
                .is_some_and(|at| now.saturating_sub(at) < PROBE_MERGE);
            s.answer_min = if recent {
                s.answer_min.min(answer_min)
            } else {
                answer_min
            };
            s.doublings = self.doublings();
            s.probe += 1;
            s.probed_at = Some(now);
            true
        });
        if sent { self.links() } else { 0 }
    }

    /// What was learned about the old network does not hold for a new one.
    pub fn forget_silence(&self) {
        self.0.silent.store(0, Ordering::Relaxed);
    }

    fn doublings(&self) -> u32 {
        self.0.silent.load(Ordering::Relaxed).min(4)
    }

    fn count_silence(&self, probe: u64) {
        if self.0.silent_probe.swap(probe, Ordering::Relaxed) != probe {
            self.0.silent.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How long a tunnel may be silent and still take a session.
    pub(crate) fn stale_after(&self, quiet: Duration) -> Duration {
        match self.mode() {
            LivenessMode::Quiet => quiet,
            LivenessMode::Foreground => quiet.min(FOREGROUND_STALE_AFTER),
        }
    }
}

/// What one link measures about itself.
#[derive(Debug)]
pub struct LinkStats {
    state: Mutex<StatsState>,
    /// The reader looks at its deadline again.
    recheck: Notify,
    /// The writer sends one more ping.
    ask: Notify,
    work: LinkWork,
}

/// A check that runs.
#[derive(Debug, Clone, Copy)]
struct Check {
    began: Instant,
    /// When its ping was written.
    written: Option<Instant>,
    answer_min: Duration,
    /// How often the wait doubles, as known at the start: links of one check must not lengthen each other's wait.
    doublings: u32,
    /// A check with a shorter wait joined: when its own ping was written, and that wait. The earlier end holds.
    joined: Option<(Option<Instant>, Duration)>,
    /// An older ping still waited then: the next pong may belong to that one.
    older_ping: bool,
}

#[derive(Debug)]
struct StatsState {
    smoothed_x8: Option<u64>,
    last_rtt_ms: Option<u64>,
    ping_written_at: Option<Instant>,
    last_ping_at: Option<Instant>,
    /// Bytes written since the last answered ping was written.
    unanswered: u64,
    /// The part of them written after the ping that waits now.
    since_ping: u64,
    last_inbound: Instant,
    check: Option<Check>,
    /// The last check of the signal that began here. The reader and the writer both begin it, whoever wakes first.
    check_seq: u64,
}

/// [`LinkStats`] at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSnapshot {
    pub smoothed_rtt_ms: Option<u64>,
    pub last_rtt_ms: Option<u64>,
    /// Since the last message of any kind.
    pub idle_ms: u64,
    pub uplink_busy: bool,
    /// A check runs for this long.
    pub probing_ms: Option<u64>,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl LinkStats {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(StatsState {
                smoothed_x8: None,
                last_rtt_ms: None,
                ping_written_at: None,
                last_ping_at: None,
                unanswered: 0,
                since_ping: 0,
                last_inbound: Instant::now(),
                check: None,
                check_seq: 0,
            }),
            recheck: Notify::new(),
            ask: Notify::new(),
            work: LinkWork::default(),
        })
    }

    pub fn snapshot(&self) -> LinkSnapshot {
        let now = Instant::now();
        let st = lock(&self.state);
        LinkSnapshot {
            smoothed_rtt_ms: st.smoothed_x8.map(|v| v / 8),
            last_rtt_ms: st.last_rtt_ms,
            idle_ms: millis(now.saturating_duration_since(st.last_inbound)),
            uplink_busy: st.unanswered >= UPLINK_BUSY_BYTES,
            probing_ms: st
                .check
                .map(|c| millis(now.saturating_duration_since(c.began))),
        }
    }

    /// The writer wrote `bytes` of data.
    pub(crate) fn wrote(&self, bytes: usize) {
        let mut st = lock(&self.state);
        st.unanswered = st.unanswered.saturating_add(bytes as u64);
        st.since_ping = st.since_ping.saturating_add(bytes as u64);
    }

    fn ping_written(&self) {
        let now = Instant::now();
        let mut st = lock(&self.state);
        let older_ping = st.ping_written_at.is_some();
        st.last_ping_at = Some(now);
        if !older_ping {
            st.ping_written_at = Some(now);
            st.since_ping = 0;
        }
        if let Some(check) = &mut st.check {
            if check.written.is_none() {
                check.written = Some(now);
                check.older_ping |= older_ping;
            }
            if let Some((written @ None, _)) = &mut check.joined {
                *written = Some(now);
            }
            drop(st);
            self.recheck.notify_one();
        }
    }

    pub(crate) fn received(&self) {
        lock(&self.state).last_inbound = Instant::now();
    }

    /// Begins the check `seq` of the signal, once.
    fn follow_check(&self, liveness: &Liveness, seq: u64, answer_min: Duration, doublings: u32) {
        let mut st = lock(&self.state);
        // The mode is read under this lock. When the app left the front meanwhile, the reader takes a check back that
        // began before, and none begins after.
        if seq > st.check_seq && liveness.mode() == LivenessMode::Foreground {
            st.check_seq = seq;
            st.begin_check(answer_min, doublings);
        }
    }

    /// Begins a check that no signal asked for: the device slept.
    fn check_after_sleep(&self, liveness: &Liveness) {
        let mut st = lock(&self.state);
        if liveness.mode() == LivenessMode::Foreground {
            st.begin_check(PROBE_ANSWER_MIN, liveness.doublings());
        }
    }

    fn silent_for(&self) -> Duration {
        Instant::now().saturating_duration_since(lock(&self.state).last_inbound)
    }

    /// Something begins on a link that was at rest or is silent: it is checked at once, and not when its next ping is due.
    /// Also in the background, where the person can answer a notification.
    pub(crate) fn check_after_rest(&self, liveness: &Liveness) {
        lock(&self.state).begin_check(PROBE_ANSWER_MIN, liveness.doublings());
        self.ask.notify_one();
    }

    /// What runs on this link, for the socket above it to report.
    pub fn work(&self) -> &LinkWork {
        &self.work
    }
}

impl StatsState {
    fn begin_check(&mut self, answer_min: Duration, doublings: u32) {
        match &mut self.check {
            // The running check keeps its end, unless a shorter wait from the new ping ends before. Its ping is an older
            // one now: the path may have changed since.
            Some(check) => {
                let shortest = check.joined.map_or(check.answer_min, |(_, wait)| wait);
                if answer_min < shortest {
                    check.joined = Some((None, answer_min));
                }
                check.older_ping = true;
            }
            None => {
                self.check = Some(Check {
                    began: Instant::now(),
                    written: None,
                    answer_min,
                    doublings,
                    joined: None,
                    older_ping: false,
                });
            }
        }
    }
}

/// When the writer of a link sends its next `ping`.
pub(crate) struct Pinger {
    liveness: Liveness,
    signal: watch::Receiver<Signal>,
    timing: LinkTiming,
    /// Links of a grid ping together, so the radio wakes once for all of them.
    grid: Option<Instant>,
    mode: LivenessMode,
    probe: u64,
    tick: Interval,
    read_at: ClockReading,
    stats: Arc<LinkStats>,
}

/// The next ping of a grid that began at `anchor`.
pub(crate) fn grid_interval(anchor: Instant, every: Duration) -> Interval {
    let elapsed = Instant::now().saturating_duration_since(anchor);
    let periods = elapsed.as_nanos() / every.as_nanos().max(1) + 1;
    let next = anchor + every * u32::try_from(periods).unwrap_or(u32::MAX);
    let mut tick = tokio::time::interval_at(next, every);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    tick
}

impl Pinger {
    pub(crate) fn new(
        liveness: &Liveness,
        timing: LinkTiming,
        grid: Option<Instant>,
        stats: Arc<LinkStats>,
    ) -> Self {
        let mut signal = liveness.0.signal.subscribe();
        let now = *signal.borrow_and_update();
        Self {
            liveness: liveness.clone(),
            signal,
            timing,
            grid,
            mode: now.mode,
            probe: now.probe,
            tick: Self::interval(grid, timing.ping_every(now.mode)),
            read_at: liveness.0.clock.now(),
            stats,
        }
    }

    fn interval(grid: Option<Instant>, every: Duration) -> Interval {
        grid_interval(grid.unwrap_or_else(Instant::now), every)
    }

    /// Resolves when a `ping` is due. Safe to drop and call again.
    pub(crate) async fn due(&mut self) {
        loop {
            tokio::select! {
                biased;
                changed = self.signal.changed() => {
                    if changed.is_err() {
                        // Unreachable while this link holds the signal's owner.
                        std::future::pending::<()>().await;
                    }
                    let now = *self.signal.borrow_and_update();
                    let entered_front = now.mode != self.mode && now.mode == LivenessMode::Foreground;
                    if now.mode != self.mode {
                        self.mode = now.mode;
                        self.tick = Self::interval(self.grid, self.timing.ping_every(now.mode));
                    }
                    let asked = now.probe != self.probe;
                    self.probe = now.probe;
                    if asked && now.mode == LivenessMode::Foreground {
                        self.stats.follow_check(&self.liveness, now.probe, now.answer_min, now.doublings);
                    }
                    if entered_front || asked {
                        self.read_at = self.liveness.0.clock.now();
                        return;
                    }
                }
                () = self.stats.ask.notified() => return,
                _ = self.tick.tick() => {
                    let read = self.liveness.0.clock.now();
                    let slept = read
                        .elapsed_since(self.read_at)
                        .is_some_and(|(mono, wall)| wall.saturating_sub(mono) > SLEEP_GAP);
                    self.read_at = read;
                    if slept { self.stats.check_after_sleep(&self.liveness); }
                    return;
                }
            }
        }
    }

    /// The ping was written to the socket.
    pub(crate) fn written(&self) {
        self.stats.ping_written();
    }
}

/// When the reader of a link gives up.
pub(crate) struct Watchdog {
    liveness: Liveness,
    signal: watch::Receiver<Signal>,
    timing: LinkTiming,
    mode: LivenessMode,
    probe_seq: u64,
    /// Silence counts from here at the earliest.
    window_from: Instant,
    stats: Arc<LinkStats>,
}

impl Watchdog {
    pub(crate) fn new(liveness: &Liveness, timing: LinkTiming, stats: Arc<LinkStats>) -> Self {
        let mut signal = liveness.0.signal.subscribe();
        let now = *signal.borrow_and_update();
        liveness.0.links.fetch_add(1, Ordering::Relaxed);
        Self {
            liveness: liveness.clone(),
            signal,
            timing,
            mode: now.mode,
            probe_seq: now.probe,
            window_from: Instant::now(),
            stats,
        }
    }

    /// Resolves when the link is dead. Safe to drop and call again after every message.
    pub(crate) async fn expired(&mut self) {
        loop {
            let deadline = self.deadline();
            tokio::select! {
                biased;
                changed = self.signal.changed() => {
                    if changed.is_err() {
                        std::future::pending::<()>().await;
                    }
                    self.follow();
                }
                () = self.stats.recheck.notified() => {}
                () = tokio::time::sleep_until(deadline) => {
                    // What was written meanwhile can make the link busy: look again before giving up.
                    if self.deadline() <= Instant::now() {
                        if lock(&self.stats.state).check.is_some() {
                            self.liveness.count_silence(self.probe_seq);
                        }
                        return;
                    }
                }
            }
        }
    }

    fn follow(&mut self) {
        let now = *self.signal.borrow_and_update();
        if now.mode != self.mode {
            self.mode = now.mode;
            self.window_from = Instant::now();
            if now.mode == LivenessMode::Quiet {
                lock(&self.stats.state).check = None;
            }
        }
        if now.probe != self.probe_seq {
            self.probe_seq = now.probe;
            if now.mode == LivenessMode::Foreground {
                self.stats
                    .follow_check(&self.liveness, now.probe, now.answer_min, now.doublings);
            }
        }
    }

    /// The exact text `pong` arrived.
    pub(crate) fn on_pong(&mut self) {
        let now = Instant::now();
        let mut st = lock(&self.stats.state);
        match &mut st.check {
            // The ping of the check is not written yet: this answers an older one.
            Some(Check { written: None, .. }) => {
                st.ping_written_at = None;
                return;
            }
            // Maybe the answer to the older ping, and then it tells nothing about the network of now.
            Some(Check {
                older_ping: older_ping @ true,
                ..
            }) => {
                *older_ping = false;
                st.ping_written_at = st.last_ping_at;
                self.stats.ask.notify_one();
                return;
            }
            Some(_) => {
                st.check = None;
                self.liveness.forget_silence();
            }
            None => {}
        }
        if let Some(at) = st.ping_written_at.take() {
            let sample = millis(now.saturating_duration_since(at)).max(1);
            st.smoothed_x8 = Some(match st.smoothed_x8 {
                None => sample.saturating_mul(8),
                Some(old) => (old - old / 8).saturating_add(sample),
            });
            st.last_rtt_ms = Some(sample);
            st.unanswered = st.since_ping;
        }
    }

    fn deadline(&self) -> Instant {
        let st = lock(&self.stats.state);
        let busy = st.unanswered >= UPLINK_BUSY_BYTES;
        let silence = if busy {
            self.timing.silence(self.mode).max(UPLINK_BUSY_SILENCE)
        } else {
            self.timing.silence(self.mode)
        };
        let silent = self.window_from.max(st.last_inbound) + silence;
        // Without a written ping there is nothing to answer: the write has a limit of its own.
        let Some((check, written)) = st.check.and_then(|c| Some((c, c.written?))) else {
            return silent;
        };
        let end = |written: Instant, answer_min: Duration| {
            let answer = if busy {
                UPLINK_BUSY_ANSWER
            } else {
                let measured = Duration::from_millis(st.smoothed_x8.map_or(0, |v| v / 8) * 3)
                    .clamp(PROBE_ANSWER_MIN, PROBE_ANSWER_MAX);
                (measured.max(answer_min) * (1 << check.doublings)).min(PROBE_ANSWER_REPEATED_MAX)
            };
            written.max(st.last_inbound) + answer
        };
        let own = silent.min(end(written, check.answer_min));
        match check.joined {
            Some((Some(written), answer_min)) => own.min(end(written, answer_min)),
            _ => own,
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.liveness.0.links.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
#[path = "liveness_tests.rs"]
pub(crate) mod tests;
