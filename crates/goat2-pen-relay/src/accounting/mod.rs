//! The core checks quotas and charges accounts under its room lock. Accounting never takes a core lock. Port of
//! `pen/internal/relayserver/meter.go`, `meterstate.go`, `quota.go`, `observe.go` and `traffic.go`.

pub mod meter;
pub mod meterstate;
pub mod observe;
pub mod quota;
pub mod traffic;

pub use meter::{Account, Forward, MeterBook, RoomBilling, RoomId, Usage};
pub use observe::{EntitlementCounters, ObserveSnapshot};
pub use quota::{QuotaAccount, QuotaBook, QuotaStats};
pub use traffic::{LiveBytes, SessionEnd, SessionTally, Traffic};

use std::collections::BTreeSet;
use std::time::Duration;

/// Free control bytes per second and burst (`DefaultControlRate`, `DefaultControlBurst`).
pub const DEFAULT_CONTROL_RATE: f64 = (8 << 10) as f64;
pub const DEFAULT_CONTROL_BURST: f64 = (32 << 20) as f64;
/// Accounts the relay keeps; one past it gets no metered session, 4429 (`MaxAccounts`).
pub const MAX_ACCOUNTS: usize = 1 << 20;
/// How often a full account map is scanned for idle accounts (`PruneEvery`).
pub const PRUNE_EVERY: Duration = Duration::from_secs(60);
/// Node ids the traffic log may list (`MaxTrafficNodes`).
pub const MAX_TRAFFIC_NODES: usize = 256;
/// How often the relay writes its totals, only when something changed (`SummaryEvery`).
pub const SUMMARY_EVERY: Duration = Duration::from_secs(10 * 60);

/// Metering (`Meter`); the zero value meters nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meter {
    /// Metered payload bytes one account may move in a UTC calendar month, both ways together; 0 turns metering off.
    pub cap: u64,
    /// The control allowance's refill per second and size; at or below zero means the default.
    pub control_rate: f64,
    pub control_burst: f64,
}

impl Meter {
    /// `metering`.
    pub fn metering(&self) -> bool {
        self.cap > 0
    }

    /// The rate and burst `refillLocked` uses.
    pub fn control_allowance(&self) -> (f64, f64) {
        let rate = if self.control_rate > 0.0 {
            self.control_rate
        } else {
            DEFAULT_CONTROL_RATE
        };
        let burst = if self.control_burst > 0.0 {
            self.control_burst
        } else {
            DEFAULT_CONTROL_BURST
        };
        (rate, burst)
    }
}

/// Post-auth account quotas. Nonpositive rates disable individual limits, all off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quota {
    pub bytes_per_sec: f64,
    pub burst_bytes: f64,
    pub frames_per_sec: f64,
    pub burst_frames: f64,
    pub sessions_per_sec: f64,
    pub burst_sessions: f64,
}

impl Quota {
    /// `quotaEnabled`.
    pub fn enabled(&self) -> bool {
        self.bytes_per_sec > 0.0 || self.frames_per_sec > 0.0 || self.sessions_per_sec > 0.0
    }

    /// Nonpositive bursts default to `max(rate, 1)` (`effectiveBurst`, `quota.go:153-158`, callers at
    /// `quota.go:118,164-170,189,209,217`).
    pub fn effective_bursts(&self) -> (f64, f64, f64) {
        let burst = |rate: f64, burst: f64| if burst > 0.0 { burst } else { rate.max(1.0) };
        (
            burst(self.bytes_per_sec, self.burst_bytes),
            burst(self.frames_per_sec, self.burst_frames),
            burst(self.sessions_per_sec, self.burst_sessions),
        )
    }
}

/// Go's opt-in `DefaultQuota` for shared relays.
pub const fn default_quota() -> Quota {
    Quota {
        bytes_per_sec: (16 << 20) as f64,
        burst_bytes: (64 << 20) as f64,
        frames_per_sec: 4096.0,
        burst_frames: 8192.0,
        sessions_per_sec: 32.0,
        burst_sessions: 128.0,
    }
}

/// `Meter`, `Quota` and `TrafficNodes`. The core receives the traffic log writer separately.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountingConfig {
    pub meter: Meter,
    pub quota: Quota,
    /// Full node ids that get totals and session lines in the traffic log; the relay-wide totals count every session.
    pub traffic_nodes: BTreeSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metering_and_quotas_are_off_until_set() {
        let a = AccountingConfig::default();
        assert!(!a.meter.metering());
        assert_eq!(a.meter.control_allowance(), (8192.0, 33554432.0));
        assert!(!a.quota.enabled());
        assert!(default_quota().enabled());
        let frames_only = Quota {
            frames_per_sec: 1.0,
            ..Quota::default()
        };
        assert!(frames_only.enabled());
        let bursts_only = Quota {
            burst_bytes: 1.0,
            burst_frames: 1.0,
            burst_sessions: 1.0,
            ..Quota::default()
        };
        assert!(!bursts_only.enabled());
    }

    #[test]
    fn unset_bursts_fall_back_to_the_rate_but_never_below_one() {
        let q = Quota {
            bytes_per_sec: 1000.0,
            burst_bytes: 0.0,
            frames_per_sec: 0.5,
            burst_frames: -1.0,
            sessions_per_sec: 2.0,
            burst_sessions: 9.0,
        };
        assert_eq!(q.effective_bursts(), (1000.0, 1.0, 9.0));
        assert_eq!(Quota::default().effective_bursts(), (1.0, 1.0, 1.0));
    }
}
