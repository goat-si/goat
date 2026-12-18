//! The account room key (`account_room_key.go`): the 32-byte key phones use for `pen-account-room-v1`, which every
//! signed-in member of a bound mesh holds at the same (epoch, key, revoked phones, revoked members). This file is the
//! state, its wire record (the 0600 `account-room-state.json` and the member-to-member frame), Go's merge rule and the
//! book; the exchanges and the ops are in `roomkey_sync.rs`.
//!
//! A key that does not cover every known revocation never wins a merge: when neither side covers the union, or the
//! covering side has the lower epoch, a fresh key is minted at the higher epoch plus one. Revocations are never pruned.
//! An unreadable state file leaves the book broken: nothing is minted, merged or served until sign-out, deletion or a
//! mesh change clears it.
//!
//! Owner: lane P2-H (phones and browsers). Ports `roomKeyState`, `roomKeyWire`, `roomKeyBook` and `mergeRoomKeyState`
//! (`pen/internal/daemon/account_room_key.go:24-512`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::identity::{decode_b64url, decode_key_32, encode_b64url, fill_random};
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::Home;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize as _, Zeroizing};

/// The stream, files and bounds (`accountRoomKeyStream` and the constants beside it).
pub const ROOM_KEY_STREAM: &str = "account-room-key";
pub const ROOM_STATE_FILE: &str = "account-room-state.json";
pub const LEGACY_ROOM_KEY_FILE: &str = "account-room-key.json";
pub const ROOM_KEY_MAX_FRAME: usize = 768 << 10;
pub const MAX_REVOKE_PER_CALL: usize = 64;
pub const MAX_ID_LEN: usize = 128;
pub const MAX_REVOKED_PHONES: usize = 4096;
pub const MAX_REVOKED_MEMBERS: usize = 4096;
pub const SYNC_TYPE: &str = "room-key-sync";
pub const REPLY_TYPE: &str = "room-key-reply";
pub const NONE_TYPE: &str = "room-key-none";

/// One replicated key generation (`roomKeyState`).
#[derive(Clone, PartialEq, Eq)]
pub struct RoomState {
    pub account_id: String,
    pub mesh_id: String,
    pub epoch: u64,
    pub updated_at: i64,
    pub created_by: String,
    /// Phone Noise key -> the latest time (ms) it was revoked anywhere.
    pub revoked_phones: BTreeMap<String, i64>,
    /// Revoked member sign keys.
    pub revoked_members: BTreeSet<String>,
    pub key: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for RoomState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomState")
            .field("epoch", &self.epoch)
            .field("created_by", &self.created_by)
            .finish_non_exhaustive()
    }
}

impl RoomState {
    /// `matches`: a valid state of (`account_id`, `mesh_id`).
    pub fn matches(&self, account_id: &str, mesh_id: &str) -> bool {
        self.epoch > 0
            && !self.account_id.is_empty()
            && !self.mesh_id.is_empty()
            && self.account_id == account_id
            && self.mesh_id == mesh_id
    }

    /// The record with type `t` (`toWire`).
    pub fn to_wire(&self, t: &str) -> Wire {
        Wire {
            t: t.to_owned(),
            account_id: self.account_id.clone(),
            mesh_id: self.mesh_id.clone(),
            epoch: self.epoch,
            updated_at: self.updated_at,
            created_by: self.created_by.clone(),
            revoked_phones: self.revoked_phones.clone(),
            revoked_members: self
                .revoked_members
                .iter()
                .map(|k| (k.clone(), true))
                .collect(),
            key: encode_b64url(&*self.key),
        }
    }
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}
fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

fn go_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// The record (`roomKeyWire`): the state file and the sync frame. Members in Go's order, each omitted as Go omits it.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wire {
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "go_null"
    )]
    pub t: String,
    #[serde(default, deserialize_with = "go_null")]
    pub account_id: String,
    #[serde(default, deserialize_with = "go_null")]
    pub mesh_id: String,
    #[serde(
        default,
        skip_serializing_if = "is_zero_u64",
        deserialize_with = "go_null"
    )]
    pub epoch: u64,
    #[serde(
        default,
        skip_serializing_if = "is_zero_i64",
        deserialize_with = "go_null"
    )]
    pub updated_at: i64,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "go_null"
    )]
    pub created_by: String,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "go_null"
    )]
    pub revoked_phones: BTreeMap<String, i64>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "go_null"
    )]
    pub revoked_members: BTreeMap<String, bool>,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "go_null"
    )]
    pub key: String,
}

