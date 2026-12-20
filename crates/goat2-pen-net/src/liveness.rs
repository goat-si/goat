//! Direct-link [`LivenessClock`]: anchored on the first unanswered probe with local-stall exemption.
//!
//! Ports: `pen/internal/relay/liveness.go`.
//!
//! Any tick whose monotonic jump or forward wall-clock jump is at least `stall_threshold` (default 1 s) is
//! treated as a local pause (macOS sleep, VM pause, GC/scheduler stall) and exempted so it never causes a
//! false disconnect. Genuinely dead direct links are detected within 3–4 s (1 s ping interval + 3 s timeout).

use crate::limits::{DIRECT_LIVENESS_STALL_THRESHOLD, DIRECT_LIVENESS_TICK, DIRECT_PONG_TIMEOUT};
use std::time::{Duration, Instant, SystemTime};

/// Result of one [`LivenessClock::tick`] evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    /// True once non-stalled elapsed time since the first unanswered probe reached the cutoff.
    pub dead: bool,
    /// True when this tick was exempted due to a monotonic or forward wall-clock jump >= stall threshold.
    pub stalled: bool,
}

/// Deterministic liveness tracker anchored on the first unanswered keepalive probe.
#[derive(Debug, Clone)]
pub struct LivenessClock {
    timeout: Duration,
    stall_threshold: Duration,
    anchored: bool,
    last_mono: Option<Instant>,
    last_wall: Option<SystemTime>,
    unanswered: Duration,
}

impl LivenessClock {
    /// Builds a [`LivenessClock`]. Zero `timeout` or `stall_threshold` falls back to [`DIRECT_PONG_TIMEOUT`]
    /// and [`DIRECT_LIVENESS_STALL_THRESHOLD`] so a zero stall threshold can never exempt every tick.
    pub fn new(timeout: Duration, stall_threshold: Duration) -> Self {
        let timeout = if timeout.is_zero() {
            DIRECT_PONG_TIMEOUT
        } else {
            timeout
        };
        let stall_threshold = if stall_threshold.is_zero() {
            DIRECT_LIVENESS_STALL_THRESHOLD
        } else {
            stall_threshold
        };
        Self {
            timeout,
            stall_threshold,
            anchored: false,
            last_mono: None,
            last_wall: None,
            unanswered: Duration::ZERO,
        }
    }

    /// Anchors the clock on the first unanswered probe. Subsequent calls while already anchored preserve the
    /// original anchor and accumulated elapsed time.
    pub fn on_probe_sent(&mut self, mono: Instant, wall: SystemTime) {
        if self.anchored {
            return;
        }
        self.anchored = true;
        self.unanswered = Duration::ZERO;
        self.last_mono = Some(mono);
        self.last_wall = Some(wall);
    }

    /// Clears the unanswered-probe anchor after a matching pong arrives.
    pub fn on_pong(&mut self, mono: Instant, wall: SystemTime) {
        self.anchored = false;
        self.unanswered = Duration::ZERO;
        self.last_mono = Some(mono);
        self.last_wall = Some(wall);
    }

    /// Advances the clock to `(mono, wall)` and reports whether the link is confirmed dead or this tick was
    /// exempted as a local stall.
    pub fn tick(&mut self, mono: Instant, wall: SystemTime) -> TickOutcome {
        if !self.anchored {
            self.last_mono = Some(mono);
            self.last_wall = Some(wall);
            return TickOutcome {
                dead: false,
                stalled: false,
            };
        }
        let mono_delta = self
            .last_mono
            .map_or(Duration::ZERO, |prev| mono.saturating_duration_since(prev));
        let wall_delta = self
            .last_wall
            .and_then(|prev| wall.duration_since(prev).ok())
            .unwrap_or(Duration::ZERO);
        self.last_mono = Some(mono);
        self.last_wall = Some(wall);

        if mono_delta >= self.stall_threshold || wall_delta >= self.stall_threshold {
            return TickOutcome {
                dead: false,
                stalled: true,
            };
        }
        self.unanswered += mono_delta;
        TickOutcome {
            dead: self.unanswered >= self.timeout,
            stalled: false,
        }
    }

    /// Whether an unanswered probe is currently anchored.
    pub fn anchored(&self) -> bool {
        self.anchored
    }

    /// Accumulated non-stalled elapsed time since the first unanswered probe.
    pub fn unanswered(&self) -> Duration {
        self.unanswered
    }

    /// Configured dead-link cutoff.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Configured local-stall exemption threshold.
    pub fn stall_threshold(&self) -> Duration {
        self.stall_threshold
    }
}

