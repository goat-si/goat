//! Every call part `local` makes into another account part (admission, joiner) or into a lane function that is not
//! reachable from here yet. Each seam names the Go function and carries its signature; until the lead connects it
//! after merging the parts it answers [`not_connected`] ("account part <x> is not connected yet").
//!
//! Callers: an error from `login_flights_forget` or `clear_qr_challenges` fails the sign-out as Go's would (the
//! teardown still runs); `clear_vouches`, `poke_vouch`, `cancel_account_join_non_blocking`, `redial_uplinks` and
//! `clear_relay_latch` return nothing in Go, so their callers go on; `mesh_vouch_counts` leaves `meshVouch` out of
//! `account.status`.
//!
//! In this crate's unit tests [`super::Part::test_empty_parts`] makes every seam answer as Go does with the other
//! part's state empty.
//!
//! Owner: lane P2-G (account), part `local`.

use goat2_pen_proto::control::answers::MeshVouchStatus;
use goat2_pen_proto::mesh::view::View;

use super::super::Account;

/// The seam error.
pub(crate) fn not_connected(part: &str) -> String {
    format!("account part {part} is not connected yet")
}

#[cfg(test)]
fn empty(acct: &Account) -> bool {
    acct.local
        .test_empty_parts
        .load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(not(test))]
fn empty(_acct: &Account) -> bool {
    false
}

/// Joiner: `func (f *loginFlights) forget() error` (`login_flight.go`): cancels every live login flight and writes the
/// sign-out fence.
pub(crate) fn login_flights_forget(acct: &Account) -> Result<(), String> {
    if empty(acct) {
        return Ok(());
    }
    Err(not_connected("joiner"))
}

/// Joiner: `func (d *Daemon) clearVouchesLocked()` (`vouch.go:38-58`), under `acct_save`.
pub(crate) fn clear_vouches(acct: &Account) -> Result<(), String> {
    if empty(acct) {
        return Ok(());
    }
    Err(not_connected("joiner"))
}

/// Joiner: `func (d *Daemon) pokeVouch()` (`vouch.go:31-36`).
pub(crate) fn poke_vouch(acct: &Account) {
    let _ = empty(acct);
}

/// Joiner: the counting half of `func (d *Daemon) meshVouchStatus(account string, v *mesh.View) *MeshVouchStatus`
/// (`vouch.go:60-90`), called once this node is known to be a voucher.
pub(crate) fn mesh_vouch_counts(
    acct: &Account,
    account: &str,
    v: &View,
) -> Result<MeshVouchStatus, String> {
    if empty(acct) {
        // An empty vouch journal: every other member is pending.
        let _ = account;
        let me = &acct.core.keys().node_id;
        let pending = v.members.values().filter(|m| &m.node_id != me).count();
        return Ok(MeshVouchStatus {
            pending: i64::try_from(pending).unwrap_or(i64::MAX),
            ..MeshVouchStatus::default()
        });
    }
    Err(not_connected("joiner"))
}

/// Admission: `func (p *pendingBook) clearQRChallenges() error` (`pending.go`).
pub(crate) fn clear_qr_challenges(acct: &Account) -> Result<(), String> {
    if empty(acct) {
        return Ok(());
    }
    Err(not_connected("admission"))
}

/// Joiner: `func (d *Daemon) cancelAccountJoinNonBlocking(clearStatus bool) uint64` (`account_join.go:92`).
pub(crate) fn cancel_account_join_non_blocking(
    acct: &Account,
    clear_status: bool,
) -> Result<u64, String> {
    if empty(acct) {
        if clear_status {
            acct.set_mesh_join_status(None);
        }
        return Ok(0);
    }
    Err(not_connected("joiner"))
}

/// Links (P2-C): `func (d *Daemon) redialUplinks()` (`wake.go:48-57`); Rust's `Links::redial_uplinks` is
/// `pub(super)` in `links/slots.rs`. The integrator makes it reachable and calls it here.
pub(crate) fn redial_uplinks(acct: &Account) {
    let _ = empty(acct);
}

/// Runtime (P2-A): `d.relayReachedUp.Store(false); d.relayLastUp.Store(0)` (`account.go:1001-1002, 1021-1022`), the
/// relay latch on P2-A's `RelayBoard`, which has no reset yet. The integrator adds one and calls it here.
pub(crate) fn clear_relay_latch(acct: &Account) {
    let _ = empty(acct);
}
