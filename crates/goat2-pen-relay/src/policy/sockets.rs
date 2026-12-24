//! What the policy asks of the relay core (P3-A) about live sockets: Go's `kickSockets`, `kickEntitlements` and
//! `hasCompetingOwnerSockLocked`, which walk `Server.socks` under the core's locks. The policy decides who is
//! kicked and with which code; the core finds and closes the sockets.

use super::entitlement::Entitlement;
use super::gotime::GoTime;
use super::revocation::RevocationError;

/// What the policy reads of one live socket.
#[derive(Clone, Copy, Debug)]
pub struct SocketView<'a> {
    /// An uplink (`roleNode`); clients and tunnels are not.
    pub uplink: bool,
    pub node_id: &'a str,
    pub jwt_jti: &'a str,
    pub jwt_sub: &'a str,
    /// Zero when the socket's JWT had no `iat` (or it had no JWT).
    pub jwt_iat: GoTime,
    /// The entitlement in force (after any in-band renewal).
    pub ent: Option<&'a Entitlement>,
    pub owner_account_id: &'a str,
    pub owner_lineage_id: &'a str,
}

/// A socket matcher.
pub type SocketMatch<'a> = dyn Fn(&SocketView<'_>) -> bool + Send + Sync + 'a;
/// An entitlement matcher.
pub type EntitlementMatch<'a> = dyn Fn(&Entitlement) -> bool + Send + Sync + 'a;

/// The core's side of revocations and owner slots.
pub trait SocketKicks: Send + Sync {
    /// `kickSockets`: snapshot the matching sockets, then end each one still open with `code`, clients and tunnels
    /// before uplinks (so a client matching both gets `code`, not the offline close its uplink would cause). Returns
    /// how many it ended.
    fn kick_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize;

    /// `kickEntitlements`: the same for sockets whose entitlement matches, closed 4403, re-checking the match under the
    /// room's lock (an in-band renewal may have replaced it); then the account rooms (`kickAccountRoomEntitlements`).
    fn kick_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize;

    /// `hasCompetingOwnerSockLocked`: whether a live socket of `account_id` holds another owner lineage.
    fn has_competing_owner_socket(&self, account_id: &str, lineage_id: &str) -> bool;

    /// `eraseAccount`: permanently deletes a deleted account's push registrations, in memory and in the push store. Fails
    /// with [`RevocationError::PushErase`] while the store's files could not be rewritten.
    ///
    /// The default erases nothing. It is only for a relay without a push service ([`NoSockets`], tests); the relay core
    /// implements it.
    fn erase_push_account(&self, account_id: &str) -> Result<(), RevocationError> {
        let _ = account_id;
        Ok(())
    }
}

/// A relay with no sockets (tests, and the endpoints before the core is wired).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSockets;

impl SocketKicks for NoSockets {
    fn kick_sockets(&self, _: u16, _: &SocketMatch<'_>) -> usize {
        0
    }

    fn kick_entitlements(&self, _: &EntitlementMatch<'_>) -> usize {
        0
    }

    fn has_competing_owner_socket(&self, _: &str, _: &str) -> bool {
        false
    }
}
