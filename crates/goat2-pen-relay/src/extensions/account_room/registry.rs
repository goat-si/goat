//! The account-room registry (`Server.acctRooms`, `accountroom.go:44-139,390-540`): rooms keyed by
//! `(account id, room tag)`, their members, and each room's cache of the latest frame per publisher key.
//!
//! Locks: the registry lock, then a room's lock (Go's `acctMu`, then `rm.mu`); a member's state lock is taken
//! alone or under a room lock, never the other way round. No lock is held across an await.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use goat2_pen_proto::wire::close_code;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

use super::ports::{QueueBudget, RoomMeter, RoomQuota};
use super::{ACCOUNT_ROOM_PEER_QUEUE, MAX_ACCOUNT_ROOM_PEERS, MAX_ACCOUNT_ROOM_SNAPSHOTS};
use crate::extensions::{EntitlementGate, Grant};

/// `websocket.StatusGoingAway`: a join after [`AccountRooms::close`].
pub(super) const CLOSE_GOING_AWAY: u16 = 1001;
/// What each queued frame costs beyond its bytes (`itemOverhead`, `outq.go:255`). Go charges `cap` of its own copy,
/// rounded up to the allocator's size class; Rust charges the frame's length. P3-A's queue port defines the same
/// constant; the wiring PR keeps one.
pub(super) const ITEM_OVERHEAD: usize = 128;

pub(super) type SignPub = [u8; 32];
pub(super) type RoomTag = [u8; 32];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `acctRoomKey`: every room is scoped by account and tag, so a first joiner with a bogus tag cannot squat on or
/// lock out the devices presenting the real roster-derived tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct RoomKey {
    pub(super) account_id: String,
    pub(super) room_tag: RoomTag,
}

/// One queued frame and the budget it holds (`acctOutMsg`).
pub(super) struct OutMsg {
    pub(super) msg: Message,
    pub(super) cost: usize,
}

/// How a member is closing (`acctPeer.closed`, `closeCode`, and whether `CloseNow` ran).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CloseState {
    /// Set once, by the first close of either kind (Go's `once`).
    pub(super) closed: bool,
    /// The graceful close code, 0 when the first close was an abort.
    pub(super) code: u16,
    pub(super) reason: &'static str,
    /// `CloseNow` ran: the connection is dropped without (or in the middle of) a close handshake.
    pub(super) aborted: bool,
}

/// A member of a room (`acctPeer`). The session owns its socket; the room holds this to fan frames out to it.
pub(super) struct Member {
    id: u64,
    pub_key: SignPub,
    grant: Arc<dyn Grant>,
    budget: Arc<dyn QueueBudget>,
    state: Mutex<CloseState>,
    out: mpsc::Sender<OutMsg>,
    signal: watch::Sender<()>,
}

/// A member's outbound queue, read by its writer. Dropping it closes the queue and gives back the budget of every
/// frame still in it (Go's `drainBudget`), on every exit path.
pub(super) struct Queue {
    rx: mpsc::Receiver<OutMsg>,
    budget: Arc<dyn QueueBudget>,
}

impl Queue {
    pub(super) async fn recv(&mut self) -> Option<OutMsg> {
        self.rx.recv().await
    }

    /// Gives back what a frame taken from the queue held.
    pub(super) fn release(&self, cost: usize) {
        self.budget.release(cost);
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.rx.close();
        while let Ok(m) = self.rx.try_recv() {
            self.budget.release(m.cost);
        }
    }
}

static NEXT_MEMBER: AtomicU64 = AtomicU64::new(1);

impl Member {
    pub(super) fn new(
        pub_key: SignPub,
        grant: Arc<dyn Grant>,
        budget: Arc<dyn QueueBudget>,
    ) -> (Arc<Member>, Queue) {
        let (tx, rx) = mpsc::channel(ACCOUNT_ROOM_PEER_QUEUE);
        let member = Member {
            id: NEXT_MEMBER.fetch_add(1, Ordering::Relaxed),
            pub_key,
            grant,
            budget: budget.clone(),
            state: Mutex::new(CloseState::default()),
            out: tx,
            signal: watch::Sender::new(()),
        };
        (Arc::new(member), Queue { rx, budget })
    }

    pub(super) fn grant(&self) -> &dyn Grant {
        self.grant.as_ref()
    }

