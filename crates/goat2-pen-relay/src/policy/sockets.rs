//! Policy selects sockets and close codes. The core walks `Server.socks` under its own locks.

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
    /// Snapshot matches and return the number closed. Close clients and tunnels before uplinks so offline closes
    /// cannot mask `code`.
    fn kick_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize;

    /// Recheck under the room lock after possible renewal, close matches with 4403, then kick account rooms.
    fn kick_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize;

    /// `hasCompetingOwnerSockLocked`: whether a live socket of `account_id` holds another owner lineage.
    fn has_competing_owner_socket(&self, account_id: &str, lineage_id: &str) -> bool;

    /// Erase registrations from memory and disk or return [`RevocationError::PushErase`] on rewrite failure. The
    /// no-op default is only for relays without push.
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
