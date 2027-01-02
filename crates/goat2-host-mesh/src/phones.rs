//! This machine's paired phones (R-D phones slice 3b, docs/design/mesh-phones.md, owner-approved 2026-11-30): a phone
//! is a goat2 service client of this machine, never a mesh member. The list lives in "<data dir>/mesh/phones.json" and
//! is sent to the Pen node with service.clients on every registration of the goat2 service and on every change, so
//! the node admits exactly these phones' Noise keys.
//!
//! The file follows the S16 bindings rules: a file that does not parse is moved aside ("phones.json.unreadable-<unix
//! seconds>") and never overwritten; one that exists but cannot be read or moved aside leaves the store refusing new
//! phones. Adding a phone needs a durable write first (a phone that would vanish at a restart is not added). Removing
//! fails toward revoking (lane E): the phone leaves memory and the node's list at once, and a failed save is reported
//! after. The list's gen (service.clients needs a larger one each time) is kept in "phones.gen" and never below the
//! current time in milliseconds, so a moved-aside phones.json can never send a gen below one the node saw.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{PhoneRow, PhoneTrustLevel};
use goat2_mesh::pen::{PenChannel, Registration};
use tokio::sync::{broadcast, watch};

mod admission;
mod connection;
mod invite;
mod pairing;
mod sign_key;
mod store;
mod types;

pub use connection::PhoneConnectionGuard;
pub use types::{
    AccountAdmitError, AnswerError, Decision, InviteEnd, InviteError, ListChange,
    MAX_INVITE_PAIRING_STARTS, MAX_PENDING_PAIRINGS, NodeInfo, PAIRING_REPLACE_COOLDOWN_MS,
    PairingEvent, PairingView, PendingSignKeyBind, RemoveError, SignKeyBindError,
    StartPairingError, StoredPhone, StoredTrustLevel, default_owner_scopes, may_operate,
};

use connection::LastSeenPersist;
use pairing::PairingState;
use store::write_atomic;
#[cfg(any(test, feature = "test-support"))]
use types::rfc3339_ms;
use types::{Store, now_ms, rows};
#[cfg(test)]
use {
    goat2_contracts::{PhoneInvite, PhoneInviteEndReason, PhonePairingOutcome},
    invite::LiveInvite,
    std::path::Path,
    store::moved_aside_in,
    types::{INVITE_ENDS_KEPT, INVITE_LIFETIME_MS, PhonesFile, qr_direct_setting},
};

/// This machine's phones: the store, the feed the local UI subscribes to, and the current Pen registration.
pub struct Phones {
    store: Store,
    list: Mutex<Vec<StoredPhone>>,
    /// Active phone router WebSocket connection count per phone id (always locked after `list`).
    connected: Mutex<BTreeMap<String, usize>>,
    last_gen: Mutex<u64>,
    feed: watch::Sender<Vec<PhoneRow>>,
    /// Incremented whenever the listed `(id, noise_pub)` set changes (removal or replacement),
    /// so open phone streams immediately notice revocation without waking on connect/disconnect.
    list_rev: watch::Sender<u64>,
    registration: Mutex<Option<Arc<Registration>>>,
    /// One list change (memory, node, disk) at a time.
    change: tokio::sync::Mutex<()>,
    node: Mutex<Option<NodeInfo>>,
    pairing: Mutex<PairingState>,
    events: broadcast::Sender<PairingEvent>,
    /// A list send the node did not take: resent until it does (one retry task at a time).
    resending: std::sync::atomic::AtomicBool,
    /// A list the node did not take asks the Pen service for a new registration (a broken one stays broken; a new
    /// one starts with no clients and gets the list in attach): review of 9942f1b53cc, finding 1b.
    rejoin: tokio::sync::Notify,
    /// GOAT2_PHONE_QR_DIRECT: pairing QRs carry this machine's private and Tailscale addresses (Pen v1.7 "Pairing QR"
    /// version 2), so a phone pairs without a relay. On by default since TestFlight 29938981 (built from goat2
    /// 8112ebb6711c, which dials QR addresses) shipped; 0, false or off turns it off for phones older than that build,
    /// which refuse a version 2 QR as an unknown version.
    qr_direct: std::sync::atomic::AtomicBool,
    /// The list in memory is this machine's own list of phones: read from phones.json, saved since, or a first start
    /// with no list. Only such a list is vouched for at the node (service.clients.vouch, Pen v1.8), which then tells a
    /// phone the list does not name that it is no longer listed (GOAT 1 #3472/#3473). An unreadable or moved-aside
    /// phones.json is not (the phones it named were never removed), until this host saves a list itself.
    own_list: std::sync::atomic::AtomicBool,
    /// Told after every change of the list ([Self::on_list_change]).
    list_change: std::sync::OnceLock<ListChange>,
    /// Guards mesh/phones.room-revocations.json (phones_room_revocations.rs).
    room_revocations: Mutex<()>,
    /// Revocations the journal file could not hold, retried like the journal until Pen takes them.
    room_unjournaled: Mutex<room_revocations::RoomRevocations>,
    /// One journal replay to Pen at a time.
    room_flush: tokio::sync::Mutex<()>,
    /// A background replay task is running.
    room_rotating: std::sync::atomic::AtomicBool,
    /// Pending LocalUiOnly Desktop confirmations for first-time approval signPub pinning on
    /// already-paired phones (eliminating silent TOFU first-bind race).
    sign_key_binds: Mutex<BTreeMap<String, PendingSignKeyBind>>,
    /// Generation counter bumped whenever `sign_key_binds` changes so `host_status` pushes live updates.
    sign_key_binds_watch: watch::Sender<u64>,
    /// The check with six digits. None on a host that does not serve it.
    machine_checks: std::sync::OnceLock<crate::machine_check::MachineChecks>,
    /// Removed phones the offline trust store took neither in its journal nor its database; retried
    /// with every later removal (offline_trust/tombstone.rs).
    offline_unrevoked: Mutex<Vec<String>>,
    /// Throttled persistence for `lastSeenAt` updates from `connect`/`disconnect`.
    last_seen_persist: Mutex<LastSeenPersist>,
    last_seen_wake: tokio::sync::Notify,
    #[cfg(test)]
    last_seen_flushed: tokio::sync::Notify,
}