impl Drop for Wire {
    /// The record's key is wiped with it.
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl std::fmt::Debug for Wire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire")
            .field("t", &self.t)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl Wire {
    /// The empty record of type `t` for (`account_id`, `mesh_id`).
    pub fn bare(t: &str, account_id: &str, mesh_id: &str) -> Self {
        let mut w = Wire::default();
        w.t = t.to_owned();
        w.account_id = account_id.to_owned();
        w.mesh_id = mesh_id.to_owned();
        w
    }

    /// The frame (Go's `json.Marshal`; it carries the key, so it is wiped when dropped).
    pub fn frame(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(serde_json::to_vec(self).unwrap_or_default())
    }

    /// The state file's value (`json.MarshalIndent` of the record without `t`).
    fn file_value(&self) -> Value {
        let mut m: Vec<(String, Value)> = vec![
            ("accountId".into(), Value::str(&self.account_id)),
            ("meshId".into(), Value::str(&self.mesh_id)),
        ];
        if self.epoch != 0 {
            m.push(("epoch".into(), Value::int(self.epoch)));
        }
        if self.updated_at != 0 {
            m.push(("updatedAt".into(), Value::int(self.updated_at)));
        }
        if !self.created_by.is_empty() {
            m.push(("createdBy".into(), Value::str(&self.created_by)));
        }
        if !self.revoked_phones.is_empty() {
            let p = self
                .revoked_phones
                .iter()
                .map(|(k, v)| (k.clone(), Value::int(v)))
                .collect();
            m.push(("revokedPhones".into(), Value::Object(p)));
        }
        if !self.revoked_members.is_empty() {
            let p = self
                .revoked_members
                .iter()
                .map(|(k, v)| (k.clone(), Value::Bool(*v)))
                .collect();
            m.push(("revokedMembers".into(), Value::Object(p)));
        }
        if !self.key.is_empty() {
            m.push(("key".into(), Value::str(&self.key)));
        }
        Value::Object(m)
    }

    /// `parse`: a valid record's state, `Ok(None)` for a record with no key. `bounded` applies the revocation bounds
    /// (to what a peer sends, never to this node's own file).
    pub fn parse(&self, bounded: bool) -> Result<Option<RoomState>, &'static str> {
        if self.key.is_empty() {
            return Ok(None);
        }
        if self.epoch == 0
            || self.account_id.is_empty()
            || self.mesh_id.is_empty()
            || self.account_id.len() > MAX_ID_LEN
            || self.mesh_id.len() > MAX_ID_LEN
            || self.created_by.len() > MAX_ID_LEN
        {
            return Err("invalid room key record");
        }
        if bounded
            && (self.revoked_phones.len() > MAX_REVOKED_PHONES
                || self.revoked_members.len() > MAX_REVOKED_MEMBERS)
        {
            return Err("room key record past the revocation bounds");
        }
        if self
            .revoked_phones
            .keys()
            .any(|k| decode_key_32(k).is_err())
        {
            return Err("invalid revoked phone key");
        }
        if self
            .revoked_members
            .iter()
            .any(|(k, on)| !on || k.is_empty() || k.len() > MAX_ID_LEN)
        {
            return Err("invalid revoked member key");
        }
        let raw = Zeroizing::new(decode_b64url(&self.key).map_err(|_| "invalid room key")?);
        let key: [u8; 32] = raw.as_slice().try_into().map_err(|_| "invalid room key")?;
        Ok(Some(RoomState {
            account_id: self.account_id.clone(),
            mesh_id: self.mesh_id.clone(),
            epoch: self.epoch,
            updated_at: self.updated_at,
            created_by: self.created_by.clone(),
            revoked_phones: self.revoked_phones.clone(),
            revoked_members: self.revoked_members.keys().cloned().collect(),
            key: Zeroizing::new(key),
        }))
    }
}

/// A fresh random key (`randomRoomKey`).
pub fn random_key() -> Result<Zeroizing<[u8; 32]>, String> {
    let mut k = Zeroizing::new([0u8; 32]);
    fill_random(k.as_mut()).map_err(|e| e.to_string())?;
    Ok(k)
}

/// `revokedMemberSet`.
pub fn revoked_members_of(v: &View) -> BTreeSet<String> {
    v.revoked.keys().cloned().collect()
}

