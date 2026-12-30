use super::types::RouteKind;

pub const DEGRADED_ENTER_RTT_MS: u64 = 1_200;
pub const DEGRADED_EXIT_RTT_MS: u64 = 800;
pub const DEGRADED_MIN_SAMPLES: u32 = 3;
pub const SLOW_NOTICE_AFTER_MS: u64 = 3_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RttEstimator {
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

    pub fn degraded_since_ms(&self) -> Option<u64> {
        self.degraded_since_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkPhase {
    Connected,
    Syncing,
    Probing,
    Reconnecting,
    Degraded,
    Suspended,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkHealth {
    pub environment_id: String,
    pub phase: LinkPhase,
    pub route_kind: Option<RouteKind>,
    pub via_hub_id: Option<String>,
    pub smoothed_rtt_ms: Option<u64>,
    pub last_rtt_ms: Option<u64>,
    pub last_inbound_age_ms: Option<u64>,
    pub phase_elapsed_ms: u64,
    pub next_retry_at_ms: Option<u64>,
    pub dial_blocked_until_ms: Option<u64>,
    /// Tell the person that the connection is slow. A check and a sync never set it.
    pub show_slow_notice: bool,
}

pub fn shows_slow_notice(phase: LinkPhase, elapsed_ms: u64) -> bool {
    match phase {
        LinkPhase::Degraded => true,
        LinkPhase::Reconnecting => elapsed_ms >= SLOW_NOTICE_AFTER_MS,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkObservation {
    Connecting,
    Connected {
        route_kind: RouteKind,
        rtt_ms: Option<u64>,
    },
    ProbeSent,
    Answered {
        rtt_ms: Option<u64>,
    },
    Closed {
        close_code: Option<u16>,
        retry_at_ms: Option<u64>,
    },
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkRecoveryReport {
    pub sockets_probed: u32,
    pub dials_restarted: u32,
    pub hosts_redialed: u32,
}
