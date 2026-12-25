//! What a link does right now, for one host: smoothed round trip, phase and whether to tell the person that it is slow.
//!
//! Pure data and arithmetic. [`super::ConnectionSupervisor::link_health`] fills it from the governor, from what an app
//! that dials on its own reports ([`LinkObservation`]), or from the Hub that carries a peer.

use super::types::RouteKind;

/// A smoothed round trip from here on is slow, once [`DEGRADED_MIN_SAMPLES`] were taken.
pub const DEGRADED_ENTER_RTT_MS: u64 = 1_200;
/// A slow link counts as normal again below this smoothed round trip.
pub const DEGRADED_EXIT_RTT_MS: u64 = 800;
/// Samples before a link can count as slow: the first ones after a wake include the radio starting up.
pub const DEGRADED_MIN_SAMPLES: u32 = 3;
/// A host that reconnects for this long is worth a notice.
pub const SLOW_NOTICE_AFTER_MS: u64 = 3_000;

/// Smoothed round trip: seven eighths old, one eighth new (`packages/goat2-client/src/smoothedRtt.ts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RttEstimator {
    /// Eight times the smoothed value, so the integer division loses nothing that matters.
    smoothed_x8: Option<u64>,
    last_ms: Option<u64>,
    samples: u32,
    degraded_since_ms: Option<u64>,
}

impl RttEstimator {
    pub fn record(&mut self, sample_ms: u64, now_ms: u64) {
        let sample = sample_ms.max(1);
        self.smoothed_x8 = Some(match self.smoothed_x8 {
            None => sample.saturating_mul(8),
            Some(old) => (old - old / 8).saturating_add(sample),
        });
        self.last_ms = Some(sample);
        self.samples = self.samples.saturating_add(1);
        let smoothed = self.smoothed_ms().unwrap_or(0);
        if self.degraded_since_ms.is_some() {
            if smoothed < DEGRADED_EXIT_RTT_MS {
                self.degraded_since_ms = None;
            }
        } else if self.samples >= DEGRADED_MIN_SAMPLES && smoothed >= DEGRADED_ENTER_RTT_MS {
            self.degraded_since_ms = Some(now_ms);
        }
    }

    pub fn smoothed_ms(&self) -> Option<u64> {
        self.smoothed_x8.map(|v| v / 8)
    }

    pub fn last_ms(&self) -> Option<u64> {
        self.last_ms
    }

    /// Since when the link counts as slow.
    pub fn degraded_since_ms(&self) -> Option<u64> {
        self.degraded_since_ms
    }
}

/// What a host's link does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkPhase {
    Connected,
    /// Connected, and the app catches up on what it missed.
    Syncing,
    /// Connected, and a check after a wake or a path change waits for its answer.
    Probing,
    Reconnecting,
    /// Connected with a slow round trip.
    Degraded,
    /// The app is in the background and holds no socket.
    Suspended,
    /// No network, not wanted, signed out, or a peer its Hub cannot reach.
    Offline,
}

/// One host's link, as [`super::ConnectionSupervisor::link_health`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkHealth {
    pub environment_id: String,
    pub phase: LinkPhase,
    pub route_kind: Option<RouteKind>,
    /// The Hub that carries this peer when it has no socket of its own. The other values are that Hub's.
    pub via_hub_id: Option<String>,
    pub smoothed_rtt_ms: Option<u64>,
    pub last_rtt_ms: Option<u64>,
    pub last_inbound_age_ms: Option<u64>,
    pub phase_elapsed_ms: u64,
    pub next_retry_at_ms: Option<u64>,
    /// The relay's data cap (4430) forbids a dial before this time.
    pub dial_blocked_until_ms: Option<u64>,
    /// Tell the person that the connection is slow. A check and a sync never set it.
    pub show_slow_notice: bool,
}

/// Whether a phase that lasts this long deserves a notice.
pub fn shows_slow_notice(phase: LinkPhase, elapsed_ms: u64) -> bool {
    match phase {
        LinkPhase::Degraded => true,
        LinkPhase::Reconnecting => elapsed_ms >= SLOW_NOTICE_AFTER_MS,
        _ => false,
    }
}

/// What an app that dials on its own saw on one socket ([`super::ConnectionSupervisor::report_link_observation`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkObservation {
    Connecting,
    Connected {
        route_kind: RouteKind,
        rtt_ms: Option<u64>,
    },
    /// The app asked the host something to see whether it answers.
    ProbeSent,
    /// The host answered.
    Answered {
        rtt_ms: Option<u64>,
    },
    Closed {
        close_code: Option<u16>,
        retry_at_ms: Option<u64>,
    },
    /// The app no longer wants this host connected. It is about the host, whatever socket it names.
    Stopped,
}

/// What a wake or a path change set in motion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkRecoveryReport {
    pub sockets_probed: u32,
    pub dials_restarted: u32,
    pub hosts_redialed: u32,
}
