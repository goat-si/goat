//! How long a peer that was offline (4404) on a standby relay is not looked for there again: 60 s, doubling to an hour.
//!
//! [`super::offline_memory`] keeps the short, in-memory wait of every relay. This wait is longer, per peer, covers
//! standby relays only and outlives the process through a [`StandbyStore`], so neither a restart nor a run of one-shot
//! commands dials a standby relay again for a peer that is simply off.
//!
//! The full wait holds while a primary relay answers 4404: the primary works and the peer is not there. When the
//! primaries themselves are down the peer may be moving to the standby relay right now, so only
//! [`STANDBY_OUTAGE_WAIT`] holds then.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::offline_memory::OFFLINE_MAX_WAIT;

/// The wait after a peer's first 4404 on a standby relay.
pub const STANDBY_FIRST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait.
pub const STANDBY_MAX_WAIT: Duration = Duration::from_secs(3600);
/// The wait that still holds while no primary relay answers.
pub const STANDBY_OUTAGE_WAIT: Duration = OFFLINE_MAX_WAIT;
/// Peers remembered; past it the one whose wait ends first is forgotten.
pub const STANDBY_MAX_PEERS: usize = 512;

/// The wall clock the waits are measured on (they outlive a process, so no monotonic reading fits).
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// One remembered peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandbyEntry {
    /// The peer's Noise key, base64url.
    pub peer: String,
    /// The current wait.
    pub wait_secs: u64,
    /// When the wait ends, Unix seconds.
    pub next_allowed_unix_secs: u64,
}

/// Where the entries are kept between processes.
pub trait StandbyStore: Send + Sync {
    /// The saved entries (none when there are none or they cannot be read).
    fn load(&self) -> Vec<StandbyEntry>;
    /// Replaces the saved entries with what `change` makes of them, excluding other writers where the store can;
    /// false when they could not be saved.
    fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool;
}

#[derive(Debug, Clone, Copy)]
struct Wait {
    secs: u64,
    until: u64,
}

type Table = BTreeMap<String, Wait>;

/// Reads entries, bounding every value: a wait lies between the first and the longest one, and ends at most one wait
/// from now (a clock set back would otherwise hold a peer for as long as it was set back).
fn table(entries: Vec<StandbyEntry>, now: u64) -> Table {
    entries
        .into_iter()
        .filter(|e| !e.peer.is_empty())
        .take(STANDBY_MAX_PEERS)
        .map(|e| {
            let secs = e
                .wait_secs
                .clamp(STANDBY_FIRST_WAIT.as_secs(), STANDBY_MAX_WAIT.as_secs());
            let until = e.next_allowed_unix_secs.min(now.saturating_add(secs));
            (e.peer, Wait { secs, until })
        })
        .collect()
}

fn entries(t: &Table) -> Vec<StandbyEntry> {
    t.iter()
        .map(|(peer, w)| StandbyEntry {
            peer: peer.clone(),
            wait_secs: w.secs,
            next_allowed_unix_secs: w.until,
        })
        .collect()
}

#[derive(Default)]
struct State {
    /// The entries as last read or changed: the truth without a store, and while the store cannot be written.
    table: Table,
    unsaved: bool,
    /// The running dials: their peer, and whether an earlier answer already settled what they would report.
    dials: HashMap<u64, (String, bool)>,
    next_dial: u64,
}

/// The remembered peers of one node.
#[derive(Clone)]
pub struct StandbyBackoff {
    now: WallClock,
    store: Option<Arc<dyn StandbyStore>>,
    st: Arc<Mutex<State>>,
}