fn union(a: &RoomState, b: &RoomState) -> (BTreeMap<String, i64>, BTreeSet<String>) {
    let mut phones = a.revoked_phones.clone();
    for (k, at) in &b.revoked_phones {
        let e = phones.entry(k.clone()).or_insert(*at);
        *e = (*e).max(*at);
    }
    let members = a
        .revoked_members
        .union(&b.revoked_members)
        .cloned()
        .collect();
    (phones, members)
}

/// `mergeRoomKeyState`: the state to keep and whether it changed (`local` None: a remote valid state is adopted).
pub fn merge(
    local: Option<&RoomState>,
    remote: &RoomState,
    self_node: &str,
    now_ms: i64,
) -> Result<Option<RoomState>, String> {
    if remote.epoch == 0 || remote.account_id.is_empty() || remote.mesh_id.is_empty() {
        return Ok(None);
    }
    let Some(local) = local.filter(|l| l.matches(&remote.account_id, &remote.mesh_id)) else {
        return Ok(Some(remote.clone()));
    };
    let (phones, members) = union(local, remote);
    let covers = |s: &RoomState| s.revoked_phones == phones && s.revoked_members == members;
    let (local_all, remote_all) = (covers(local), covers(remote));
    let adopt = |yes: bool| Ok(yes.then(|| remote.clone()));
    if local_all && remote_all {
        if remote.epoch != local.epoch {
            return adopt(remote.epoch > local.epoch);
        }
        if remote.created_by != local.created_by {
            return adopt(remote.created_by < local.created_by);
        }
        return adopt(remote.key.as_slice() < local.key.as_slice());
    }
    if remote_all && remote.epoch >= local.epoch {
        return adopt(true);
    }
    if local_all && local.epoch >= remote.epoch {
        return adopt(false);
    }
    Ok(Some(RoomState {
        account_id: local.account_id.clone(),
        mesh_id: local.mesh_id.clone(),
        epoch: local.epoch.max(remote.epoch) + 1,
        updated_at: now_ms,
        created_by: self_node.to_owned(),
        revoked_phones: phones,
        revoked_members: members,
        key: random_key()?,
    }))
}

/// The newest successful exchange with one member: the sequence it started with and its sign-in generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PeerSync {
    seq: u64,
    generation: u64,
}

/// What the book holds under its lock.
#[derive(Default)]
pub struct BookState {
    pub cur: Option<RoomState>,
    pub broken: bool,
    sync_seq: u64,
    peer_sync: HashMap<String, PeerSync>,
}

impl BookState {
    /// `memberRevokedLocked`: revoked in the view or in the replicated state.
    pub fn member_revoked(&self, v: &View, m: &Member) -> bool {
        v.revoked.contains_key(&m.sign_pub)
            || self
                .cur
                .as_ref()
                .is_some_and(|c| c.revoked_members.contains(&m.sign_pub))
    }

    /// `allPeersSyncedAfterLocked`: every other non-revoked member answered an exchange started after `since` under
    /// sign-in generation `generation`.
    pub fn all_synced_after(&self, v: &View, self_node: &str, since: u64, generation: u64) -> bool {
        v.members.values().all(|m| {
            m.node_id == self_node
                || self.member_revoked(v, m)
                || self
                    .peer_sync
                    .get(&m.node_id)
                    .is_some_and(|p| p.generation == generation && p.seq > since)
        })
    }

    /// `phoneRevokedLocked`: revoked anywhere at or after it was paired here.
    pub fn phone_revoked(&self, noise_pub: &str, paired_at_ms: i64) -> bool {
        self.cur
            .as_ref()
            .and_then(|c| c.revoked_phones.get(noise_pub))
            .is_some_and(|at| *at >= paired_at_ms)
    }
}

/// The book (`roomKeyBook`). Lock order: the account lock, then the book.
pub struct RoomBook {
    home: Option<Home>,
    st: Mutex<BookState>,
}

impl std::fmt::Debug for RoomBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomBook").finish_non_exhaustive()
    }
}

