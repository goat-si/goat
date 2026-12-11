//! Idle and ended terminals give their scrollback back (Perf-R2): a terminal nobody watches compresses
//! its buffer ([BoundedHistory::suspend], one zstd-1 frame) after
//! [TERMINAL_HISTORY_IDLE_SUSPEND_SECS] without output, an ended one
//! [TERMINAL_HISTORY_EXITED_SUSPEND_SECS] after it ended. The next output or read decompresses it, so
//! streams, MCP reads and the wire see the same bytes and positions as before.
//!
//! No timer runs at rest: a terminal arms one task when it may become idle (its last viewer left,
//! output arrived while nobody watched, it ended, a read woke it) and that task ends once the buffer
//! is suspended or someone watches again. Compressions take turns across the host's terminals, each
//! off the state lock on a blocking thread, with a pause after each, so many terminals going idle
//! at once never hold up the runtime's workers.
//!
//! [BoundedHistory::suspend]: super::super::history::BoundedHistory::suspend

use std::hash::{BuildHasher, Hasher};
use std::sync::Weak;
use std::time::{Duration, Instant};

use goat2_contracts::limits::{
    TERMINAL_HISTORY_EXITED_SUSPEND_SECS, TERMINAL_HISTORY_IDLE_SUSPEND_SECS,
};

use super::{Attached, AttachedState};

/// Overrides [TERMINAL_HISTORY_IDLE_SUSPEND_SECS] on a machine; `0` turns suspending off.
pub(super) const IDLE_SUSPEND_ENV: &str = "GOAT2_TERMINAL_IDLE_SUSPEND_SECS";
/// The longest override: a day (a larger number is held here, never an overflow).
const IDLE_SUSPEND_MAX_SECS: u64 = 24 * 60 * 60;
/// Each armed timer waits its delay give or take this share, so terminals that went idle together
/// do not all come due in the same instant.
const SUSPEND_JITTER: f64 = 0.15;
/// The pause after each compression before the next terminal's starts.
const SUSPEND_PAUSE: Duration = Duration::from_millis(25);

/// When this service's terminals suspend their buffers, and the turn their compressions take.
pub(super) struct SuspendPolicy {
    /// After this long without output and with no live subscriber; `None`: never.
    idle: Option<Duration>,
    /// This long after the terminal ended; `None`: never.
    exited: Option<Duration>,
    /// Held for one compression and the pause after it.
    pacer: tokio::sync::Mutex<()>,
    /// When each compression finished (tests check the pause).
    #[cfg(test)]
    pub(super) finished: std::sync::Mutex<Vec<Instant>>,
    /// Holds the next compression after its copy was taken: tells the first sender, waits for the
    /// receiver (tests land a subscription in that window).
    #[cfg(test)]
    pub(super) compress_gate: std::sync::Mutex<Option<CompressGate>>,
}

#[cfg(test)]
pub(super) type CompressGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

impl SuspendPolicy {
    pub(super) fn new(idle: Option<Duration>, exited: Option<Duration>) -> Self {
        Self {
            idle,
            exited,
            pacer: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            finished: std::sync::Mutex::default(),
            #[cfg(test)]
            compress_gate: std::sync::Mutex::default(),
        }
    }

    /// This machine's policy: [IDLE_SUSPEND_ENV] or the defaults.
    pub(super) fn from_env() -> Self {
        Self::from_override(std::env::var(IDLE_SUSPEND_ENV).ok().as_deref())
    }

    /// The defaults, or an override of the idle delay in whole seconds (`0`: off, unreadable:
    /// the defaults). An ended terminal never waits longer than an idle one.
    pub(super) fn from_override(raw: Option<&str>) -> Self {
        let exited = Duration::from_secs(TERMINAL_HISTORY_EXITED_SUSPEND_SECS);
        match raw.map(str::trim).and_then(|text| text.parse::<u64>().ok()) {
            Some(0) => Self::new(None, None),
            Some(secs) => {
                let idle = Duration::from_secs(secs.min(IDLE_SUSPEND_MAX_SECS));
                Self::new(Some(idle), Some(exited.min(idle)))
            }
            None => Self::new(
                Some(Duration::from_secs(TERMINAL_HISTORY_IDLE_SUSPEND_SECS)),
                Some(exited),
            ),
        }
    }