impl std::fmt::Debug for StandbyBackoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyBackoff")
            .field("saved", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

impl StandbyBackoff {
    /// Entries kept in `store`, or in memory without one.
    pub fn new(now: WallClock, store: Option<Arc<dyn StandbyStore>>) -> Self {
        Self {
            now,
            store,
            st: Arc::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn now(&self) -> u64 {
        (self.now)()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// Reads the store's entries into `st`. Entries cut to the present clock are written back, or the same cut would
    /// be made on every read and the wait never end.
    fn refresh(&self, st: &mut State, now: u64) {
        if st.unsaved {
            st.table = table(entries(&st.table), now);
            return;
        }
        if let Some(store) = &self.store {
            let read = store.load();
            st.table = table(read.clone(), now);
            let moved = read.iter().any(|e| {
                st.table
                    .get(&e.peer)
                    .is_some_and(|w| w.until < e.next_allowed_unix_secs)
            });
            if moved {
                self.change(st, now, |_| {});
            }
        }
    }

    fn change(&self, st: &mut State, now: u64, f: impl Fn(&mut Table)) {
        let Some(store) = &self.store else {
            f(&mut st.table);
            return;
        };
        let held = st.unsaved.then(|| entries(&st.table));
        let mut next = Table::new();
        let saved = store.update(&mut |read| {
            next = table(held.clone().unwrap_or(read), now);
            f(&mut next);
            entries(&next)
        });
        if !saved {
            next = table(entries(&st.table), now);
            f(&mut next);
        }
        st.table = next;
        st.unsaved = !saved;
    }

    /// Starts one dial to `peer` (its Noise key, base64url).
    pub fn dial(&self, peer: &str) -> Arc<StandbyDial> {
        let mut st = self.lock();
        st.next_dial = st.next_dial.wrapping_add(1);
        let id = st.next_dial;
        st.dials.insert(id, (peer.to_owned(), false));
        Arc::new(StandbyDial {
            of: self.clone(),
            peer: peer.to_owned(),
            id,
        })
    }

    /// Forgets `peer`: it reached this node, or this node reached it. A dial already under way records nothing more.
    pub fn clear(&self, peer: &str) {
        let now = self.now();
        let mut st = self.lock();
        settle(&mut st, peer);
        self.refresh(&mut st, now);
        if st.table.contains_key(peer) {
            self.change(&mut st, now, |t| {
                t.remove(peer);
            });
        }
    }

    /// The rest of `peer`'s wait.
    pub fn wait_left(&self, peer: &str) -> Duration {
        let now = self.now();
        let mut st = self.lock();
        self.refresh(&mut st, now);
        let left = st
            .table
            .get(peer)
            .map_or(0, |w| w.until.saturating_sub(now));
        Duration::from_secs(left)
    }
}

fn settle(st: &mut State, peer: &str) {
    for (p, settled) in st.dials.values_mut() {
        *settled |= p == peer;
    }
}

/// One dial's view of the backoff. Dropping it ends the dial.
pub struct StandbyDial {
    of: StandbyBackoff,
    peer: String,
    id: u64,
}

impl std::fmt::Debug for StandbyDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyDial").finish_non_exhaustive()
    }
}

impl Drop for StandbyDial {
    fn drop(&mut self) {
        self.of.lock().dials.remove(&self.id);
    }
}

impl StandbyDial {
    /// Whether the standby relays may be dialed now; `primary_offline` is whether a primary relay answered 4404.
    pub(crate) fn allows(&self, primary_offline: bool) -> bool {
        let now = self.of.now();
        let mut st = self.of.lock();
        self.of.refresh(&mut st, now);
        let Some(w) = st.table.get(&self.peer) else {
            return true;
        };
        let holds = if primary_offline {
            w.secs
        } else {
            w.secs.min(STANDBY_OUTAGE_WAIT.as_secs())
        };
        now >= w.until.saturating_sub(w.secs).saturating_add(holds)
    }

    /// A standby relay answered 4404. The wait doubles once the previous one ended; an answer inside it (dialed while
    /// the primaries were down) starts the same wait again. Several standby relays of one dial count once.
    pub(crate) fn offline(&self) {
        let now = self.of.now();
        let mut st = self.of.lock();
        if st.dials.get(&self.id).is_none_or(|(_, settled)| *settled) {
            return;
        }
        settle(&mut st, &self.peer);
        self.of.change(&mut st, now, |t| {
            let secs = match t.get(&self.peer) {
                None => STANDBY_FIRST_WAIT.as_secs(),
                Some(w) if now < w.until => w.secs,
                Some(w) => (w.secs * 2).min(STANDBY_MAX_WAIT.as_secs()),
            };
            if !t.contains_key(&self.peer)
                && t.len() >= STANDBY_MAX_PEERS
                && let Some(first) = t
                    .iter()
                    .min_by_key(|(_, w)| w.until)
                    .map(|(p, _)| p.clone())
            {
                t.remove(&first);
            }
            let until = now.saturating_add(secs);
            t.insert(self.peer.clone(), Wait { secs, until });
        });
    }

    /// The dial reached the peer, on any path.
    pub(crate) fn reached(&self) {
        self.of.clear(&self.peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{Clock, ManualClock};

    #[derive(Default)]
    struct Disk {
        saved: Mutex<Vec<StandbyEntry>>,
        broken: std::sync::atomic::AtomicBool,
    }

    impl StandbyStore for Disk {
        fn load(&self) -> Vec<StandbyEntry> {
            self.saved.lock().unwrap().clone()
        }
        fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool {
            if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            let mut s = self.saved.lock().unwrap();
            *s = change(s.clone());
            true
        }
    }

    /// A process on `disk`: a new one is a restart.
    fn process(clock: &Arc<ManualClock>, disk: &Arc<Disk>) -> StandbyBackoff {
        let c = Arc::clone(clock);
        StandbyBackoff::new(
            Arc::new(move || c.wall()),
            Some(Arc::clone(disk) as Arc<dyn StandbyStore>),
        )
    }

    const SEC: Duration = Duration::from_secs(1);

    #[test]
    fn the_wait_doubles_from_a_minute_to_an_hour_across_restarts() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        for want in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
            let b = process(&clock, &disk);
            let d = b.dial("p");
            assert!(d.allows(true), "the previous wait ended");
            d.offline();
            let restarted = process(&clock, &disk);
            assert_eq!(restarted.wait_left("p").as_secs(), want);
            clock.advance(Duration::from_secs(want) - SEC);
            assert!(
                !restarted.dial("p").allows(true),
                "{want} s hold to the end"
            );
            assert!(restarted.dial("other").allows(true));
            clock.advance(SEC);
        }
    }

    #[test]
    fn a_primary_outage_shortens_the_wait_and_does_not_grow_it() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        b.dial("p").offline();
        assert!(!b.dial("p").allows(false));
        clock.advance(STANDBY_OUTAGE_WAIT);
        assert!(!b.dial("p").allows(true));
        let d = b.dial("p");
        assert!(d.allows(false));
        d.offline();
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT);
    }

    #[test]
    fn a_reached_peer_is_forgotten_and_a_dial_under_way_cannot_bring_it_back() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        let (first, late) = (b.dial("p"), b.dial("p"));
        first.offline();
        first.offline();
        late.offline();
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT, "counted once");
        let under_way = b.dial("p");
        b.clear("p");
        under_way.offline();
        assert_eq!(process(&clock, &disk).wait_left("p"), Duration::ZERO);
        assert!(disk.saved.lock().unwrap().is_empty());
    }

    #[test]
    fn a_clock_set_back_holds_a_peer_for_at_most_one_wait() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        clock.advance(Duration::from_secs(6 * 24 * 3600));
        process(&clock, &disk).dial("p").offline();
        clock.rewind_wall(Duration::from_secs(5 * 24 * 3600));
        // A file that claims more than any wait is cut as well.
        disk.saved.lock().unwrap()[0].wait_secs = u64::MAX;
        assert_eq!(process(&clock, &disk).wait_left("p"), STANDBY_MAX_WAIT);
        clock.advance(STANDBY_MAX_WAIT);
        assert!(process(&clock, &disk).dial("p").allows(true));
    }

    #[test]
    fn an_unwritable_store_leaves_the_wait_in_memory() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        disk.broken.store(true, std::sync::atomic::Ordering::SeqCst);
        b.dial("p").offline();
        assert!(!b.dial("p").allows(true));
        disk.broken
            .store(false, std::sync::atomic::Ordering::SeqCst);
        b.dial("q").offline();
        assert_eq!(
            disk.saved.lock().unwrap().len(),
            2,
            "saved with the next change"
        );
    }

    #[test]
    fn remembered_peers_are_bounded() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        for i in 0..=STANDBY_MAX_PEERS {
            b.dial(&i.to_string()).offline();
            clock.advance(Duration::from_millis(10));
        }
        assert_eq!(disk.saved.lock().unwrap().len(), STANDBY_MAX_PEERS);
        assert!(!b.dial(&STANDBY_MAX_PEERS.to_string()).allows(true));
    }
}
