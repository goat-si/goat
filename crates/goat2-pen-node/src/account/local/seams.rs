//! What part `local` needs from lanes beside the account lane that they do not expose yet. Each port names the Go
//! code it stands for and answers as Go does with that lane's state empty; Go returns nothing from either, so the
//! callers go on.
//!
//! Integrator hand-offs (P2-G devlog, "Ports to other lanes"):
//!
//! - [`redial_uplinks`]: P2-C's `Links::redial_uplinks` (`links/slots.rs`, `pub(super)` today) made reachable through
//!   `crate::runtime::Ports::links` and called here.
//! - [`clear_relay_latch`]: a reset of P2-A's `RelayBoard` relay-reached latch (`relayReachedUp`, `relayLastUp`)
//!   added on `Core::relays()` and called here.
//!
//! Owner: lane P2-G (account), part `local`.

use super::super::Account;

/// Links (P2-C): `func (d *Daemon) redialUplinks()` (`wake.go:48-57`): the uplinks dial again so a changed
/// entitlement header takes effect. Without the hand-off the uplinks keep the header they dialled with until their
/// next dial.
pub(crate) fn redial_uplinks(_acct: &Account) {}

/// Runtime (P2-A): `d.relayReachedUp.Store(false); d.relayLastUp.Store(0)` (`account.go:1001-1002, 1021-1022`).
/// `RelayBoard` has no such latch yet, so there is nothing to clear.
pub(crate) fn clear_relay_latch(_acct: &Account) {}
