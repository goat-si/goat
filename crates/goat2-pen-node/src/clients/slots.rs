//! Phone slots (contract "Phone slots"): every kind 0x01 handshake from a key a list admits, every service-pair
//! handshake and every direct-address ask holds one slot from before message 2 until its session ends, so phones and
//! pairings take at most 8 of a relay's 32 active sessions, 12 on the node and 4 per key.
//!
//! A listed key may take one slot past its own cap when only its own slots are full and one of them is held by a
//! registered session: an old socket can stay open when the phone returns. Message 1 proves nothing fresh (it can be
//! replayed), so only the confirmed handshake closes the key's oldest session ([`super::Clients::roam`]).
//!
//! A refusal for want of a slot is 4429, busy and retryable, never 4401 (which a phone reads as "no longer paired").
//!
//! Owner: lane P2-H (phones and browsers). Ports `pen/internal/daemon/phoneslots.go`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_net::conn::BoxConn;
use goat2_pen_net::direct::DIRECT_LABEL;

/// Slots per relay, on the node, and per key (`phoneSlotsPerRelay`, `phoneSlotsPerNode`, `phoneSlotsPerKey`).
pub const PHONE_SLOTS_PER_RELAY: usize = 8;
pub const PHONE_SLOTS_PER_NODE: usize = 12;
pub const PHONE_SLOTS_PER_KEY: usize = 4;

/// What one roam step found.
#[derive(Debug)]
pub enum RoamStep<O> {
    /// The slot is within its key's cap.
    Settled,
    /// This session (claimed) makes way.
    Claimed(O),
    /// No older session of the key is left to make way.
    Stuck,
}

/// The registered session holding a slot, as roaming reads it.
pub trait SlotOwner: Clone + Send + Sync + 'static {
    /// Its registration number (older sessions have smaller ones).
    fn number(&self) -> u64;
    /// A pairing session (never a roam victim).
    fn pairing(&self) -> bool;
    /// Another party already closes it.
    fn closing(&self) -> bool;
}

/// The path a link came on: its relay, or `direct` and the client's address key (`pathOf`).
pub fn path_of(conn: &BoxConn) -> (String, String) {
    let relay = conn.relay().unwrap_or_default();
    let peer = if relay == DIRECT_LABEL {
        conn.peer_key().unwrap_or_default()
    } else {
        String::new()
    };
    (relay, peer)
}

struct Rec<O> {
    relay: String,
    key: String,
    owner: Option<O>,
    over: bool,
}

struct State<O> {
    next: u64,
    held: HashMap<u64, Rec<O>>,
    by_relay: HashMap<String, usize>,
    by_key: HashMap<String, usize>,
    total: usize,
    over_key: HashSet<String>,
}

impl<O> Default for State<O> {
    fn default() -> Self {
        State {
            next: 0,
            held: HashMap::new(),
            by_relay: HashMap::new(),
            by_key: HashMap::new(),
            total: 0,
            over_key: HashSet::new(),
        }
    }
}

type Hook = Box<dyn Fn(usize) + Send + Sync>;

/// The slots.
pub struct PhoneSlots<O> {
    st: Mutex<State<O>>,
    on_change: Option<Hook>,
}

impl<O: SlotOwner> std::fmt::Debug for PhoneSlots<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneSlots")
            .field("total", &self.lock().total)
            .finish()
    }
}

/// One held slot; dropping it returns the slot (once, whatever ended its session).
pub struct Slot<O: SlotOwner> {
    book: Arc<PhoneSlots<O>>,
    id: u64,
}

impl<O: SlotOwner> std::fmt::Debug for Slot<O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").field("id", &self.id).finish()
    }
}

impl<O: SlotOwner> Drop for Slot<O> {
    fn drop(&mut self) {
        self.book.release(self.id);
    }
}

fn dec(m: &mut HashMap<String, usize>, k: &str) {
    if let Some(n) = m.get_mut(k) {
        *n -= 1;
        if *n == 0 {
            m.remove(k);
        }
    }
}

impl<O: SlotOwner> PhoneSlots<O> {
    pub fn new() -> Arc<Self> {
        Arc::new(PhoneSlots {
            st: Mutex::new(State::default()),
            on_change: None,
        })
    }

