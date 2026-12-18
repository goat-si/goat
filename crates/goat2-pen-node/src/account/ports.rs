//! What the account lane needs from lanes built beside it that it cannot reach as a type of this crate. Every method
//! has Go's answer with that lane's state empty as its default, so a node without the lane behaves as Go's with
//! nothing there.
//!
//! Rule for the parts of this lane: append methods (with a default) only; never change one another part calls.
//!
//! Owner: lane P2-G (account).

/// Phone and browser clients (P2-H, `clients/`): what an account change or an account deletion does to them.
pub trait ClientHooks: Send + Sync {
    /// `closeAccountVerifiedClients`: closes every client admitted by an account assertion.
    fn close_account_verified_clients(&self) {}
    /// `tempWeb.revokeAll` and `closeTempWebClients(nil)`: revokes every temporary web session; the count revoked.
    fn revoke_all_temp_web(&self, _now_ms: i64) -> Result<usize, String> {
        Ok(0)
    }
    /// `ownerGuard.ForceReleaseOwnerLineage(sub)`.
    fn release_owner_lineage(&self, _sub: &str) {}
    /// `roomKeys.isPhoneRevoked(accountID, meshID, noisePub)` (`account_room_key.go:381-395`): the account room key
    /// book revoked this phone (a broken book revokes every phone); the QR approval refuses its signature.
    fn is_phone_revoked(&self, _account_id: &str, _mesh_id: &str, _noise_pub: &str) -> bool {
        false
    }
}
