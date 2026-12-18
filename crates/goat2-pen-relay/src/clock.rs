//! The wall clock behind revocation TTLs, owner slot leases, entitlement times, WS ticket expiry and the meter's UTC
//! month and day (Go's `Server.Now`, `relayserver.go:228-229`, and `EntitlementVerifier.now`). Timers and
//! timeouts use tokio's clock instead, so tests drive them with `tokio::time::pause`.
//!
//! Owner: P3-0, then the P3-A integrator.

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
