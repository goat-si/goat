//! Wall time drives leases, expiries and metering (`Server.Now`, `relayserver.go:228-229`,
//! `EntitlementVerifier.now`). Timers use Tokio's independently pausable clock.

use std::time::SystemTime;

/// A wall clock. Tests pass a fixed or stepped one.
pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}

/// The system's wall clock: Go's nil `Now`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}
