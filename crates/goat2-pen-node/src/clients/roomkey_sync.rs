//! The account room key's exchanges and ops (`account_room_key.go:514-1017`): the account scope every change is fenced
//! by, the member-to-member exchange over a member-only session (stream `account-room-key`, both ends), the key a
//! listed owner phone gets (op `account.room.key`), the rotation after a phone removal (op `account.room.rotate`) and
//! the fresh key after a member revocation.
//!
//! A phone gets the key only while it is not revoked mesh-wide at or after its pairing and, on a multi-member mesh,
//! right after this node exchanged state with every other non-revoked member in the same request: an exchange counts
//! only when it started after the issuance began (a sequence, never the clock). A change commits only under the
//! account binding, sign-in generation and sign-in it began with, so nothing finishing after a sign-out, deletion or
//! mesh change brings a key back.
//!
//! Owner: lane P2-H (phones and browsers).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::Link as _;
use goat2_pen_proto::control::answers::{AccountRoomKeyResult, AccountRoomRotateResult};
use goat2_pen_proto::identity::{decode_key_32, encode_b64url};
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::noise::SessionPayload;
use goat2_pen_proto::wire::close_code;

use super::Clients;
use super::roomkey::{
    BookState, MAX_REVOKE_PER_CALL, NONE_TYPE, REPLY_TYPE, ROOM_KEY_MAX_FRAME, ROOM_KEY_STREAM,
    RoomState, SYNC_TYPE, Wire, merge, random_key, revoked_members_of,
};
use crate::sessions::{Secure, Target};

/// One exchange's bound (`roomKeyPeerSyncTimeout`).
pub const PEER_SYNC_TIMEOUT: Duration = Duration::from_secs(3);

/// The errors Go answers with.
pub const ERR_PHONE_REVOKED: &str = "phone_revoked";
pub const ERR_SYNC_REQUIRED: &str = "revocation_sync_required";
pub const ERR_UNREADABLE: &str =
    "this machine's account room state is unreadable; sign out and in again";
pub const ERR_SCOPE_CHANGED: &str = "this machine's account or mesh changed; try again";

/// The signed-in account binding an operation started under (`roomKeyScope`).
#[derive(Debug, Clone)]
pub struct Scope {
    pub account_id: String,
    pub mesh_id: String,
    pub generation: u64,
    pub view: Arc<View>,
}

fn session_payload() -> SessionPayload {
    SessionPayload {
        v: 1,
        stream: ROOM_KEY_STREAM.into(),
        port: None,
        invite: None,
        name: None,
        refusal: None,
        assertion: None,
        temp_web_grant: None,
        pq: None,
        rekey: None,
    }
}

/// `parsePairedAtMs`: an RFC 3339 time in ms, 0 when it does not parse.
pub fn paired_at_ms(s: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(s.trim()).map_or(0, |t| t.timestamp_millis())
}

/// The book's key when it belongs to `sc`.
fn cur_in<'a>(st: &'a BookState, sc: &Scope) -> Option<&'a RoomState> {
    st.cur
        .as_ref()
        .filter(|c| c.matches(&sc.account_id, &sc.mesh_id))
}

