//! Phone slots (contract "Phone slots"): every kind 0x01 handshake from a key a list admits, every service-pair
//! handshake and every direct-address ask holds one slot from before message 2 until its session ends, so phones and
//! pairings take at most 8 of a relay's 32 active sessions, 12 on the node and 4 per key, besides
//! the extra slots below while a session is being replaced. Listed browsers have slots of their own ([`Budget`]),
//! so neither can keep the other out.
//!
//! A listed key may take one slot past the caps when a registered session of its own can make way for it: an old socket
//! can stay open when the phone returns. That is the session silent longest ([`super::activity`]), else, when only the
//! key's own slots are full, its oldest. A full path needs a silent session on that path. Message 1 proves nothing fresh
//! (it can be replayed), so only the confirmed handshake closes the other session ([`super::Clients::roam`]), and the
//! slot past the caps takes its place in the step that releases it.
//!
//! A refusal for want of a slot is 4429, busy and retryable, never 4401 (which a phone reads as "no longer paired").
//!
//! Owner: lane P2-H (phones and browsers). Ports `pen/internal/daemon/phoneslots.go`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_net::conn::BoxConn;
use goat2_pen_net::direct::DIRECT_LABEL;

/// Slots per relay, on the node, and per key (`phoneSlotsPerRelay`, `phoneSlotsPerNode`, `phoneSlotsPerKey`).
pub const PHONE_SLOTS_PER_RELAY: usize = 8;
pub const PHONE_SLOTS_PER_NODE: usize = 12;
pub const PHONE_SLOTS_PER_KEY: usize = 4;
/// A listed browser's session, and the next one after a changed path. The only cap of its budget: a list holds at most
/// 8 browsers, and a shared cap would let one keep another out.
pub const BROWSER_SLOTS_PER_KEY: usize = 2;

/// Whose slots a session takes. Slots of one budget never count, or make way, for the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Budget {
    /// Clients of `goat2`, pairings and direct-address asks.
    Phones,
    /// Clients of `goat2-chrome`.
    Browsers,
}

impl Budget {
    /// The caps per key, path and node.
    fn caps(self) -> (usize, usize, usize) {
        match self {
            Budget::Phones => (
                PHONE_SLOTS_PER_KEY,
                PHONE_SLOTS_PER_RELAY,
                PHONE_SLOTS_PER_NODE,
            ),
            Budget::Browsers => (BROWSER_SLOTS_PER_KEY, usize::MAX, usize::MAX),
        }
    }
}

/// What one roam step found.
#[derive(Debug)]
pub enum RoamStep<O> {
    /// The slot is within the caps.
    Settled,
    /// This session (claimed) makes way.
    Claimed(O),
    /// No session of the key may make way any more.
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
    /// How long its phone has been silent, and whether that is long enough to give it up for a newer one.
    fn silence(&self) -> (Duration, bool);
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
    budget: Budget,
    relay: String,
    key: String,
    owner: Option<O>,
    /// Taken past a cap, until the session it replaces is gone.
    over: bool,
    /// The slot past the caps that takes this one's place when it is released.
    heir: Option<u64>,
    /// The path of the slot this one past the caps is the heir of.
    replaces: Option<String>,
}

/// Which caps have room for one more slot.
struct Room {
    key: bool,
    path: bool,
    node: bool,
}

struct State<O> {
    next: u64,
    held: HashMap<u64, Rec<O>>,
    by_key: HashMap<String, usize>,
    total: usize,
    over_key: HashSet<(Budget, String)>,
}