    #[cfg(test)]
    pub(super) fn delays(&self) -> (Option<Duration>, Option<Duration>) {
        (self.idle, self.exited)
    }
}

/// One attach's part, kept in its state and changed only under its lock.
#[derive(Debug)]
pub(super) struct SuspendState {
    /// Live subscriptions: the [super::AttachHandle] chains of open streams.
    pub(super) viewers: usize,
    /// A timer task is waiting for this attach.
    armed: bool,
    /// The last output, the last viewer leaving, the end, or a read that woke the buffer.
    idle_since: Instant,
}

impl Default for SuspendState {
    fn default() -> Self {
        Self {
            viewers: 0,
            armed: false,
            idle_since: Instant::now(),
        }
    }
}

impl Attached {
    /// Something happened that restarts the idle time (output, the last viewer leaving, the end,
    /// a wake), then arms the timer if the terminal may now become idle.
    pub(super) fn touch_and_arm(&self, state: &mut AttachedState) {
        state.suspend.idle_since = Instant::now();
        self.arm_suspend(state);
    }

    /// The terminal ended: its shorter ended time starts now, and a timer already sleeping
    /// toward the idle time wakes to take it.
    pub(super) fn ended_arm(&self, state: &mut AttachedState) {
        self.touch_and_arm(state);
        self.suspend_wake.notify_one();
    }

    /// Arms this attach's timer unless one waits already or nothing could be suspended. Called
    /// under the state lock; needs a Tokio runtime (none: no timer).
    pub(super) fn arm_suspend(&self, state: &mut AttachedState) {
        if state.suspend.armed || self.suspend_due(state).is_none() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        state.suspend.armed = true;
        runtime.spawn(suspend_when_idle(self.me.clone(), jitter(self.id)));
    }

