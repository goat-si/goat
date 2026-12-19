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
    /// `phoneAdmits.clearAll()`: drops every phone account admission waiting for an answer (account deletion).
    fn clear_phone_admits(&self) {}
    /// `roomKeys.clear()`: forgets the account room key (account deletion).
    fn clear_room_keys(&self) -> Result<(), String> {
        Ok(())
    }
    /// `ownerGuard.TombstoneMaxGen(sub)`: the highest generation a deleted lineage of `sub` reached, if any.
    fn tombstone_max_gen(&self, _sub: &str) -> Option<u64> {
        None
    }
    /// `ClaimOwnerLineage(CanonicalOwnerLineage{AccountSub, LineageID, MeshID, Generation})`.
    fn claim_owner_lineage(
        &self,
        _sub: &str,
        _lineage_id: &str,
        _mesh_id: &str,
        _generation: u64,
    ) -> Result<(), String> {
        Ok(())
    }
}