    /// Slots whose every change is reported (the node-wide count, in order; Go's test hook `onPhones`).
    pub fn with_hook(hook: Hook) -> Arc<Self> {
        Arc::new(PhoneSlots {
            st: Mutex::new(State::default()),
            on_change: Some(hook),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State<O>> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The slots held now.
    pub fn total(&self) -> usize {
        self.lock().total
    }

    /// The slots `key` holds now.
    pub fn of_key(&self, key: &str) -> usize {
        self.lock().by_key.get(key).copied().unwrap_or(0)
    }

    fn take(self: &Arc<Self>, st: &mut State<O>, relay: &str, key: &str, over: bool) -> Slot<O> {
        st.next += 1;
        let id = st.next;
        *st.by_relay.entry(relay.to_owned()).or_default() += 1;
        *st.by_key.entry(key.to_owned()).or_default() += 1;
        st.total += 1;
        if over {
            st.over_key.insert(key.to_owned());
        }
        st.held.insert(
            id,
            Rec {
                relay: relay.to_owned(),
                key: key.to_owned(),
                owner: None,
                over,
            },
        );
        if let Some(h) = &self.on_change {
            h(st.total);
        }
        Slot {
            book: Arc::clone(self),
            id,
        }
    }

    fn room(st: &State<O>, relay: &str) -> bool {
        st.by_relay.get(relay).copied().unwrap_or(0) < PHONE_SLOTS_PER_RELAY
            && st.total < PHONE_SLOTS_PER_NODE
    }

    /// `reservePhoneLocked`: a slot for `key` on `relay` if all three caps have room.
    pub fn reserve(self: &Arc<Self>, relay: &str, key: &str) -> Option<Slot<O>> {
        let mut st = self.lock();
        if !Self::room(&st, relay)
            || st.by_key.get(key).copied().unwrap_or(0) >= PHONE_SLOTS_PER_KEY
        {
            return None;
        }
        Some(self.take(&mut st, relay, key, false))
    }

    /// `reservePhoneOrRoamLocked`: [`Self::reserve`] for a listed client's handshake, which may also take one slot
    /// past the key's cap (the returned flag) when the relay and node caps have room, the key has no other such slot,
    /// and a registered session of the key could make way. Nothing is closed here.
    pub fn reserve_or_roam(self: &Arc<Self>, relay: &str, key: &str) -> Option<(Slot<O>, bool)> {
        let mut st = self.lock();
        if !Self::room(&st, relay) {
            return None;
        }
        if st.by_key.get(key).copied().unwrap_or(0) < PHONE_SLOTS_PER_KEY {
            return Some((self.take(&mut st, relay, key, false), false));
        }
        if st.over_key.contains(key) || Self::victim(&st, key, 0, false).is_none() {
            return None;
        }
        Some((self.take(&mut st, relay, key, true), true))
    }

    /// The oldest registered session of `key` other than slot `except` that is not a pairing (`roamVictimLocked`); with
    /// `claiming` a session already closing does not count.
    fn victim(st: &State<O>, key: &str, except: u64, claiming: bool) -> Option<O> {
        st.held
            .iter()
            .filter(|(id, r)| **id != except && r.key == key)
            .filter_map(|(_, r)| r.owner.as_ref())
            .filter(|o| !(o.pairing() || (claiming && o.closing())))
            .min_by_key(|o| o.number())
            .cloned()
    }

    /// The roam victim of `slot`'s key, for its confirmed handshake.
    pub fn roam_victim(&self, slot: &Slot<O>) -> Option<O> {
        let st = self.lock();
        let key = st.held.get(&slot.id)?.key.clone();
        Self::victim(&st, &key, slot.id, true)
    }

    /// One atomic step of `roamPhone` for a confirmed over-cap handshake: settled when its key is back within the cap,
    /// else the key's oldest registered session that `claim` wins, else stuck. `claim` runs under the slots' lock and
    /// must not block.
    pub fn roam_step(&self, slot: &Slot<O>, claim: impl Fn(&O) -> bool) -> RoamStep<O> {
        let mut st = self.lock();
        let Some(r) = st.held.get(&slot.id) else {
            return RoamStep::Stuck;
        };
        let key = r.key.clone();
        if !r.over || st.by_key.get(&key).copied().unwrap_or(0) <= PHONE_SLOTS_PER_KEY {
            if let Some(r) = st.held.get_mut(&slot.id) {
                r.over = false;
            }
            st.over_key.remove(&key);
            return RoamStep::Settled;
        }
        let mut owners: Vec<O> = st
            .held
            .iter()
            .filter(|(id, r)| **id != slot.id && r.key == key)
            .filter_map(|(_, r)| r.owner.clone())
            .filter(|o| !(o.pairing() || o.closing()))
            .collect();
        owners.sort_by_key(SlotOwner::number);
        match owners.into_iter().find(|o| claim(o)) {
            Some(v) => RoamStep::Claimed(v),
            None => RoamStep::Stuck,
        }
    }

    /// `ownPhoneLocked`: records the registered session holding `slot`.
    pub fn own(&self, slot: &Slot<O>, owner: O) {
        if let Some(r) = self.lock().held.get_mut(&slot.id) {
            r.owner = Some(owner);
        }
    }

    /// `settleOverLocked`: an over-cap slot becomes an ordinary one once its key is back within its cap. Whether
    /// `slot` is within the cap (false for a released slot).
    pub fn settle(&self, slot: &Slot<O>) -> bool {
        let mut st = self.lock();
        let Some(r) = st.held.get(&slot.id) else {
            return false;
        };
        if !r.over {
            return true;
        }
        let key = r.key.clone();
        if st.by_key.get(&key).copied().unwrap_or(0) > PHONE_SLOTS_PER_KEY {
            return false;
        }
        if let Some(r) = st.held.get_mut(&slot.id) {
            r.over = false;
        }
        st.over_key.remove(&key);
        true
    }

    fn release(&self, id: u64) {
        let mut st = self.lock();
        let Some(r) = st.held.remove(&id) else {
            return;
        };
        if r.over {
            st.over_key.remove(&r.key);
        }
        dec(&mut st.by_relay, &r.relay);
        dec(&mut st.by_key, &r.key);
        st.total -= 1;
        if let Some(h) = &self.on_change {
            h(st.total);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[derive(Clone)]
    struct O(u64, bool, Arc<AtomicBool>);

    impl SlotOwner for O {
        fn number(&self) -> u64 {
            self.0
        }
        fn pairing(&self) -> bool {
            self.1
        }
        fn closing(&self) -> bool {
            self.2.load(Ordering::SeqCst)
        }
    }

    fn owner(n: u64) -> O {
        O(n, false, Arc::new(AtomicBool::new(false)))
    }

    /// `phoneslots_test.go`: the three caps, and a released slot counts no more.
    #[test]
    fn caps_per_key_relay_and_node() {
        let b = PhoneSlots::<O>::new();
        let mut held: Vec<_> = (0..4).map(|_| b.reserve("r1", "k1").unwrap()).collect();
        assert!(b.reserve("r1", "k1").is_none(), "per key");
        held.extend((0..4).map(|_| b.reserve("r1", "k2").unwrap()));
        assert!(b.reserve("r1", "k3").is_none(), "per relay");
        held.extend((0..4).map(|_| b.reserve("r2", "k3").unwrap()));
        assert_eq!(b.total(), 12);
        assert!(b.reserve("r3", "k4").is_none(), "per node");
        held.pop();
        assert_eq!(b.total(), 11);
        assert!(b.reserve("r3", "k4").is_some());
    }

    /// A key may take one slot past its cap only when one of its slots is held by a registered, non-pairing session.
    #[test]
    fn roaming_takes_one_slot_past_the_key_cap() {
        let b = PhoneSlots::<O>::new();
        let held: Vec<_> = (0..4).map(|_| b.reserve("r1", "k").unwrap()).collect();
        assert!(
            b.reserve_or_roam("r1", "k").is_none(),
            "no registered session yet"
        );
        let pairing = O(1, true, Arc::new(AtomicBool::new(false)));
        b.own(&held[0], pairing);
        assert!(
            b.reserve_or_roam("r1", "k").is_none(),
            "a pairing never makes way"
        );
        b.own(&held[1], owner(7));
        b.own(&held[2], owner(3));
        let (over, roam) = b.reserve_or_roam("r2", "k").unwrap();
        assert!(roam);
        assert!(
            b.reserve_or_roam("r2", "k").is_none(),
            "one over-cap slot per key"
        );
        assert_eq!(b.roam_victim(&over).unwrap().0, 3, "the oldest session");
        assert!(!b.settle(&over), "still five slots");
        drop(held);
        assert!(b.settle(&over));
        assert_eq!(b.of_key("k"), 1);
    }

    /// A session already closing is not a victim once a confirmed handshake claims one.
    #[test]
    fn a_closing_session_is_not_claimed_twice() {
        let b = PhoneSlots::<O>::new();
        let held: Vec<_> = (0..4).map(|_| b.reserve("r1", "k").unwrap()).collect();
        let first = owner(1);
        b.own(&held[0], first.clone());
        let (over, _) = b.reserve_or_roam("r1", "k").unwrap();
        first.2.store(true, Ordering::SeqCst);
        assert!(b.roam_victim(&over).is_none());
        b.own(&held[1], owner(2));
        assert_eq!(b.roam_victim(&over).unwrap().0, 2);
    }

    /// The hook sees the node-wide count after every change, in order.
    #[test]
    fn the_hook_sees_every_change() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let b = PhoneSlots::<O>::with_hook(Box::new(move |n| s.lock().unwrap().push(n)));
        let a = b.reserve("r", "a").unwrap();
        let c = b.reserve("r", "c").unwrap();
        drop(a);
        drop(c);
        assert_eq!(*seen.lock().unwrap(), vec![1, 2, 1, 0]);
    }
}