impl Phones {
    /// Whether pairing QRs carry this machine's direct addresses (GOAT2_PHONE_QR_DIRECT).
    pub fn qr_direct(&self) -> bool {
        self.qr_direct.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Turns direct addresses in pairing QRs on or off (the host's own setting and tests; the env sets the default).
    pub fn set_qr_direct(&self, on: bool) {
        self.qr_direct
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// The phone list as the local UI sees it (subscribe_phones), now and on every change.
    pub fn subscribe(&self) -> watch::Receiver<Vec<PhoneRow>> {
        self.feed.subscribe()
    }

    /// Fires whenever the listed `(id, noise_pub)` set changes (removal or replacement), so open
    /// phone router streams can terminate immediately when their phone is revoked.
    pub fn watch_membership(&self) -> watch::Receiver<u64> {
        self.list_rev.subscribe()
    }

    pub fn rows(&self) -> Vec<PhoneRow> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        let connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
        rows(&list, &connected)
    }

    /// Installs the one listener for changes of the list, and calls it once with the list as it is now. It runs before
    /// the change is reported as done, so a removed phone's secrets are blocked by then.
    pub fn on_list_change(&self, listener: ListChange) {
        if self.list_change.set(listener).is_ok() {
            self.tell_list_change();
        }
    }

    pub(super) fn tell_list_change(&self) {
        let Some(listener) = self.list_change.get() else {
            return;
        };
        if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
            return listener(None);
        }
        let ids = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            list.iter().map(|phone| phone.id.clone()).collect()
        };
        listener(Some(&ids));
    }

    pub(super) fn list_changed(&self) {
        self.list_rev.send_modify(|n| *n = n.wrapping_add(1));
        self.tell_list_change();
    }

