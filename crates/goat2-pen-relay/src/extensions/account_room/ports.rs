//! What an account room needs from the rest of the relay. Go's handler reaches into `Server` internals that belong
//! to other lanes: `s.reserve` / `s.unreserve` and the per-socket `budget` (P3-A, `relayserver.go:832-890`,
//! `outq.go:56-77`), the account meter (`accountLocked`, `applyEntitlement`, `fits`, `charge`, `overCapSiblings`,
//! `meterDirty`, `dropAccountLocked`) and the quota account (`acquireQuotaKeyLocked`, `allowFrame`,
//! `releaseQuotaLocked`) (P3-C, `meter.go`, `quota.go`), and `s.Limits`. These ports are that seam: P3-A's wiring
//! implements [`AccountRoomHost`] over the core and P3-C's components; the tests implement it over fakes.
//!
//! Handles release what they hold when dropped, so every exit path of a session gives back its socket, meter and
//! quota references exactly once, in Go's order (the meter and quota before the socket reservation).

use std::sync::Arc;

use crate::contract::Limits;
use crate::extensions::Grant;

/// The relay core and accounting, as an account-room session sees them.
pub trait AccountRoomHost: Send + Sync + 'static {
    /// `s.Limits`: auth, idle and write timeouts. Zero fields mean the defaults (the handler resolves them).
    fn limits(&self) -> Limits;

    /// `s.reserve(k, false)` for a socket from `source_key` (`clientSourceKey`): count it against the relay-wide
    /// and per-source socket caps and the shutdown flag, add it to the handlers Close waits for, and give it a queue
    /// budget on the source's share. `None` refuses the upgrade 429 "too many sockets". Dropping the slot is
    /// `s.unreserve(k)` and `s.handlers.Done()`.
    fn reserve(&self, source_key: &str) -> Option<Box<dyn SocketSlot>>;

    /// Attach the account meter (`accountroom.go:205-220`): when metering is on or the entitlement carries a byte
    /// cap, take a reference on the meter of `accountBillingKey(account_id)` and apply the entitlement to it.
    /// `None` when neither holds (or the core has no account for it): frames are then not metered. Dropping the
    /// handle is `dropAccountLocked`.
    fn attach_meter(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomMeter>>;

    /// Attach the account quota bucket (`accountroom.go:222-237`): when quotas are on or the entitlement sets a
    /// rate, take a reference on the quota account of `accountBillingKey(account_id)` and apply the entitlement.
    /// `None` leaves broadcasts unshaped. Dropping the handle is `releaseQuotaLocked`.
    fn attach_quota(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomQuota>>;
}

/// A reserved socket (Go's `sock` between `reserve` and `unreserve`). Dropping it releases the reservation.
pub trait SocketSlot: Send + Sync {
    /// The socket's queue budget. It may outlive the slot for a moment (a broadcast already holding the member),
    /// as Go's `budget` does after `unreserve`; charges then still balance.
    fn budget(&self) -> Arc<dyn QueueBudget>;
}

/// Go's `budget` (`outq.go:56-77`): bytes of queued frames charged to the source's share and the relay-wide total.
pub trait QueueBudget: Send + Sync {
    /// `try`: charge `n` bytes, or charge nothing and return false.
    fn try_charge(&self, n: usize) -> bool;
    /// `release`: give back `n` bytes charged before.
    fn release(&self, n: usize);
}

/// The account meter attached to a member (`chargeAccountRoom`, `accountroom.go:390-407`).
pub trait RoomMeter: Send + Sync {
    /// Charge `n` (> 0) control bytes at the traffic clock's now: when they do not fit the allowance and cap,
    /// close the account's other over-cap sockets (`overCapSiblings`) and return false, charging nothing;
    /// otherwise charge them, mark the meter state dirty, close the over-cap siblings if the cap is now reached,
    /// and return true.
    fn charge(&self, n: u64) -> bool;
}

/// The quota account attached to a member (`quotaAccount.allowFrame`).
pub trait RoomQuota: Send + Sync {
    /// Whether one frame of `len` bytes fits the account's frame and byte buckets now (counting a refusal in the
    /// quota stats when it does not).
    fn allow_frame(&self, len: usize) -> bool;
}