impl RoomBook {
    /// `loadRoomKeyBook`: the state file, or a legacy single-node key migrated as epoch 1 (`home` None: memory only).
    pub fn load(home: Option<Home>, self_node: &str, log: &dyn Fn(&str)) -> Self {
        let book = RoomBook {
            home: home.clone(),
            st: Mutex::new(BookState::default()),
        };
        let Some(h) = home else {
            return book;
        };
        let read = h
            .read_bytes(ROOM_STATE_FILE)
            .map_err(|e| e.to_string())
            .and_then(|b| {
                b.map(|b| {
                    let b = Zeroizing::new(b);
                    serde_json::from_slice::<Wire>(&b).map_err(|e| e.to_string())
                })
                .transpose()
            });
        match read {
            Ok(Some(w)) => match w.parse(false) {
                Ok(Some(cur)) => {
                    book.lock().cur = Some(cur);
                    let _ = h.remove(LEGACY_ROOM_KEY_FILE);
                    return book;
                }
                Ok(None) => return book.broken_by(log, "no key"),
                Err(e) => return book.broken_by(log, e),
            },
            Err(e) => return book.broken_by(log, &e),
            Ok(None) => {}
        }
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "camelCase", default)]
        struct Legacy {
            account_id: String,
            mesh_id: String,
            key: String,
        }
        let legacy = h
            .read_bytes(LEGACY_ROOM_KEY_FILE)
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<Legacy>(&Zeroizing::new(b)).ok());
        if let Some(mut l) = legacy {
            let mut w = Wire::default();
            w.account_id = std::mem::take(&mut l.account_id);
            w.mesh_id = std::mem::take(&mut l.mesh_id);
            w.epoch = 1;
            w.created_by = self_node.to_owned();
            w.key = std::mem::take(&mut l.key);
            l.key.zeroize();
            if let Ok(Some(cur)) = w.parse(true) {
                let mut st = book.lock();
                st.cur = Some(cur);
                if let Err(e) = book.save(&st) {
                    log(&format!("{ROOM_STATE_FILE}: migrate: {e}"));
                }
                drop(st);
                return book;
            }
        }
        let _ = h.remove(LEGACY_ROOM_KEY_FILE);
        book
    }

    fn broken_by(self, log: &dyn Fn(&str), why: &str) -> Self {
        log(&format!(
            "{ROOM_STATE_FILE}: unreadable, account room key refused until sign-out: {why}"
        ));
        self.lock().broken = true;
        self
    }

    /// The book's lock.
    pub fn lock(&self) -> MutexGuard<'_, BookState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `saveLocked`: one atomic 0600 record, or both files removed when there is no key.
    pub fn save(&self, st: &BookState) -> Result<(), String> {
        let Some(h) = &self.home else {
            return Ok(());
        };
        match &st.cur {
            None => {
                let a = h.remove(ROOM_STATE_FILE).map_err(|e| e.to_string());
                let b = h.remove(LEGACY_ROOM_KEY_FILE).map_err(|e| e.to_string());
                a.and(b)
            }
            Some(cur) => {
                // Encoded into a buffer wiped after the write; the record's key string is wiped before it drops.
                let mut v = cur.to_wire("").file_value();
                let mut bytes = Zeroizing::new(goat2_pen_proto::strictjson::encode_indent(&v));
                bytes.push(b'\n');
                if let Value::Object(m) = &mut v {
                    for (_, val) in m.iter_mut() {
                        if let Value::String(s) = val {
                            s.zeroize();
                        }
                    }
                }
                h.write_atomic(ROOM_STATE_FILE, &bytes, 0o600)
                    .map_err(|e| e.to_string())?;
                let _ = h.remove(LEGACY_ROOM_KEY_FILE);
                Ok(())
            }
        }
    }

    /// `clear`: forgets the key and every peer exchange (sign-out, deletion, mesh change); the book is readable again.
    pub fn clear(&self) -> Result<(), String> {
        let mut st = self.lock();
        st.cur = None;
        st.peer_sync.clear();
        self.save(&st)?;
        st.broken = false;
        Ok(())
    }

    /// `swapLocked`: installs `next`, saved first; on a save error the current state stays.
    pub fn swap(&self, st: &mut BookState, next: RoomState) -> Result<(), String> {
        let prev = st.cur.replace(next);
        if let Err(e) = self.save(st) {
            st.cur = prev;
            return Err(e);
        }
        Ok(())
    }

    /// `beginExchange`.
    pub fn begin_exchange(&self) -> u64 {
        let mut st = self.lock();
        st.sync_seq += 1;
        st.sync_seq
    }

    /// `exchangeBoundary`.
    pub fn boundary(&self) -> u64 {
        self.lock().sync_seq
    }

    /// `markSynced`: the newest exchange wins whatever order they finish in.
    pub fn mark_synced(&self, node_id: &str, seq: u64, generation: u64) {
        let mut st = self.lock();
        if let Some(c) = st.peer_sync.get(node_id)
            && (c.generation > generation || (c.generation == generation && c.seq >= seq))
        {
            return;
        }
        st.peer_sync
            .insert(node_id.to_owned(), PeerSync { seq, generation });
    }

    /// `isPhoneRevoked` (fails closed while the state file is unreadable).
    pub fn is_phone_revoked(&self, account_id: &str, mesh_id: &str, noise_pub: &str) -> bool {
        let st = self.lock();
        if st.broken {
            return true;
        }
        st.cur
            .as_ref()
            .filter(|c| c.matches(account_id, mesh_id))
            .is_some_and(|c| c.revoked_phones.contains_key(noise_pub))
    }

    /// (epoch, createdBy) now (`roomKeyEpochSnapshot`).
    pub fn epoch(&self) -> (u64, String) {
        self.lock()
            .cur
            .as_ref()
            .map_or((0, String::new()), |c| (c.epoch, c.created_by.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(epoch: u64, by: &str, key: u8, phones: &[(&str, i64)], members: &[&str]) -> RoomState {
        RoomState {
            account_id: "a".into(),
            mesh_id: "m".into(),
            epoch,
            updated_at: 1,
            created_by: by.into(),
            revoked_phones: phones.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
            revoked_members: members.iter().map(|k| (*k).to_owned()).collect(),
            key: Zeroizing::new([key; 32]),
        }
    }

    /// `account_room_key_test.go` merge cases: higher epoch, then lower creator, then lower key; a key missing a
    /// revocation never wins, and neither covering mints a fresh key above both.
    #[test]
    fn merge_converges_and_never_keeps_a_pre_revocation_key() {
        let a = st(2, "n2", 9, &[], &[]);
        assert_eq!(
            merge(Some(&a), &st(3, "n9", 9, &[], &[]), "me", 5)
                .unwrap()
                .unwrap()
                .epoch,
            3
        );
        assert!(
            merge(Some(&a), &st(1, "n1", 1, &[], &[]), "me", 5)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            merge(Some(&a), &st(2, "n1", 9, &[], &[]), "me", 5)
                .unwrap()
                .unwrap()
                .created_by,
            "n1"
        );
        assert_eq!(
            *merge(Some(&a), &st(2, "n2", 1, &[], &[]), "me", 5)
                .unwrap()
                .unwrap()
                .key,
            [1; 32]
        );
        let revoked = st(1, "n1", 1, &[("p", 7)], &[]);
        assert_eq!(
            merge(Some(&a), &revoked, "me", 5).unwrap().map(|s| s.epoch),
            Some(3),
            "mint above both"
        );
        let covering = st(4, "n1", 1, &[("p", 7)], &[]);
        assert_eq!(
            merge(Some(&a), &covering, "me", 5).unwrap().unwrap().epoch,
            4
        );
        let older = st(1, "n1", 1, &[], &["m1"]);
        let mine = st(2, "n2", 2, &[], &["m1"]);
        assert!(
            merge(Some(&mine), &older, "me", 5).unwrap().is_none(),
            "local covers with the higher epoch"
        );
        let fresh = merge(
            Some(&st(2, "n2", 2, &[("p", 3), ("q", 1)], &[])),
            &st(2, "n3", 3, &[("p", 4)], &["x"]),
            "me",
            9,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (
                fresh.epoch,
                fresh.created_by.as_str(),
                fresh.revoked_phones["p"]
            ),
            (3, "me", 4)
        );
        assert!(fresh.revoked_members.contains("x") && fresh.revoked_phones["q"] == 1);
        let remote_covers = merge(
            Some(&st(2, "n2", 2, &[("p", 3)], &[])),
            &st(2, "n3", 3, &[("p", 4)], &["x"]),
            "me",
            9,
        );
        assert_eq!(
            remote_covers.unwrap().unwrap().created_by,
            "n3",
            "the side covering the union at an equal epoch"
        );
        let other_mesh = RoomState {
            mesh_id: "z".into(),
            ..st(1, "n", 1, &[], &[])
        };
        assert_eq!(
            merge(Some(&a), &other_mesh, "me", 5)
                .unwrap()
                .unwrap()
                .mesh_id,
            "z",
            "another mesh is adopted"
        );
    }

    /// The record's wire form is Go's (`omitempty`, sorted maps) and `parse` refuses what Go refuses.
    #[test]
    fn wire_round_trip_and_refusals() {
        let k = encode_b64url(&[5; 32]);
        let s = st(1, "n", 5, &[(&k, 3)], &["sp"]);
        let frame = s.to_wire(SYNC_TYPE).frame();
        assert_eq!(
            String::from_utf8(frame.to_vec()).unwrap(),
            format!(
                "{{\"t\":\"room-key-sync\",\"accountId\":\"a\",\"meshId\":\"m\",\"epoch\":1,\"updatedAt\":1,\"createdBy\":\"n\",\"revokedPhones\":{{\"{k}\":3}},\"revokedMembers\":{{\"sp\":true}},\"key\":\"{}\"}}",
                encode_b64url(&[5; 32])
            )
        );
        let back: Wire = serde_json::from_slice(&frame).unwrap();
        assert_eq!(back.parse(true).unwrap().unwrap(), s);
        assert_eq!(
            String::from_utf8(Wire::bare(NONE_TYPE, "", "").frame().to_vec()).unwrap(),
            "{\"t\":\"room-key-none\",\"accountId\":\"\",\"meshId\":\"\"}"
        );
        let mut w: Wire = serde_json::from_slice(&frame).unwrap();
        w.revoked_members.insert("off".into(), false);
        assert!(w.parse(true).is_err());
        let mut w: Wire = serde_json::from_slice(&frame).unwrap();
        w.revoked_phones.insert("short".into(), 1);
        assert!(w.parse(true).is_err());
        let mut w: Wire = serde_json::from_slice(&frame).unwrap();
        w.epoch = 0;
        assert!(w.parse(true).is_err());
        let mut w: Wire = serde_json::from_slice(&frame).unwrap();
        w.revoked_phones = (0..=MAX_REVOKED_PHONES as u32)
            .map(|i| {
                let mut k = [0u8; 32];
                k[..4].copy_from_slice(&i.to_be_bytes());
                (encode_b64url(&k), 1)
            })
            .collect();
        assert!(w.parse(true).is_err(), "a peer's record past the bounds");
        assert!(
            w.parse(false).is_ok(),
            "this node's own file is never bounded"
        );
        assert!(
            serde_json::from_slice::<Wire>(b"{\"epoch\":\"1\"}").is_err(),
            "a wrong type fails as in Go"
        );
        assert!(
            serde_json::from_slice::<Wire>(b"{\"t\":null,\"epoch\":null,\"x\":1}")
                .unwrap()
                .parse(true)
                .unwrap()
                .is_none()
        );
    }

    /// The state file is Go's `MarshalIndent`, a legacy key migrates as epoch 1, and a bad file breaks the book.
    #[test]
    fn book_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir(goat2_pen_proto::wire::ChannelTag::Release, dir.path()).unwrap();
        let key = encode_b64url(&[7; 32]);
        home.write_atomic(
            LEGACY_ROOM_KEY_FILE,
            format!("{{\"accountId\":\"a\",\"meshId\":\"m\",\"key\":\"{key}\"}}").as_bytes(),
            0o600,
        )
        .unwrap();
        let b = RoomBook::load(Some(home.clone()), "self", &|_| {});
        assert_eq!(b.epoch(), (1, "self".to_owned()));
        assert!(home.read_bytes(LEGACY_ROOM_KEY_FILE).unwrap().is_none());
        assert_eq!(
            String::from_utf8(home.read_bytes(ROOM_STATE_FILE).unwrap().unwrap()).unwrap(),
            format!(
                "{{\n  \"accountId\": \"a\",\n  \"meshId\": \"m\",\n  \"epoch\": 1,\n  \"createdBy\": \"self\",\n  \"key\": \"{key}\"\n}}\n"
            )
        );
        assert!(!b.is_phone_revoked("a", "m", "p"));
        home.write_atomic(ROOM_STATE_FILE, b"{\"accountId\":\"a\"}", 0o600)
            .unwrap();
        let broken = RoomBook::load(Some(home.clone()), "self", &|_| {});
        assert!(
            broken.lock().broken,
            "a state file without a key is unreadable"
        );
        assert!(broken.is_phone_revoked("a", "m", "p"), "fail closed");
        broken.clear().unwrap();
        assert!(!broken.lock().broken);
        assert!(home.read_bytes(ROOM_STATE_FILE).unwrap().is_none());
    }
}
