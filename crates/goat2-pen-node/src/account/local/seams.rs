//! What part `local` needs from lanes beside the account lane. Each port names the Go code it stands for; Go returns
//! nothing from either, so the callers go on.
//!
//! - [`redial_uplinks`]: P2-C's `Links::redial_uplinks` through the links handle (P2-G hand-off 3); a node without the
//!   links lane has no uplink to redial.
//! - [`clear_relay_latch`]: P2-A's `RelayBoard::clear_reached` (P2-G hand-off 4).
//!
//! Owner: lane P2-G (account), part `local`.

use super::super::Account;

/// Links (P2-C): `func (d *Daemon) redialUplinks()` (`wake.go:48-57`): the uplinks dial again so a changed
/// entitlement header takes effect.
pub(crate) fn redial_uplinks(acct: &Account) {
    if let Some(links) = acct.hooks().links() {
        links.redial_uplinks(&acct.core);
    }
}

/// Runtime (P2-A): `d.relayReachedUp.Store(false); d.relayLastUp.Store(0)` (`account.go:1001-1002, 1021-1022`).
pub(crate) fn clear_relay_latch(acct: &Account) {
    acct.core.relays().clear_reached();
}