async fn recv_frame(sec: &Secure) -> Option<Wire> {
    let raw = zeroize::Zeroizing::new(sec.recv().await.ok()?);
    if raw.is_empty() || raw.len() > ROOM_KEY_MAX_FRAME {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

impl Clients {
    /// `roomKeyScopeLocked`; the caller holds the account lock.
    fn scope_locked(&self) -> Result<Scope, String> {
        if self.account.deleting() {
            return Err("account deletion is in progress".into());
        }
        let v = self.core.view();
        let bound = self
            .account
            .bound(&v)
            .ok_or("mesh is not bound to an account")?;
        let sign = self.account.sign_in();
        if !sign.signed_in {
            return Err("not signed in".into());
        }
        let mut account_id = bound.bound_account_id.trim().to_owned();
        if account_id.is_empty() {
            account_id = sign.account_id.trim().to_owned();
        }
        if account_id.is_empty() || v.mesh_id.is_empty() {
            return Err("account or mesh id unavailable".into());
        }
        Ok(Scope {
            account_id,
            mesh_id: v.mesh_id.clone(),
            generation: sign.generation,
            view: v,
        })
    }

    /// `roomKeyScope`.
    pub fn room_scope(&self) -> Result<Scope, String> {
        let _g = self.account.lock();
        self.scope_locked()
    }

    /// `commitRoomKey`: applies `change` to the book under the account lock, only within `sc`.
    fn commit_room(
        &self,
        sc: &Scope,
        change: impl FnOnce(&BookState, &View) -> Result<Option<RoomState>, String>,
    ) -> Result<(), String> {
        let _g = self.account.lock();
        let now = self.scope_locked()?;
        if now.generation != sc.generation
            || now.account_id != sc.account_id
            || now.mesh_id != sc.mesh_id
        {
            return Err(ERR_SCOPE_CHANGED.into());
        }
        let mut st = self.room.lock();
        if st.broken {
            return Err(ERR_UNREADABLE.into());
        }
        match change(&st, &now.view)? {
            Some(next) => self.room.swap(&mut st, next),
            None => Ok(()),
        }
    }

    /// `ensureRoomKeyMemberRevocations`: a fresh key when the mesh revoked a member the current key predates.
    fn ensure_member_revocations(&self, sc: &Scope) -> Result<(), String> {
        let me = self.core.keys().node_id.clone();
        let now = self.core.now_ms();
        self.commit_room(sc, |st, v| {
            let Some(cur) = cur_in(st, sc) else {
                return Ok(None);
            };
            let revoked = revoked_members_of(v);
            if revoked.is_subset(&cur.revoked_members) {
                return Ok(None);
            }
            let mut next = cur.clone();
            next.revoked_members.extend(revoked);
            next.epoch += 1;
            next.updated_at = now;
            next.created_by = me;
            next.key =
                random_key().map_err(|e| format!("rotate room key for member revocation: {e}"))?;
            Ok(Some(next))
        })
    }

    /// `roomKeyMemberRevoked`: after the view revoked a member.
    pub async fn room_member_revoked(self: &Arc<Self>) {
        let Ok(sc) = self.room_scope() else {
            return;
        };
        if let Err(e) = self.ensure_member_revocations(&sc) {
            self.core.log(&format!("account room key: {e}"));
            return;
        }
        let _ = tokio::time::timeout(2 * PEER_SYNC_TIMEOUT, self.sync_room_peers(&sc)).await;
    }

    /// `syncRoomKeyPeers`: exchanges with every other member at once, and once more when the first round changed
    /// this node's key on a mesh of more than two; whether every other member answered.
    pub async fn sync_room_peers(self: &Arc<Self>, sc: &Scope) -> bool {
        let v = self.core.view();
        let me = self.core.keys().node_id.clone();
        let peers: Vec<Member> = {
            let st = self.room.lock();
            v.sorted_members()
                .into_iter()
                .filter(|m| m.node_id != me && !st.member_revoked(&v, m))
                .collect()
        };
        if peers.is_empty() {
            return true;
        }
        let round =
            || futures_util::future::join_all(peers.iter().map(|p| self.sync_room_with(sc, p)));
        let before = self.room.epoch();
        let mut all = round().await.into_iter().all(|ok| ok);
        if peers.len() > 1 && self.room.epoch() != before {
            all = round().await.into_iter().all(|ok| ok) && all;
        }
        all
    }

    /// `roomKeyFrameFor`: the frame for `peer`, snapshotted in the same hold that checks `peer` is not revoked; with
    /// whether it carries a key.
    fn frame_for(
        &self,
        t: &str,
        sc: &Scope,
        peer: &Member,
    ) -> Option<(zeroize::Zeroizing<Vec<u8>>, bool)> {
        let st = self.room.lock();
        if st.member_revoked(&self.core.view(), peer) {
            return None;
        }
        match st
            .cur
            .as_ref()
            .filter(|c| !st.broken && c.matches(&sc.account_id, &sc.mesh_id))
        {
            Some(c) => Some((c.to_wire(t).frame(), true)),
            None => Some((Wire::bare(t, &sc.account_id, &sc.mesh_id).frame(), false)),
        }
    }

    /// `mergeRemoteRoomKey`: a peer's frame into the book, the peer checked against both revocation sources in the
    /// hold that installs the merge.
    fn merge_remote(&self, sc: &Scope, w: &Wire, from: &Member) -> Result<(), String> {
        if w.account_id != sc.account_id || w.mesh_id != sc.mesh_id {
            return Err("room key record for another account or mesh".into());
        }
        let Some(remote) = w.parse(true)? else {
            return Ok(());
        };
        let (me, now) = (self.core.keys().node_id.clone(), self.core.now_ms());
        self.commit_room(sc, |st, v| {
            if st.member_revoked(v, from) {
                return Err("room key peer is revoked".into());
            }
            merge(cur_in(st, sc), &remote, &me, now)
        })
    }

    /// `syncRoomKeyWithPeer`: one exchange this node starts, numbered before the dial.
    async fn sync_room_with(self: &Arc<Self>, sc: &Scope, peer: &Member) -> bool {
        let seq = self.room.begin_exchange();
        let (Ok(noise), Some(sessions)) = (decode_key_32(&peer.noise_pub), self.sessions.clone())
        else {
            return false;
        };
        let exchange = async {
            let target = Target {
                node_id: peer.node_id.clone(),
                noise_pub: noise,
            };
            let paths = self.paths.paths(&self.core, peer);
            let opened = sessions
                .open_member(
                    &self.core,
                    &target,
                    session_payload(),
                    &paths,
                    &Cancel::new(),
                )
                .await
                .ok()?;
            let sec = opened.session;
            let result = async {
                let (frame, _) = self.frame_for(SYNC_TYPE, sc, peer)?;
                sec.send(&frame).await.ok()?;
                let rep = recv_frame(&sec).await?;
                match rep.t.as_str() {
                    NONE_TYPE => Some(()),
                    REPLY_TYPE => self.merge_remote(sc, &rep, peer).ok(),
                    _ => None,
                }
            }
            .await;
            sec.close(close_code::NORMAL).await;
            result
        };
        if tokio::time::timeout(PEER_SYNC_TIMEOUT, exchange)
            .await
            .ok()
            .flatten()
            .is_none()
        {
            return false;
        }
        self.room.mark_synced(&peer.node_id, seq, sc.generation);
        true
    }

    /// `serveAccountRoomKey`: answers a member's exchange (only current, non-revoked members get here).
    pub(crate) async fn serve_room_key(self: Arc<Self>, sec: Arc<Secure>) {
        self.answer_room_key(&sec).await;
        sec.close(close_code::NORMAL).await;
    }

    async fn answer_room_key(&self, sec: &Secure) {
        let Ok(Some(req)) = tokio::time::timeout(PEER_SYNC_TIMEOUT, recv_frame(sec)).await else {
            return;
        };
        if req.t != SYNC_TYPE {
            return;
        }
        let none = || Wire::bare(NONE_TYPE, "", "").frame();
        let sc = match self.room_scope() {
            Ok(sc) if req.account_id == sc.account_id && req.mesh_id == sc.mesh_id => sc,
            _ => {
                let _ = sec.send(&none()).await;
                return;
            }
        };
        if self.room.lock().broken {
            // It can hand out nothing; the peer's own tombstones keep it safe.
            let _ = sec.send(&none()).await;
            return;
        }
        let Some(peer) = sc.view.member_by_noise(&sec.remote_b64()).cloned() else {
            return;
        };
        if self.ensure_member_revocations(&sc).is_err()
            || self.merge_remote(&sc, &req, &peer).is_err()
        {
            return;
        }
        // The peer is not marked synced here: only exchanges this node starts count for its own issuances.
        match self.frame_for(REPLY_TYPE, &sc, &peer) {
            Some((frame, true)) => {
                let _ = sec.send(&frame).await;
            }
            Some((_, false)) => {
                let _ = sec.send(&none()).await;
            }
            None => {}
        }
    }

    /// `AccountRoomKeyForPhone` (op `account.room.key`): the mesh's key for a listed owner phone the host checked.
    pub async fn room_key_for_phone(
        self: &Arc<Self>,
        caller: &str,
        paired_at: &str,
    ) -> Result<AccountRoomKeyResult, String> {
        let caller = caller.trim();
        if decode_key_32(caller).is_err() {
            return Err("caller phone key required".into());
        }
        let paired = paired_at_ms(paired_at);
        let sc = self.room_scope()?;
        if self.room.lock().broken {
            return Err(ERR_UNREADABLE.into());
        }
        self.ensure_member_revocations(&sc)?;
        let multi = sc.view.members.len() > 1;
        let has = || {
            self.room
                .lock()
                .cur
                .as_ref()
                .is_some_and(|c| c.matches(&sc.account_id, &sc.mesh_id))
        };
        // No cached freshness: every issuance exchanges with every member first.
        let mut since = self.room.boundary();
        if multi {
            self.sync_room_peers(&sc).await;
        }
        if !has() {
            let mut minted = false;
            let (me, now) = (self.core.keys().node_id.clone(), self.core.now_ms());
            self.commit_room(&sc, |st, v| {
                if cur_in(st, &sc).is_some() {
                    return Ok(None);
                }
                minted = true;
                Ok(Some(RoomState {
                    account_id: sc.account_id.clone(),
                    mesh_id: sc.mesh_id.clone(),
                    epoch: 1,
                    updated_at: now,
                    created_by: me,
                    revoked_phones: BTreeMap::new(),
                    revoked_members: revoked_members_of(v),
                    key: random_key()?,
                }))
            })?;
            if minted && multi {
                since = self.room.boundary();
                self.sync_room_peers(&sc).await;
            }
        }
        let st = self.room.lock();
        if multi
            && !st.all_synced_after(
                &self.core.view(),
                &self.core.keys().node_id,
                since,
                sc.generation,
            )
        {
            return Err(ERR_SYNC_REQUIRED.into());
        }
        let Some(cur) = st
            .cur
            .as_ref()
            .filter(|c| c.matches(&sc.account_id, &sc.mesh_id))
        else {
            return Err(ERR_SCOPE_CHANGED.into());
        };
        if st.phone_revoked(caller, paired) {
            return Err(ERR_PHONE_REVOKED.into());
        }
        Ok(AccountRoomKeyResult {
            account_id: sc.account_id.clone(),
            mesh_id: sc.mesh_id.clone(),
            epoch: cur.epoch,
            room_key: encode_b64url(&*cur.key).into(),
            relay_url: self
                .core
                .config()
                .relay_list()
                .into_iter()
                .next()
                .unwrap_or_default(),
        })
    }

    /// `RotateAccountRoomKey` (op `account.room.rotate`): records the removed phones (a missing or future time is now)
    /// and mints the next epoch, then pushes it to the other members. A node with no account room reports
    /// `rotated: false`.
    pub async fn rotate_room_key(
        self: &Arc<Self>,
        revoke: Option<&BTreeMap<String, i64>>,
    ) -> Result<AccountRoomRotateResult, String> {
        let revoke = revoke.cloned().unwrap_or_default();
        if revoke.len() > MAX_REVOKE_PER_CALL {
            return Err("too many phone keys to revoke at once".into());
        }
        let now = self.core.now_ms();
        let mut pubs = BTreeMap::new();
        for (raw, at) in &revoke {
            let k = raw.trim();
            if decode_key_32(k).is_err() {
                return Err("invalid phone key to revoke".into());
            }
            let at = if *at <= 0 || *at > now + 60_000 {
                now
            } else {
                *at
            };
            pubs.insert(k.to_owned(), at);
        }
        for _ in 0..3 {
            let Ok(sc) = self.room_scope() else {
                return Ok(AccountRoomRotateResult {
                    rotated: false,
                    epoch: 0,
                });
            };
            match self.rotate_in(&sc, &pubs) {
                Err(e) if e == ERR_SCOPE_CHANGED => continue,
                Err(e) => return Err(e),
                Ok(epoch) => {
                    self.sync_room_peers(&sc).await;
                    return Ok(AccountRoomRotateResult {
                        rotated: true,
                        epoch,
                    });
                }
            }
        }
        Err(ERR_SCOPE_CHANGED.into())
    }

    fn rotate_in(&self, sc: &Scope, pubs: &BTreeMap<String, i64>) -> Result<u64, String> {
        let mut epoch = 0;
        let (me, now) = (self.core.keys().node_id.clone(), self.core.now_ms());
        self.commit_room(sc, |st, v| {
            let mut next = match cur_in(st, sc) {
                Some(c) => {
                    let mut n = c.clone();
                    n.epoch = c.epoch + 1;
                    n.revoked_members.extend(revoked_members_of(v));
                    n
                }
                None => RoomState {
                    account_id: sc.account_id.clone(),
                    mesh_id: sc.mesh_id.clone(),
                    epoch: 1,
                    updated_at: 0,
                    created_by: String::new(),
                    revoked_phones: BTreeMap::new(),
                    revoked_members: revoked_members_of(v),
                    key: random_key()?,
                },
            };
            for (k, at) in pubs {
                let e = next.revoked_phones.entry(k.clone()).or_insert(*at);
                *e = (*e).max(*at);
            }
            next.updated_at = now;
            next.created_by = me;
            next.key = random_key()?;
            epoch = next.epoch;
            Ok(Some(next))
        })?;
        Ok(epoch)
    }
}