/// Tick period for [`LivenessClock`]: [`DIRECT_LIVENESS_TICK`] by default, clamped down when tests override
/// `pong_timeout` to a smaller duration.
pub(crate) fn tick_interval(wait: Duration) -> Duration {
    if !wait.is_zero() && wait < DIRECT_LIVENESS_TICK {
        wait
    } else {
        DIRECT_LIVENESS_TICK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Clock as _, ManualClock};

    #[test]
    fn normal_latency_and_first_unanswered_probe_anchor() {
        let clock = ManualClock::new();
        let mut lc = LivenessClock::new(DIRECT_PONG_TIMEOUT, DIRECT_LIVENESS_STALL_THRESHOLD);

        // Idle ticks before any probe are never dead or stalled.
        clock.advance(Duration::from_millis(500));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: false
            }
        );

        // Probe sent, answered within 200 ms -> anchor cleared.
        clock.advance(Duration::from_millis(500));
        lc.on_probe_sent(clock.now(), clock.wall());
        assert!(lc.anchored());
        clock.advance(Duration::from_millis(200));
        lc.on_pong(clock.now(), clock.wall());
        assert!(!lc.anchored());
        assert_eq!(lc.unanswered(), Duration::ZERO);

        // Next probe: repeated on_probe_sent while anchored does NOT reset elapsed time.
        clock.advance(Duration::from_secs(1));
        lc.on_probe_sent(clock.now(), clock.wall());
        clock.advance(Duration::from_millis(500));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: false
            }
        );
        lc.on_probe_sent(clock.now(), clock.wall());
        assert_eq!(lc.unanswered(), Duration::from_millis(500));

        // High-latency pong at 2.5 s still clears cleanly.
        for _ in 0..4 {
            clock.advance(Duration::from_millis(500));
            let out = lc.tick(clock.now(), clock.wall());
            assert!(!out.dead && !out.stalled);
        }
        assert_eq!(lc.unanswered(), Duration::from_millis(2500));
        clock.advance(Duration::from_millis(100));
        lc.on_pong(clock.now(), clock.wall());
        assert!(!lc.anchored());
        assert_eq!(lc.unanswered(), Duration::ZERO);
    }

    #[test]
    fn local_stall_exemption_and_three_second_cutoff() {
        let clock = ManualClock::new();
        let mut lc = LivenessClock::new(Duration::from_secs(3), Duration::from_secs(1));

        clock.advance(Duration::from_secs(1));
        lc.on_probe_sent(clock.now(), clock.wall());

        // 500 ms normal tick -> 500 ms accumulated.
        clock.advance(Duration::from_millis(500));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: false
            }
        );

        // Exact 1 s monotonic jump (GC/VM stall) -> exempted!
        clock.advance(Duration::from_secs(1));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: true
            }
        );
        assert_eq!(lc.unanswered(), Duration::from_millis(500));

        // 10 s macOS sleep: monotonic advances 500 ms, wall jumps +10 s -> exempted!
        clock.advance_wall(Duration::from_secs(10));
        clock.advance(Duration::from_millis(500));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: true
            }
        );
        assert_eq!(lc.unanswered(), Duration::from_millis(500));

        // Backward wall-clock step (NTP) with 500 ms monotonic tick -> counts normally.
        clock.rewind_wall(Duration::from_secs(5));
        clock.advance(Duration::from_millis(500));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: false
            }
        );
        assert_eq!(lc.unanswered(), Duration::from_secs(1));

        // 999 ms jump (< 1 s) -> counts!
        clock.advance(Duration::from_millis(999));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: false,
                stalled: false
            }
        );
        assert_eq!(lc.unanswered(), Duration::from_millis(1999));

        // 500 ms + 500 ms -> 2999 ms (still alive), then +1 ms -> 3000 ms (confirmed dead!).
        clock.advance(Duration::from_millis(500));
        assert!(!lc.tick(clock.now(), clock.wall()).dead);
        clock.advance(Duration::from_millis(500));
        assert!(!lc.tick(clock.now(), clock.wall()).dead);
        clock.advance(Duration::from_millis(1));
        assert_eq!(
            lc.tick(clock.now(), clock.wall()),
            TickOutcome {
                dead: true,
                stalled: false
            }
        );
    }

    #[test]
    fn zero_durations_fall_back_to_safe_defaults() {
        let lc = LivenessClock::new(Duration::ZERO, Duration::ZERO);
        assert_eq!(lc.timeout(), DIRECT_PONG_TIMEOUT);
        assert_eq!(lc.stall_threshold(), DIRECT_LIVENESS_STALL_THRESHOLD);
    }
}
