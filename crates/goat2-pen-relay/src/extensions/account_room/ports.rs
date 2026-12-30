//! Account-room handles release meter and quota references before the socket reservation on every exit
//! (`relayserver.go:832-890`, `outq.go:56-77`, `meter.go`, `quota.go`).

use std::sync::Arc;

use crate::contract::Limits;
use crate::extensions::Grant;

/// The relay core and accounting, as an account-room session sees them.
pub trait AccountRoomHost: Send + Sync + 'static {
    /// `s.Limits`: auth, idle and write timeouts. Zero fields mean the defaults (the handler resolves them).
    fn limits(&self) -> Limits;

    /// Reserve a handler and source budget until drop. Shutdown or relay/source socket caps return `None` (429).
    fn reserve(&self, source_key: &str) -> Option<Box<dyn SocketSlot>>;

    /// Attach the account meter when enabled or the grant sets a cap (`accountroom.go:205-220`). `None` leaves
    /// frames unmetered, including when the account is unavailable.
    fn attach_meter(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomMeter>>;

    /// Attach quota when enabled or the grant sets a rate (`accountroom.go:222-237`). `None` leaves broadcasts
    /// unshaped.
    fn attach_quota(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomQuota>>;
}

/// A reserved socket (Go's `sock` between `reserve` and `unreserve`). Dropping it releases the reservation.
pub trait SocketSlot: Send + Sync {
    /// Broadcasts may retain the queue budget after slot release and must still balance charges.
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
    /// Charge positive control bytes and mark usage dirty if they fit. On refusal charge nothing and return
    /// false. Both refusal and reaching the cap trigger sibling closures.
    fn charge(&self, n: u64) -> bool;
}

/// The quota account attached to a member (`quotaAccount.allowFrame`).
pub trait RoomQuota: Send + Sync {
    /// Check both frame and byte buckets, counting refusals in quota stats.
    fn allow_frame(&self, len: usize) -> bool;
}