    pub(super) fn state(&self) -> CloseState {
        *lock(&self.state)
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<()> {
        self.signal.subscribe()
    }

    /// `acctPeer.send`: charge the budget, then queue the frame unless the member is closed or its queue is full;
    /// a refused frame gives its charge back.
    pub(super) fn send(&self, msg: Message) -> bool {
        let cost = msg.len() + ITEM_OVERHEAD;
        if !self.budget.try_charge(cost) {
            return false;
        }
        let st = lock(&self.state);
        let queued = !st.closed && self.out.try_send(OutMsg { msg, cost }).is_ok();
        drop(st);
        if !queued {
            self.budget.release(cost);
        }
        queued
    }

    /// `closeNow`: mark the member closed (keeping a graceful code set before) and drop its connection.
    pub(super) fn close_now(&self) {
        {
            let mut st = lock(&self.state);
            st.closed = true;
            st.aborted = true;
        }
        self.signal.send_replace(());
    }

    /// `closeWith`: close gracefully with `code`, unless the member is already closing.
    pub(super) fn close_with(&self, code: u16, reason: &'static str) {
        {
            let mut st = lock(&self.state);
            if st.closed {
                return;
            }
            st.closed = true;
            st.code = code;
            st.reason = reason;
        }
        self.signal.send_replace(());
    }

    /// Resolves once the member is closed. `signal` must come from [`Member::subscribe`] before the call.
    pub(super) async fn closed(&self, signal: &mut watch::Receiver<()>) {
        while !self.state().closed {
            if signal.changed().await.is_err() {
                return;
            }
        }
    }

    /// Resolves once the member's connection is to be dropped.
    pub(super) async fn aborted(&self, signal: &mut watch::Receiver<()>) {
        while !self.state().aborted {
            if signal.changed().await.is_err() {
                return;
            }
        }
    }
}

struct Cached {
    publisher: u64,
    data: Bytes,
}

#[derive(Default)]
struct RoomInner {
    peers: HashMap<u64, Arc<Member>>,
    /// The latest frame per publisher signing key, tagged with the member that sent it so its leave drops it.
    latest: HashMap<SignPub, Cached>,
    published: HashMap<u64, HashSet<SignPub>>,
}

/// One account room (`acctRoom`).
pub(super) struct Room {
    key: RoomKey,
    inner: Mutex<RoomInner>,
}

#[derive(Default)]
struct Registry {
    closing: bool,
    rooms: HashMap<RoomKey, Arc<Room>>,
}

/// Every account room of a relay (`Server.acctRooms` and `acctClosing`). The relay core keeps one, passes it to
/// [`super::serve_account_room`], calls [`AccountRooms::kick`] from `RevokeEntitlement` and
/// [`AccountRooms::close`] from `Close`.
#[derive(Default)]
pub struct AccountRooms {
    inner: Mutex<Registry>,
}

/// `chargeAccountRoom`: nothing to charge without a meter or for zero bytes.
pub(super) fn charge(meter: Option<&dyn RoomMeter>, n: usize) -> bool {
    match meter {
        Some(m) if n > 0 => m.charge(u64::try_from(n).unwrap_or(u64::MAX)),
        _ => true,
    }
}

impl AccountRooms {
    pub fn new() -> AccountRooms {
        AccountRooms::default()
    }

