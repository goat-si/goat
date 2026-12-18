//! This lane as the account lane's [`ClientHooks`] (P2-G hand-off 5) and as the services lane's [`ClientEvents`] (P2-H
//! Open Gap 1): what an account change, a list change, a registration's end and an account deletion do to phones and
//! browsers.
//!
//! The account hooks are synchronous (the account lane calls several of them under `acctSave`, a plain lock): each
//! close here claims and cuts the sessions it names at once (P2-D's cut is synchronous: nothing more is sent or received
//! on them once it returns), and their serve tasks finish on their own. Go's `closeAndWait` also waits for that end;
//! the asynchronous [`Clients::account_reset`] and the services events wait. Every account hook that drops what an
//! account admitted also raises the account reset generation first, so an account or temporary web handshake admitted
//! before the change never registers after it (lane P2-H review round 1, finding 4).
//!
//! Owner: lane P2-H (phones and browsers), added by the P2-2b integration. Ports `closeAccountVerifiedClients` and
//! `closeTempWebClients` (`pen/internal/daemon/clients.go:647-669`), `tempWeb.revokeAll` (`temp_web.go`),
//! `ForceReleaseOwnerLineage`, `TombstoneMaxGen` and `ClaimOwnerLineage` (`owner_lineage.go`),
//! `roomKeys.isPhoneRevoked` and `clear` (`account_room_key.go`), `phoneAdmits.clearAll`
//! (`phone_account_admit.go`), and the client tails of `opClients` (`clientops.go:362-384`), `endRegistration`
//! (`clients.go:442-480`) and `revokeAllServiceClientsWithIDs` (`account.go:2408-2418`).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::holder::HolderClient;

use super::Clients;
use super::lineage::Lineage;
use super::live::{Kind, close_handshakes, wait_closed};
use crate::account::ports::ClientHooks;
use crate::services::ClientEvents;

/// The account lane's handle on this lane (held weakly: the account lane must not keep the clients lane alive).
#[derive(Debug)]
pub struct AccountHooks(Weak<Clients>);

impl Clients {
    /// This lane as the account lane's [`ClientHooks`] (`AccountLane::hooks().set_clients(..)`).
    pub fn account_hooks(self: &Arc<Self>) -> Arc<dyn ClientHooks> {
        Arc::new(AccountHooks(Arc::downgrade(self)))
    }

    /// The tail of `revokeAllServiceClientsWithIDs`: closes (4401) every client and pairing session and every
    /// handshake (both taken at once, before any wait), and waits for them; how many sessions it closed.
    pub async fn revoke_all_clients(&self) -> usize {
        let handshakes = self.live.handshakes(|_| true);
        let matched = self.live.select(|_| true);
        wait_closed(&matched).await;
        close_handshakes(handshakes).await;
        matched.len()
    }

    /// Ends the account reset generation now: every account or temporary web handshake admitted before fails its
    /// registration or commit.
    fn end_account_epoch(&self) {
        self.account_epoch.fetch_add(1, Ordering::SeqCst);
    }
}

impl ClientHooks for AccountHooks {
    fn close_account_verified_clients(&self) {
        if let Some(c) = self.0.upgrade() {
            c.end_account_epoch();
            c.live.select(|l| matches!(l.kind, Kind::Account { .. }));
        }
    }

    fn revoke_all_temp_web(&self, now_ms: i64) -> Result<usize, String> {
        let Some(c) = self.0.upgrade() else {
            return Ok(0);
        };
        c.end_account_epoch();
        let (revoked, saved) = c.temp_web.revoke_all(u64::try_from(now_ms).unwrap_or(0));
        // `closeTempWebClients(nil)`: also when the tombstone file could not be written.
        c.live.select(|l| l.temp_web().is_some());
        saved.map(|()| revoked)
    }

    fn release_owner_lineage(&self, sub: &str) {
        if let Some(c) = self.0.upgrade() {
            c.lineage().force_release(sub);
        }
    }

    fn is_phone_revoked(&self, account_id: &str, mesh_id: &str, noise_pub: &str) -> bool {
        self.0
            .upgrade()
            .is_some_and(|c| c.room.is_phone_revoked(account_id, mesh_id, noise_pub))
    }

    fn clear_phone_admits(&self) {
        if let Some(c) = self.0.upgrade() {
            c.admits.clear_all();
        }
    }

    fn clear_room_keys(&self) -> Result<(), String> {
        self.0.upgrade().map_or(Ok(()), |c| c.room.clear())
    }

    fn tombstone_max_gen(&self, sub: &str) -> Option<u64> {
        self.0
            .upgrade()
            .and_then(|c| c.lineage().tombstone_max_gen(sub))
    }

    fn claim_owner_lineage(
        &self,
        sub: &str,
        lineage_id: &str,
        mesh_id: &str,
        generation: u64,
    ) -> Result<(), String> {
        let Some(c) = self.0.upgrade() else {
            return Ok(());
        };
        c.claim_lineage(Lineage {
            account_sub: sub.to_owned(),
            lineage_id: lineage_id.to_owned(),
            mesh_id: mesh_id.to_owned(),
            generation,
            ..Lineage::default()
        })
        .map(|_| ())
        .map_err(|conflict| conflict.1.to_string())
    }
}

impl ClientEvents for Clients {
    fn account_deleting(&self) -> bool {
        self.account.deleting()
    }

    fn registration_ended<'a>(&'a self, reg: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(Clients::registration_ended(self, reg))
    }

    fn clients_changed<'a>(
        &'a self,
        reg: &'a str,
        list: &'a [HolderClient],
        dropped_ids: &'a [String],
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            Clients::clients_changed(self, reg, list).await;
            if !dropped_ids.is_empty() {
                // `notifyPushRevokeForDevicesAsync(droppedIDs)` (`clientops.go:380-382`).
                self.account.notify_push_revoke(dropped_ids);
            }
        })
    }

    fn revoke_all_clients(&self) -> BoxFuture<'_, usize> {
        Box::pin(Clients::revoke_all_clients(self))
    }
}