    /// Returns the live trust level and host-authoritative scopes for `(id, noise_pub)`, or `None`
    /// if the device is not currently listed (unpaired or revoked).
    pub fn session_grant(
        &self,
        id: &str,
        noise_pub: &str,
    ) -> Option<(PhoneTrustLevel, Vec<String>)> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .and_then(|p| Some((p.trust_level.known()?, p.scopes.clone())))
    }

    /// Tests: insert a paired phone directly in memory without a Pen pairing handshake.
    #[cfg(any(test, feature = "test-support"))]
    pub fn add_phone_for_test(&self, id: &str, noise_pub: &str) {
        self.add_phone_with_grant_for_test(
            id,
            noise_pub,
            PhoneTrustLevel::Owner,
            default_owner_scopes(),
        );
    }

    /// Tests: insert a paired phone with an explicit trust level and scope list.
    #[cfg(any(test, feature = "test-support"))]
    pub fn add_phone_with_grant_for_test(
        &self,
        id: &str,
        noise_pub: &str,
        trust_level: PhoneTrustLevel,
        scopes: Vec<String>,
    ) {
        let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.retain(|p| p.id != id);
        list.push(StoredPhone {
            id: id.to_owned(),
            noise_pub: noise_pub.to_owned(),
            sign_pub: None,
            name: "Test Phone".to_owned(),
            platform: "ios".to_owned(),
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: trust_level.into(),
            scopes,
            newer_fields: serde_json::Map::new(),
        });
        drop(list);
        self.list_changed();
        self.feed.send_replace(self.rows());
    }

    /// remove_phones: the listed phones leave memory and the node's list at once (its sessions close), then the list
    /// is saved; ids not listed are ignored. Fails toward revoking: a node that did not take the list is reported
    /// (and the list is sent again until it does), then a save failure.
    pub async fn remove(self: &Arc<Self>, ids: &[String]) -> Result<(), RemoveError> {
        let _change = self.change.lock().await;
        let removed_at = now_ms();
        let (revoked, removed_ids): (room_revocations::RoomRevocations, Vec<String>) = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let listed = || list.iter().filter(|p| ids.contains(&p.id));
            (
                listed()
                    .map(|p| (p.noise_pub.clone(), removed_at))
                    .collect(),
                listed().map(|p| p.id.clone()).collect(),
            )
        };
        // Journal first (phones_room_revocations.rs): a crash after the list changed never loses the
        // mesh-wide account room key rotation. A journal that cannot be written does not hold the
        // removal back: the revocations are retried from memory and the removal reports NotSaved.
        let journaled = revoked.is_empty()
            || {
                let res = self.journal_room_revocations(&revoked);
                if let Err(e) = &res {
                    tracing::warn!(%e, "removed phones could not be journaled for the account room key rotation");
                }
                res.is_ok()
            };
        // The offline trust store refuses the removed phones from here on (offline_trust/tombstone.rs):
        // their queued envelopes and uplink keys are wiped before the list changes.
        let tombstoned = self.tombstone_offline_trust_with_retry(removed_ids, removed_at);
        let removed = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let before = list.len();
            list.retain(|p| !ids.contains(&p.id));
            before != list.len()
        };
        if removed {
            let mut binds = self
                .sign_key_binds
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let before_binds = binds.len();
            binds.retain(|_, b| !ids.contains(&b.phone_id));
            let changed_binds = binds.len() != before_binds;
            drop(binds);
            if changed_binds {
                self.notify_sign_key_binds_changed();
            }
            self.flush_room_revocations_later();
        }
        if !removed {
            // nothing left to drop here; still say so while the node has not taken the last list
            // or an earlier removal's offline revocation has not landed
            if !tombstoned {
                return Err(RemoveError::NotSaved);
            }
            return if self.resending.load(std::sync::atomic::Ordering::SeqCst) {
                Err(RemoveError::NotRevokedAtNode)
            } else {
                Ok(())
            };
        }
        self.list_changed();
        self.feed.send_replace(self.rows());
        let at_node = self.send().await;
        let saved = self.save().map_err(|e| {
            tracing::warn!(%e, "removed phones could not be saved; they stay removed until a restart reads the old list");
        });
        if !at_node {
            self.resend_later();
            return Err(RemoveError::NotRevokedAtNode);
        }
        if !journaled || !tombstoned {
            return Err(RemoveError::NotSaved);
        }
        saved.map_err(|()| RemoveError::NotSaved)
    }

    /// When a listed phone was paired here (RFC 3339): Pen refuses it the account room key only for
    /// a mesh-wide revocation at or after this time, so a removed phone that was paired again is served.
    pub fn paired_at(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .map(|p| p.paired_at.clone())
    }

    /// Pinned Ed25519 approval signing key for a listed phone, if bound.
    pub fn sign_pub_for(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .and_then(|p| p.sign_pub.clone())
    }

    /// The name of a phone that is still listed.
    pub fn name_for(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .map(|p| p.name.clone())
    }

    /// Lets phones check this machine with six digits. False: that was set already.
    pub fn serve_machine_checks(&self, checks: crate::machine_check::MachineChecks) -> bool {
        self.machine_checks.set(checks).is_ok()
    }

    pub fn machine_checks(&self) -> Option<&crate::machine_check::MachineChecks> {
        self.machine_checks.get()
    }

    /// Current phone-list generation counter (used to bind pending sign-key confirmations).
    pub fn current_pairing_gen(&self) -> u64 {
        *self.last_gen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether this host lists the phone now with a trust level it knows (slice 4 checks every phone
    /// delivery against it); a row from a newer host's trust level is listed but never admitted.
    pub fn lists(&self, id: &str, noise_pub: &str) -> bool {
        self.list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|p| p.id == id && p.noise_pub == noise_pub && p.trust_level.known().is_some())
    }
}

#[path = "phones_relays.rs"]
mod relays;
pub use relays::{allowed_relays, select_with_health};

#[path = "phones_room_revocations.rs"]
mod room_revocations;

#[cfg(test)]
#[path = "phones_tests.rs"]
mod tests;