impl<O> Default for State<O> {
    fn default() -> Self {
        State {
            next: 0,
            held: HashMap::new(),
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

    fn take(
        self: &Arc<Self>,
        st: &mut State<O>,
        budget: Budget,
        relay: &str,
        key: &str,
        over: bool,
    ) -> Slot<O> {
        st.next += 1;
        let id = st.next;
        *st.by_key.entry(key.to_owned()).or_default() += 1;
        st.total += 1;
        if over {
            st.over_key.insert((budget, key.to_owned()));
        }
        st.held.insert(
            id,
            Rec {
                budget,
                relay: relay.to_owned(),
                key: key.to_owned(),
                owner: None,
                over,
                heir: None,
                replaces: None,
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

    /// `phoneRoomLocked`: the caps of `budget` with room for a slot of `key` on `relay` beside its held slots other
    /// than `except`; without `extra`, slots past the caps do not count (each of them still replaces another or goes),
    /// except on a path they come to from another.
    fn room(
        st: &State<O>,
        budget: Budget,
        relay: &str,
        key: &str,
        except: u64,
        extra: bool,
    ) -> Room {
        let (mut of_key, mut on_path, mut total) = (0, 0, 0);
        let held = st
            .held
            .iter()
            .filter(|(id, r)| **id != except && r.budget == budget);
        for (_, r) in held {
            if r.over && !extra {
                // The slot it replaces counts for the key and the node, on another path.
                let from_another = r.replaces.as_ref().is_some_and(|p| *p != r.relay);
                on_path += usize::from(from_another && r.relay == relay);
                continue;
            }
            total += 1;
            of_key += usize::from(r.key == key);
            on_path += usize::from(r.relay == relay);
        }
        let (per_key, per_path, per_node) = budget.caps();
        Room {
            key: of_key < per_key,
            path: on_path < per_path,
            node: total < per_node,
        }
    }

    /// `reservePhoneLocked`: a phone slot for `key` on `relay` if all three caps have room.
    pub fn reserve(self: &Arc<Self>, relay: &str, key: &str) -> Option<Slot<O>> {
        let mut st = self.lock();
        let budget = Budget::Phones;
        let room = Self::room(&st, budget, relay, key, 0, true);
        (room.key && room.path && room.node).then(|| self.take(&mut st, budget, relay, key, false))
    }

    /// `reservePhoneOrRoamLocked`: [`Self::reserve`] for a listed client's handshake, which may also take one slot
    /// past the caps (the returned flag) when a registered session of the key can make way for it and the key has no
    /// other such slot of `budget`. Nothing is closed here.
    pub fn reserve_or_roam(
        self: &Arc<Self>,
        budget: Budget,
        relay: &str,
        key: &str,
    ) -> Option<(Slot<O>, bool)> {
        let mut st = self.lock();
        let room = Self::room(&st, budget, relay, key, 0, true);
        if room.key && room.path && room.node {
            return Some((self.take(&mut st, budget, relay, key, false), false));
        }
        if st.over_key.contains(&(budget, key.to_owned()))
            || Self::victim(&st, budget, relay, key, 0, &room, |o| !o.pairing()).is_none()
        {
            return None;
        }
        Some((self.take(&mut st, budget, relay, key, true), true))
    }

    /// The slot and session of `key` that makes way for slot `except` on `relay` (`roamVictimLocked`), of the ones
    /// `may` allows: the one silent longest, else, when only the key's own slots are full, the oldest. A full path needs
    /// a silent session on that path.
    fn victim(
        st: &State<O>,
        budget: Budget,
        relay: &str,
        key: &str,
        except: u64,
        room: &Room,
        may: impl Fn(&O) -> bool,
    ) -> Option<(u64, O)> {
        let own: Vec<(u64, O)> = st
            .held
            .iter()
            .filter(|(id, r)| **id != except && r.budget == budget && r.key == key)
            .filter(|(_, r)| room.path || r.relay == relay)
            .filter_map(|(id, r)| Some((*id, r.owner.clone()?)))
            .filter(|(_, o)| may(o))
            .collect();
        let silent = own
            .iter()
            .map(|v| (v.1.silence(), v))
            .filter(|((_, silent), _)| *silent)
            .max_by_key(|((quiet, _), _)| *quiet)
            .map(|(_, v)| v.clone());
        if silent.is_some() || !room.path || !room.node {
            return silent;
        }
        own.into_iter().min_by_key(|(_, o)| o.number())
    }

    /// One atomic step of `roamPhone` for a confirmed handshake past the caps: settled when the ordinary slots leave
    /// room for it, else the session that makes way and that `claim` wins, else stuck. `claim` runs under the slots'
    /// lock and must not block.
    pub fn roam_step(&self, slot: &Slot<O>, claim: impl Fn(&O) -> bool) -> RoamStep<O> {
        let mut st = self.lock();
        let Some(r) = st.held.get(&slot.id) else {
            return RoamStep::Stuck;
        };
        if !r.over {
            return RoamStep::Settled;
        }
        let (budget, relay, key) = (r.budget, r.relay.clone(), r.key.clone());
        let room = Self::room(&st, budget, &relay, &key, slot.id, false);
        if room.key && room.path && room.node {
            Self::end_over(&mut st, slot.id);
            return RoamStep::Settled;
        }
        // A session another party claims between the choice and the claim is closing, so the next choice skips it.
        while let Some((id, v)) = Self::victim(&st, budget, &relay, &key, slot.id, &room, |o| {
            !(o.pairing() || o.closing())
        }) {
            if !claim(&v) {
                continue;
            }
            let from = st.held.get_mut(&id).map(|r| {
                r.heir = Some(slot.id);
                r.relay.clone()
            });
            if let Some(r) = st.held.get_mut(&slot.id) {
                r.replaces = from;
            }
            return RoamStep::Claimed(v);
        }
        RoamStep::Stuck
    }

    /// `ordinaryLocked`: ends slot `id`'s time past the caps.
    fn end_over(st: &mut State<O>, id: u64) {
        if let Some(r) = st.held.get_mut(&id).filter(|r| r.over) {
            r.over = false;
            st.over_key.remove(&(r.budget, r.key.clone()));
        }
    }

    /// `ownPhoneLocked`: records the registered session holding `slot`.
    pub fn own(&self, slot: &Slot<O>, owner: O) {
        if let Some(r) = self.lock().held.get_mut(&slot.id) {
            r.owner = Some(owner);
        }
    }

    /// Whether `slot` is held within the caps.
    pub fn ordinary(&self, slot: &Slot<O>) -> bool {
        self.lock().held.get(&slot.id).is_some_and(|r| !r.over)
    }

    /// `releasePhone`: a slot past the caps that waits for this one takes its place in the same step, so no other key
    /// can.
    fn release(&self, id: u64) {
        let mut st = self.lock();
        let Some(r) = st.held.remove(&id) else {
            return;
        };
        if r.over {
            st.over_key.remove(&(r.budget, r.key.clone()));
        }
        if let Some(heir) = r.heir {
            Self::end_over(&mut st, heir);
        }
        dec(&mut st.by_key, &r.key);
        st.total -= 1;
        if let Some(h) = &self.on_change {
            h(st.total);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use super::Budget::{Browsers, Phones};
    use super::*;

    #[derive(Clone)]
    struct O(u64, bool, Arc<AtomicBool>, Arc<AtomicU64>);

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
        fn silence(&self) -> (Duration, bool) {
            let s = self.3.load(Ordering::SeqCst);
            (Duration::from_secs(s), s >= 45)
        }
    }

    fn owner(n: u64) -> O {
        O(n, false, Arc::default(), Arc::default())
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
            b.reserve_or_roam(Phones, "r1", "k").is_none(),
            "no registered session yet"
        );
        let pairing = O(1, true, Arc::default(), Arc::default());
        b.own(&held[0], pairing);
        assert!(
            b.reserve_or_roam(Phones, "r1", "k").is_none(),
            "a pairing never makes way"
        );
        b.own(&held[1], owner(7));
        b.own(&held[2], owner(3));
        let (over, roam) = b.reserve_or_roam(Phones, "r2", "k").unwrap();
        assert!(roam);
        assert!(
            b.reserve_or_roam(Phones, "r2", "k").is_none(),
            "one over-cap slot per key"
        );
        assert_eq!(claimed(&b, &over).0, 3, "the oldest session");
        assert!(!b.ordinary(&over), "still five slots");
        drop(held);
        assert!(b.ordinary(&over));
        assert_eq!(b.of_key("k"), 1);
    }

    /// A session already closing is not a victim once a confirmed handshake claims one.
    #[test]
    fn a_closing_session_is_not_claimed_twice() {
        let b = PhoneSlots::<O>::new();
        let held: Vec<_> = (0..4).map(|_| b.reserve("r1", "k").unwrap()).collect();
        let first = owner(1);
        b.own(&held[0], first.clone());
        let (over, _) = b.reserve_or_roam(Phones, "r1", "k").unwrap();
        first.2.store(true, Ordering::SeqCst);
        assert!(matches!(b.roam_step(&over, claim), RoamStep::Stuck));
        b.own(&held[1], owner(2));
        assert_eq!(claimed(&b, &over).0, 2);
    }

    fn claim(o: &O) -> bool {
        !o.2.swap(true, Ordering::SeqCst)
    }

    fn claimed(b: &Arc<PhoneSlots<O>>, s: &Slot<O>) -> O {
        match b.roam_step(s, claim) {
            RoamStep::Claimed(o) => o,
            RoamStep::Settled => panic!("settled"),
            RoamStep::Stuck => panic!("stuck"),
        }
    }

    fn hold(b: &Arc<PhoneSlots<O>>, relay: &str, key: &str, n: u64) -> (Slot<O>, O) {
        let (s, o) = (b.reserve(relay, key).unwrap(), owner(n));
        b.own(&s, o.clone());
        (s, o)
    }

    fn silent(o: &O) {
        o.3.store(45, Ordering::SeqCst);
    }

    /// A key's silent session goes before its oldest, and only a silent one on a full path or node makes way at all.
    #[test]
    fn a_silent_session_makes_way_on_a_full_path() {
        let b = PhoneSlots::<O>::new();
        let mine = hold(&b, "p", "a", 1);
        let other = hold(&b, "q", "a", 2);
        let mut held: Vec<_> = (0..7)
            .map(|i| hold(&b, "p", ["c", "d"][i % 2], 3 + i as u64))
            .collect();
        assert!(
            b.reserve_or_roam(Phones, "p", "a").is_none(),
            "nobody is silent"
        );
        silent(&held[0].1);
        silent(&other.1);
        assert!(
            b.reserve_or_roam(Phones, "p", "a").is_none(),
            "another key's, and the key's on another path"
        );
        silent(&mine.1);
        let (over, roam) = b.reserve_or_roam(Phones, "p", "a").unwrap();
        assert!(roam);
        assert_eq!(claimed(&b, &over).0, 1);
        drop(mine);
        assert!(b.ordinary(&over));
        // The node's 12, with path q far from full.
        held.extend((0..3).map(|i| hold(&b, "q", "e", 20 + i)));
        assert_eq!(b.total(), 12);
        assert!(
            b.reserve_or_roam(Phones, "q", "e").is_none(),
            "nobody of e is silent"
        );
        let (again, _) = b.reserve_or_roam(Phones, "q", "a").unwrap();
        assert_eq!(claimed(&b, &again).0, 2);
        drop(other);
        assert!(b.ordinary(&again));
        assert_eq!(b.total(), 12);
    }

    /// `activity_test.go`: two keys replace their silent sessions on a full path at once; the place a closed session
    /// leaves is its heir's, also before the heir looks.
    #[test]
    fn two_keys_replace_at_once_within_the_path_cap() {
        let b = PhoneSlots::<O>::new();
        let (old_a, old_b) = (hold(&b, "p", "a", 1), hold(&b, "p", "b", 2));
        let _others: Vec<_> = (0..6)
            .map(|i| hold(&b, "p", ["c", "d"][i % 2], 3 + i as u64))
            .collect();
        silent(&old_a.1);
        silent(&old_b.1);
        let (new_a, _) = b.reserve_or_roam(Phones, "p", "a").unwrap();
        let (new_b, _) = b.reserve_or_roam(Phones, "p", "b").unwrap();
        assert!(b.reserve_or_roam(Phones, "p", "a").is_none(), "one per key");
        assert_eq!(claimed(&b, &new_a).0, 1);
        drop(old_a);
        assert_eq!(claimed(&b, &new_b).0, 2, "a's place is not free");
        assert!(b.ordinary(&new_a) && !b.ordinary(&new_b));
        drop(old_b);
        assert!(b.ordinary(&new_b));
        assert_eq!(b.total(), PHONE_SLOTS_PER_RELAY);
    }

    /// `activity_test.go`: a replacement of a session on another path has its place on the new path once that one is
    /// claimed.
    #[test]
    fn a_replacement_from_another_path_keeps_its_place() {
        let b = PhoneSlots::<O>::new();
        let mut a: Vec<_> = (0..4).map(|i| hold(&b, "q", "a", 1 + i)).collect();
        let old_b = hold(&b, "p", "b", 5);
        let _others: Vec<_> = (0..6)
            .map(|i| hold(&b, "p", ["c", "d"][i % 2], 6 + i as u64))
            .collect();
        silent(&old_b.1);
        let (new_a, _) = b.reserve_or_roam(Phones, "p", "a").unwrap();
        assert_eq!(claimed(&b, &new_a).0, 1, "its oldest, on q");
        let (new_b, _) = b.reserve_or_roam(Phones, "p", "b").unwrap();
        assert_eq!(claimed(&b, &new_b).0, 5, "a's place is not free");
        drop(old_b);
        drop(a.remove(0));
        assert!(b.ordinary(&new_a) && b.ordinary(&new_b));
        assert_eq!(b.lock().held.values().filter(|r| r.relay == "p").count(), 8);
    }

    /// Eight browsers that take all they can keep out neither a phone nor each other. The key of both a phone and a
    /// browser gives up a session of the same kind, on each side at once and again after that.
    #[test]
    fn browsers_and_phones_never_take_each_others_slots() {
        let b = PhoneSlots::<O>::new();
        let mut browsers = Vec::new();
        for i in 0..16 {
            let (slot, roam) = b
                .reserve_or_roam(Browsers, "r", &format!("k{}", i / 2))
                .unwrap();
            assert!(!roam);
            b.own(&slot, owner(100 + i));
            browsers.push(slot);
        }
        let mut phones: Vec<_> = (0..12)
            .map(|i| hold(&b, ["r", "q"][i / 8], &format!("k{}", i / 4), i as u64))
            .collect();
        assert!(b.reserve("s", "p").is_none(), "the phones' own cap");
        phones.truncate(4);
        for round in 0..2 {
            let (phone, _) = b.reserve_or_roam(Phones, "r", "k0").unwrap();
            let (browser, _) = b.reserve_or_roam(Browsers, "r", "k0").unwrap();
            assert_eq!(claimed(&b, &phone).0, round);
            assert_eq!(claimed(&b, &browser).0, 100 + round);
            drop((phones.remove(0), browsers.remove(0)));
            assert!(b.ordinary(&phone) && b.ordinary(&browser));
            let (next_phone, next_browser) = (owner(50 + round), owner(150 + round));
            b.own(&phone, next_phone.clone());
            b.own(&browser, next_browser);
            phones.push((phone, next_phone));
            browsers.push(browser);
        }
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
