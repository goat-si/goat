//! How this host's Pen service retries (moved out of goat2-host's `pen_service.rs`, PART_HOT): the wait before looking
//! for a node again, the restart backoff of a run that ended, watch reopens within a run and the `goat2-raft`
//! registration backoff. goat2-host re-exports [RaftReconnectPolicy] at `goat2_host::pen_service`.

use std::time::Duration;

/// When no node runs here (or it is in no mesh), look again this much later; also the longest wait after a run ended.
pub const RETRY: Duration = Duration::from_secs(30);
/// A run that ended (its registration, watch or identity changed) starts again after this, doubling up to [RETRY]
/// while runs keep ending quickly; a flat 30 s dropped every link for 30 s (lane D G1b, 200 members).
const RESTART_FIRST: Duration = Duration::from_secs(1);
/// A run that lasted this long resets the restart wait.
const STABLE_RUN: Duration = Duration::from_secs(60);

/// Watch reopens within one run: the first after [REOPEN_FIRST], doubling to [REOPEN_MAX] while they keep coming within
/// [REOPEN_QUIET]; [REOPEN_BURST] in [REOPEN_WINDOW] end the run (then the run's restart backoff applies).
#[derive(Default)]
pub struct Reopens {
    wait: Duration,
    last: Option<std::time::Instant>,
    recent: std::collections::VecDeque<std::time::Instant>,
}

const REOPEN_FIRST: Duration = Duration::from_millis(250);
const REOPEN_MAX: Duration = Duration::from_secs(4);
const REOPEN_QUIET: Duration = Duration::from_secs(30);
const REOPEN_WINDOW: Duration = Duration::from_secs(60);
const REOPEN_BURST: usize = 8;

impl Reopens {
    /// The wait before the next reopen at now, or None when the run should end.
    pub fn next(&mut self, now: std::time::Instant) -> Option<Duration> {
        while self
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) > REOPEN_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= REOPEN_BURST {
            return None;
        }
        self.recent.push_back(now);
        self.wait = match self.last {
            Some(last) if now.duration_since(last) < REOPEN_QUIET => {
                (self.wait * 2).clamp(REOPEN_FIRST, REOPEN_MAX)
            }
            _ => REOPEN_FIRST,
        };
        self.last = Some(now);
        Some(self.wait)
    }
}

/// The wait before the next run, after one that ended having lasted ran, when the previous wait was wait.
pub fn next_restart(wait: Duration, ran: Duration) -> Duration {
    if ran >= STABLE_RUN {
        RESTART_FIRST
    } else {
        (wait * 2).clamp(RESTART_FIRST, RETRY)
    }
}

/// Bounded exponential backoff policy for re-registering `goat2-raft` within an active Pen run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaftReconnectPolicy {
    pub initial_delay: Duration,
    pub max_delay: Duration,
    /// A registration that stayed healthy for at least this duration resets the next delay back
    /// to `initial_delay`.
    pub stable_after: Duration,
}

impl Default for RaftReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(30),
            stable_after: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RaftReconnectBackoff {
    policy: RaftReconnectPolicy,
    current_delay: Duration,
    attempts: u32,
}

impl RaftReconnectBackoff {
    pub fn new(policy: RaftReconnectPolicy) -> Self {
        Self {
            policy,
            current_delay: Duration::ZERO,
            attempts: 0,
        }
    }

    /// Records a failed registration or unexpected disconnect after `connected_for` and returns
    /// the bounded backoff delay before the next registration attempt.
    pub fn on_failure(&mut self, connected_for: Option<Duration>) -> Duration {
        self.attempts = self.attempts.saturating_add(1);
        let floor = self.policy.initial_delay.max(Duration::from_millis(1));
        let cap = self.policy.max_delay.max(floor);
        let next = if connected_for.is_some_and(|d| d >= self.policy.stable_after)
            || self.current_delay.is_zero()
        {
            floor
        } else {
            self.current_delay.saturating_mul(2).clamp(floor, cap)
        };
        self.current_delay = next;
        next
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run that ends quickly restarts after 1 s, doubling to 30 s; one that lasted a minute starts over at 1 s.
    #[test]
    fn a_run_that_ended_restarts_soon_and_backs_off() {
        let s = Duration::from_secs;
        assert_eq!(next_restart(Duration::ZERO, s(2)), s(1));
        assert_eq!(next_restart(s(1), s(2)), s(2));
        assert_eq!(next_restart(s(16), s(2)), s(30));
        assert_eq!(next_restart(s(30), s(2)), s(30));
        assert_eq!(next_restart(s(30), s(61)), s(1));
    }

    /// Reopens keep a floor: 250 ms, doubling to 4 s while they keep coming, back to 250 ms after 30 s of quiet; the
    /// eighth within a minute ends the run instead (lane E P2 on 1720d106688: no hot loop).
    #[test]
    fn watch_reopens_keep_a_floor_and_a_burst_ends_the_run() {
        let t0 = std::time::Instant::now();
        let ms = Duration::from_millis;
        let mut r = Reopens::default();
        assert_eq!(r.next(t0), Some(ms(250)));
        assert_eq!(r.next(t0 + ms(300)), Some(ms(500)));
        assert_eq!(r.next(t0 + ms(900)), Some(ms(1000)));
        assert_eq!(r.next(t0 + ms(2000)), Some(ms(2000)));
        assert_eq!(r.next(t0 + ms(4100)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(8200)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(12300)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(16400)), Some(ms(4000)));
        assert_eq!(r.next(t0 + ms(20500)), None, "eight in a minute");
        let mut quiet = Reopens::default();
        assert_eq!(quiet.next(t0), Some(ms(250)));
        assert_eq!(quiet.next(t0 + Duration::from_secs(31)), Some(ms(250)));
    }

    #[test]
    fn raft_reconnect_backoff_doubles_caps_and_resets_after_stable_session() {
        let mut backoff = RaftReconnectBackoff::new(RaftReconnectPolicy {
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(4),
            stable_after: Duration::from_secs(60),
        });
        assert_eq!(backoff.attempts(), 0);
        assert_eq!(backoff.on_failure(None), Duration::from_millis(250));
        assert_eq!(backoff.attempts(), 1);
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(1))),
            Duration::from_millis(500)
        );
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(2))),
            Duration::from_secs(1)
        );
        assert_eq!(backoff.on_failure(None), Duration::from_secs(2));
        assert_eq!(backoff.on_failure(None), Duration::from_secs(4));
        assert_eq!(backoff.on_failure(None), Duration::from_secs(4));
        // After a stable session >= stable_after, next failure resets back to initial_delay.
        assert_eq!(
            backoff.on_failure(Some(Duration::from_secs(60))),
            Duration::from_millis(250)
        );
        assert_eq!(backoff.attempts(), 7);
    }
}