    /// `kickAccountRoomEntitlements`: close every member whose entitlement `matches` with 4403 and return how
    /// many matched. `matches` runs under the registry and room locks: it must not call back into this registry.
    pub fn kick<F: Fn(&dyn Grant) -> bool>(&self, matches: F) -> usize {
        let peers: Vec<Arc<Member>> = {
            let reg = lock(&self.inner);
            reg.rooms
                .values()
                .flat_map(|room| {
                    lock(&room.inner)
                        .peers
                        .values()
                        .filter(|m| matches(m.grant()))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        for p in &peers {
            p.close_with(close_code::RELAY_AUTH, "");
        }
        peers.len()
    }

    /// `closeAccountRooms`: refuse later joins (1001 going away) and drop every member's connection.
    pub fn close(&self) {
        let peers: Vec<Arc<Member>> = {
            let mut reg = lock(&self.inner);
            reg.closing = true;
            reg.rooms
                .values()
                .flat_map(|room| {
                    lock(&room.inner)
                        .peers
                        .values()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        for p in &peers {
            p.close_now();
        }
    }

    /// Rooms with at least one member (a room goes when its last member leaves).
    pub fn room_count(&self) -> usize {
        lock(&self.inner).rooms.len()
    }

    /// Members of the room of `account_id` and `room_tag` (0 when there is none).
    pub fn member_count(&self, account_id: &str, room_tag: &[u8]) -> usize {
        self.with_room(account_id, room_tag, |r| r.peers.len())
    }

    /// Frames the room of `account_id` and `room_tag` caches for joiners (0 when there is none).
    pub fn cached_frame_count(&self, account_id: &str, room_tag: &[u8]) -> usize {
        self.with_room(account_id, room_tag, |r| r.latest.len())
    }

    fn with_room(
        &self,
        account_id: &str,
        room_tag: &[u8],
        f: impl Fn(&RoomInner) -> usize,
    ) -> usize {
        let Ok(room_tag) = RoomTag::try_from(room_tag) else {
            return 0;
        };
        let key = RoomKey {
            account_id: account_id.to_owned(),
            room_tag,
        };
        let reg = lock(&self.inner);
        reg.rooms.get(&key).map_or(0, |room| f(&lock(&room.inner)))
    }

    /// `joinAccountRoom`: add `member` to the room of `key`, creating it, and return the room with a copy of its
    /// cached frames. Refused with 1001 while closing, 4429 when the room is full, and 4403 when the member's
    /// entitlement is revoked now (so a revocation landing between verification and join cannot slip through).
    /// Unlike Go, a refused join does not leave behind the empty room it created.
    pub(super) fn join(
        &self,
        key: RoomKey,
        member: &Arc<Member>,
        gate: &dyn EntitlementGate,
    ) -> Result<(Arc<Room>, Vec<Bytes>), u16> {
        let mut reg = lock(&self.inner);
        if reg.closing {
            return Err(CLOSE_GOING_AWAY);
        }
        let room = reg
            .rooms
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(Room {
                    key,
                    inner: Mutex::new(RoomInner::default()),
                })
            })
            .clone();
        let mut inner = lock(&room.inner);
        let refused = if inner.peers.len() >= MAX_ACCOUNT_ROOM_PEERS {
            Some(close_code::CAPS)
        } else if gate.is_revoked(member.grant()) {
            Some(close_code::RELAY_AUTH)
        } else {
            None
        };
        if let Some(code) = refused {
            if inner.peers.is_empty() {
                reg.rooms.remove(&room.key);
            }
            return Err(code);
        }
        inner.peers.insert(member.id, member.clone());
        let snapshots = inner.latest.values().map(|c| c.data.clone()).collect();
        drop(inner);
        Ok((room, snapshots))
    }

    /// `leaveAccountRoom`: remove `member` and the frames it published that are still the latest for their key;
    /// remove the room when it is empty.
    pub(super) fn leave(&self, room: &Arc<Room>, member: &Member) {
        let mut reg = lock(&self.inner);
        let empty = {
            let mut inner = lock(&room.inner);
            inner.peers.remove(&member.id);
            if let Some(keys) = inner.published.remove(&member.id) {
                for k in keys {
                    if inner
                        .latest
                        .get(&k)
                        .is_some_and(|c| c.publisher == member.id)
                    {
                        inner.latest.remove(&k);
                    }
                }
            }
            inner.peers.is_empty()
        };
        if empty
            && reg
                .rooms
                .get(&room.key)
                .is_some_and(|r| Arc::ptr_eq(r, room))
        {
            reg.rooms.remove(&room.key);
        }
    }

    /// `broadcastAccountRoom`: shape the frame by the sender's quota (4429), cache it as the sender key's latest
    /// (while the cache has room or already holds that key), charge `len * max(1, targets)` to the sender's meter
    /// (4430), and queue it to every other member. A member that cannot take it is dropped.
    pub(super) fn broadcast(
        &self,
        room: &Room,
        sender: &Member,
        data: Bytes,
        meter: Option<&dyn RoomMeter>,
        quota: Option<&dyn RoomQuota>,
    ) -> Result<(), u16> {
        if quota.is_some_and(|q| !q.allow_frame(data.len())) {
            return Err(close_code::CAPS);
        }
        let targets: Vec<Arc<Member>> = {
            let mut inner = lock(&room.inner);
            let pk = sender.pub_key;
            // Go tests `latest[pk].data != nil`; cached frames are never empty, so holding the key is the same.
            if inner.latest.len() < MAX_ACCOUNT_ROOM_SNAPSHOTS || inner.latest.contains_key(&pk) {
                let prev = inner.latest.get(&pk).map(|c| c.publisher);
                if let Some(prev) = prev.filter(|&p| p != sender.id)
                    && let Some(keys) = inner.published.get_mut(&prev)
                {
                    keys.remove(&pk);
                }
                inner.latest.insert(
                    pk,
                    Cached {
                        publisher: sender.id,
                        data: data.clone(),
                    },
                );
                inner.published.entry(sender.id).or_default().insert(pk);
            }
            inner
                .peers
                .values()
                .filter(|p| p.id != sender.id)
                .cloned()
                .collect()
        };
        if !charge(meter, data.len().saturating_mul(targets.len().max(1))) {
            return Err(close_code::OVER_CAP);
        }
        for p in &targets {
            if !p.send(Message::Binary(data.clone())) {
                p.close_now();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