    /// When this attach's buffer is due to suspend, or `None` when it should not (watched and
    /// live, already suspended, too small, incompressible, or suspending is off).
    fn suspend_due(&self, state: &AttachedState) -> Option<(Duration, Instant)> {
        if !state.history.suspendable() {
            return None;
        }
        let exited = state.exited.is_some();
        if state.suspend.viewers > 0 && !exited {
            return None;
        }
        let delay = if exited {
            self.suspend_policy.exited
        } else {
            self.suspend_policy.idle
        }?;
        Some((delay, state.suspend.idle_since))
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, AttachedState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A share in `[-SUSPEND_JITTER, SUSPEND_JITTER]`, different for every timer.
fn jitter(salt: u64) -> f64 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(salt);
    let unit = (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64;
    (unit * 2.0 - 1.0) * SUSPEND_JITTER
}

/// What the timer does next, decided under the state lock.
enum Next {
    /// Nothing to suspend any more: the timer ends (disarmed).
    Stop,
    /// Not due yet.
    SleepUntil(Instant),
    /// Due now.
    Suspend,
}

fn next(attached: &Attached, state: &mut AttachedState, jitter: f64) -> Next {
    match attached.suspend_due(state) {
        None => {
            state.suspend.armed = false;
            Next::Stop
        }
        Some((delay, since)) => {
            let due = since + delay.mul_f64(1.0 + jitter);
            if Instant::now() < due {
                Next::SleepUntil(due)
            } else {
                Next::Suspend
            }
        }
    }
}

/// The armed timer of one attach: sleeps until its buffer is due, then compresses it in turn.
/// Holds only a weak reference while it waits, so a forgotten terminal frees its buffer at once.
async fn suspend_when_idle(attached: Weak<Attached>, jitter: f64) {
    loop {
        let wait = {
            let Some(strong) = attached.upgrade() else {
                return;
            };
            let mut state = strong.lock_state();
            match next(&strong, &mut state, jitter) {
                Next::Stop => return,
                Next::SleepUntil(due) => Some((due, strong.suspend_wake.clone())),
                Next::Suspend => None,
            }
        };
        if let Some((due, wake)) = wait {
            // An end makes the due time earlier: look again then.
            tokio::select! {
                () = tokio::time::sleep_until(due.into()) => {}
                () = wake.notified() => {}
            }
            continue;
        }
        let Some(policy) = attached.upgrade().map(|a| a.suspend_policy.clone()) else {
            return;
        };
        // One compression at a time across this host's terminals.
        let _turn = policy.pacer.lock().await;
        let Some(strong) = attached.upgrade() else {
            return;
        };
        let ticket = {
            let mut state = strong.lock_state();
            match next(&strong, &mut state, jitter) {
                Next::Stop => return,
                // Output or a viewer came while it waited for its turn.
                Next::SleepUntil(_) => continue,
                Next::Suspend => match state.history.snapshot_for_suspend() {
                    Some(ticket) => ticket,
                    None => {
                        state.suspend.armed = false;
                        return;
                    }
                },
            }
        };
        let raw_len = ticket.len();
        #[cfg(test)]
        {
            let gate = policy
                .compress_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((started, release)) = gate {
                let _ = started.send(());
                let _ = release.await;
            }
        }
        let started = Instant::now();
        let frame = tokio::task::spawn_blocking(move || ticket.compress()).await;
        {
            let mut state = strong.lock_state();
            state.suspend.armed = false;
            // Still due under the lock: a viewer that came during the compression read the
            // resident buffer without changing it, so the revision check alone would miss it.
            let still_due = matches!(next(&strong, &mut state, jitter), Next::Suspend);
            let compressed = frame.is_ok();
            let installed =
                still_due && frame.is_ok_and(|frame| state.history.install_suspended(frame));
            if installed {
                tracing::debug!(
                    attach = strong.id,
                    raw_len,
                    frame_len = state.history.resident_bytes(),
                    took_ms = started.elapsed().as_millis() as u64,
                    "terminal scrollback suspended"
                );
            } else if compressed {
                // Output, a wake or a viewer came during the compression: look again (arming
                // checks whether anything is left to do). A compression task that failed is not
                // retried until the terminal's next activity.
                strong.arm_suspend(&mut state);
            }
        }
        #[cfg(test)]
        policy
            .finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Instant::now());
        drop(strong);
        // The next terminal's compression waits for this pause.
        tokio::time::sleep(SUSPEND_PAUSE).await;
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_and_a_machine_override() {
        let minute = Some(Duration::from_secs(60));
        let five = Some(Duration::from_secs(5));
        assert_eq!(SuspendPolicy::from_override(None).delays(), (minute, five));
        assert_eq!(
            SuspendPolicy::from_override(Some("unreadable")).delays(),
            (minute, five)
        );
        assert_eq!(
            SuspendPolicy::from_override(Some("0")).delays(),
            (None, None)
        );
        assert_eq!(
            SuspendPolicy::from_override(Some(" 300 ")).delays(),
            (Some(Duration::from_secs(300)), five)
        );
        // An ended terminal never waits longer than an idle one.
        let two = Some(Duration::from_secs(2));
        assert_eq!(SuspendPolicy::from_override(Some("2")).delays(), (two, two));
        assert_eq!(
            SuspendPolicy::from_override(Some("18446744073709551615")).delays(),
            (Some(Duration::from_secs(IDLE_SUSPEND_MAX_SECS)), five),
            "a huge number is held to a day, not an overflow"
        );
    }

    #[test]
    fn jitter_stays_within_fifteen_percent_and_varies() {
        let shares: Vec<f64> = (0..2_000).map(jitter).collect();
        assert!(shares.iter().all(|s| s.abs() <= SUSPEND_JITTER));
        let (low, high) = shares
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &s| (lo.min(s), hi.max(s)));
        assert!(low < -0.1 && high > 0.1, "{low} {high}");
    }
}
