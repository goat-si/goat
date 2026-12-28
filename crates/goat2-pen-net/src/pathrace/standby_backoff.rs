//! How long a peer that was offline (4404) on a standby relay is not looked for there again: 60 s, doubling to an hour.
//!
//! [`super::offline_memory`] keeps the short, in-memory wait of every relay. This wait is longer, per peer, covers
//! standby relays only and outlives the process through a [`StandbyStore`], so neither a restart nor a run of one-shot
//! commands dials a standby relay again for a peer that is simply off.
//!
//! The full wait holds while a primary relay answers 4404: the primary works and the peer is not there. When the
//! primaries themselves are down the peer may be moving to the standby relay right now, so only
//! [`STANDBY_OUTAGE_WAIT`] holds then.

use std::collections::BTreeMap;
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
    /// Names the dials this entry belongs to: a new one is drawn after each time the peer was reached.
    pub epoch: u64,
    /// The current wait; 0 while the first dial of the epoch has no answer yet.
    pub wait_secs: u64,
    /// When the wait ends, Unix seconds.
    pub next_allowed_unix_secs: u64,
}

/// Where the entries are kept between processes.
pub trait StandbyStore: Send + Sync {
    /// The saved entries (none when there are none or they cannot be read).
    fn load(&self) -> Vec<StandbyEntry>;
    /// Replaces the saved entries with what `change` makes of them, excluding every other writer from the read to the
    /// write. False when it could not: nothing changed, and the caller tries again with its next change.
    fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool;
}

/// How long an entry without an answer is kept: longer than any race.
const UNANSWERED_FOR: u64 = 60;

#[derive(Debug, Clone, Copy)]
struct Wait {
    epoch: u64,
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
            let secs = match e.wait_secs {
                0 => 0,
                s => s.clamp(STANDBY_FIRST_WAIT.as_secs(), STANDBY_MAX_WAIT.as_secs()),
            };
            let wait = Wait {
                epoch: e.epoch,
                secs,
                until: e.next_allowed_unix_secs.min(now.saturating_add(secs)),
            };
            (e.peer, wait)
        })
        .collect()
}

fn entries(t: &Table) -> Vec<StandbyEntry> {
    t.iter()
        .map(|(peer, w)| StandbyEntry {
            peer: peer.clone(),
            epoch: w.epoch,
            wait_secs: w.secs,
            next_allowed_unix_secs: w.until,
        })
        .collect()
}

/// One change, kept until the store took it.
#[derive(Debug, Clone)]
struct Change {
    peer: String,
    at: u64,
    what: What,
}

#[derive(Debug, Clone, Copy)]
enum What {
    /// A dial of a standby relay starts; `epoch` is the peer's when it has none.
    Dial { epoch: u64 },
    /// A standby relay answered 4404 to a dial of `epoch`.
    Offline { epoch: u64 },
    /// The peer was reached.
    Reached,
}

impl Change {
    fn apply(&self, t: &mut Table) {
        match self.what {
            What::Reached => {
                t.remove(&self.peer);
            }
            What::Dial { epoch } => {
                if t.contains_key(&self.peer) {
                    return;
                }
                t.retain(|_, w| w.secs > 0 || w.until.saturating_add(UNANSWERED_FOR) > self.at);
                if t.len() >= STANDBY_MAX_PEERS
                    && let Some(first) = t
                        .iter()
                        .min_by_key(|(_, w)| w.until)
                        .map(|(p, _)| p.clone())
                {
                    t.remove(&first);
                }
                let wait = Wait {
                    epoch,
                    secs: 0,
                    until: self.at,
                };
                t.insert(self.peer.clone(), wait);
            }
            // Another epoch, or none: the peer was reached after this dial started, here or in another process.
            What::Offline { epoch } => {
                if let Some(w) = t.get_mut(&self.peer).filter(|w| w.epoch == epoch) {
                    // The wait doubles once the previous one ended. An answer inside it (several standby relays or
                    // dials at once, or a dial made while the primaries were down) starts the same wait again.
                    if w.secs == 0 {
                        w.secs = STANDBY_FIRST_WAIT.as_secs();
                    } else if self.at >= w.until {
                        w.secs = (w.secs * 2).min(STANDBY_MAX_WAIT.as_secs());
                    }
                    w.until = self.at.saturating_add(w.secs);
                }
            }
        }
    }
}

#[derive(Default)]
struct State {
    /// The entries as last read, with the unsaved changes.
    table: Table,
    /// Changes the store has not taken, in order. They are made again on whatever it holds by then.
    unsaved: Vec<Change>,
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
        let Some(store) = &self.store else {
            return;
        };
        let read = store.load();
        st.table = table(read.clone(), now);
        let cut = read.iter().any(|e| {
            st.table
                .get(&e.peer)
                .is_some_and(|w| w.until < e.next_allowed_unix_secs)
        });
        for c in &st.unsaved {
            c.apply(&mut st.table);
        }
        if cut || !st.unsaved.is_empty() {
            self.save(st, now);
        }
    }

    fn change(&self, st: &mut State, now: u64, peer: &str, what: What) {
        let c = Change {
            peer: peer.to_owned(),
            at: now,
            what,
        };
        if self.store.is_none() {
            c.apply(&mut st.table);
            return;
        }
        if st.unsaved.len() >= STANDBY_MAX_PEERS {
            st.unsaved.remove(0);
        }
        st.unsaved.push(c);
        self.save(st, now);
    }

    /// Makes the unsaved changes on the store's entries, or in memory while it takes none.
    fn save(&self, st: &mut State, now: u64) {
        let Some(store) = &self.store else {
            return;
        };
        let changed = |read| {
            let mut t = table(read, now);
            for c in &st.unsaved {
                c.apply(&mut t);
            }
            t
        };
        let mut next = None;
        let saved = store.update(&mut |read| {
            let t = changed(read);
            let out = entries(&t);
            next = Some(t);
            out
        });
        st.table = match next.filter(|_| saved) {
            Some(t) => t,
            None => changed(store.load()),
        };
        if saved {
            st.unsaved.clear();
        }
    }

    /// Starts one dial to `peer` (its Noise key, base64url).
    pub fn dial(&self, peer: &str) -> Arc<StandbyDial> {
        Arc::new(StandbyDial {
            of: self.clone(),
            peer: peer.to_owned(),
            epoch: Mutex::new(None),
        })
    }

    /// Forgets `peer`: it reached this node, or this node reached it. A dial already under way, in any process,
    /// records nothing more. A peer without an entry costs one read and no write.
    pub fn clear(&self, peer: &str) {
        let now = self.now();
        let mut st = self.lock();
        self.refresh(&mut st, now);
        if st.table.contains_key(peer) {
            self.change(&mut st, now, peer, What::Reached);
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

/// One dial's view of the backoff.
pub struct StandbyDial {
    of: StandbyBackoff,
    peer: String,
    /// The peer's epoch once this dial started on a standby relay.
    epoch: Mutex<Option<u64>>,
}

impl std::fmt::Debug for StandbyDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyDial").finish_non_exhaustive()
    }
}

impl StandbyDial {
    fn epoch(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.epoch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether this dial may go to a standby relay now; `primary_offline` is whether a primary relay answered 4404. A
    /// yes is entered before the relay is dialed, so a clear in any process while it is under way finds it. It holds for
    /// every standby relay of the dial: a 4404 on one does not keep it from the next.
    pub(crate) fn start(&self, primary_offline: bool) -> bool {
        let mut epoch = self.epoch();
        if epoch.is_some() {
            return true;
        }
        let now = self.of.now();
        let mut st = self.of.lock();
        self.of.refresh(&mut st, now);
        if let Some(w) = st.table.get(&self.peer) {
            let holds = if primary_offline {
                w.secs
            } else {
                w.secs.min(STANDBY_OUTAGE_WAIT.as_secs())
            };
            if now < w.until.saturating_sub(w.secs).saturating_add(holds) {
                return false;
            }
        } else {
            let fresh = u64::from(rand::random::<u32>());
            self.of
                .change(&mut st, now, &self.peer, What::Dial { epoch: fresh });
        }
        *epoch = st.table.get(&self.peer).map(|w| w.epoch);
        true
    }

    /// A standby relay answered 4404.
    pub(crate) fn offline(&self) {
        let Some(epoch) = *self.epoch() else {
            return;
        };
        let now = self.of.now();
        let mut st = self.of.lock();
        self.of
            .change(&mut st, now, &self.peer, What::Offline { epoch });
    }

    /// The dial reached the peer: its handshake finished, on any path.
    pub fn reached(&self) {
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

    /// One dial that a standby relay answers 4404.
    fn offline(b: &StandbyBackoff, peer: &str) {
        let d = b.dial(peer);
        assert!(d.start(true));
        d.offline();
    }

    #[test]
    fn the_wait_doubles_from_a_minute_to_an_hour_across_restarts() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        for want in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
            let b = process(&clock, &disk);
            let d = b.dial("p");
            assert!(d.start(true), "the previous wait ended");
            d.offline();
            let restarted = process(&clock, &disk);
            assert_eq!(restarted.wait_left("p").as_secs(), want);
            clock.advance(Duration::from_secs(want) - SEC);
            assert!(!restarted.dial("p").start(true), "{want} s hold to the end");
            assert!(restarted.dial("other").start(true));
            clock.advance(SEC);
        }
    }

    #[test]
    fn a_primary_outage_shortens_the_wait_and_does_not_grow_it() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        offline(&b, "p");
        assert!(!b.dial("p").start(false));
        clock.advance(STANDBY_OUTAGE_WAIT);
        assert!(!b.dial("p").start(true));
        let d = b.dial("p");
        assert!(d.start(false));
        d.offline();
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT);
    }

    #[test]
    fn a_reached_peer_is_forgotten_and_a_dial_under_way_cannot_bring_it_back() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        let (first, late) = (b.dial("p"), b.dial("p"));
        assert!(first.start(true) && late.start(true));
        first.offline();
        assert!(first.start(true), "another standby relay of the same dial");
        first.offline();
        late.offline();
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT, "counted once");
        b.clear("p");
        assert!(disk.saved.lock().unwrap().is_empty());
        late.offline();
        assert_eq!(b.wait_left("p"), Duration::ZERO);
    }

    #[test]
    fn a_4404_older_than_a_clear_in_another_process_is_dropped() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let (daemon, command) = (process(&clock, &disk), process(&clock, &disk));
        // nothing was remembered when the peer came in: the command's dial under way still has to notice
        let old = command.dial("p");
        assert!(old.start(true));
        daemon.clear("p");
        old.offline();
        assert_eq!(daemon.wait_left("p"), Duration::ZERO);
        // and it does not end up in the entry of a dial that started after the clear
        let new = daemon.dial("p");
        assert!(new.start(true));
        old.offline();
        assert_eq!(command.wait_left("p"), Duration::ZERO);
        new.offline();
        assert_eq!(command.wait_left("p"), STANDBY_FIRST_WAIT);
    }

    #[test]
    fn a_clock_set_back_holds_a_peer_for_at_most_one_wait() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        clock.advance(Duration::from_secs(6 * 24 * 3600));
        offline(&process(&clock, &disk), "p");
        clock.rewind_wall(Duration::from_secs(5 * 24 * 3600));
        // A file that claims more than any wait is cut as well.
        disk.saved.lock().unwrap()[0].wait_secs = u64::MAX;
        assert_eq!(process(&clock, &disk).wait_left("p"), STANDBY_MAX_WAIT);
        clock.advance(STANDBY_MAX_WAIT);
        assert!(process(&clock, &disk).dial("p").start(true));
    }

    #[test]
    fn an_unwritable_store_leaves_the_wait_in_memory() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        disk.broken.store(true, std::sync::atomic::Ordering::SeqCst);
        offline(&b, "p");
        assert!(!b.dial("p").start(true));
        disk.broken
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // what another process saved meanwhile stays
        offline(&process(&clock, &disk), "other");
        offline(&b, "q");
        let saved = process(&clock, &disk);
        for peer in ["p", "q", "other"] {
            assert_eq!(saved.wait_left(peer), STANDBY_FIRST_WAIT, "{peer}");
        }
    }

    #[test]
    fn remembered_peers_are_bounded() {
        let (clock, disk) = (ManualClock::new(), Arc::new(Disk::default()));
        let b = process(&clock, &disk);
        for i in 0..=STANDBY_MAX_PEERS {
            offline(&b, &i.to_string());
            clock.advance(Duration::from_millis(10));
        }
        assert_eq!(disk.saved.lock().unwrap().len(), STANDBY_MAX_PEERS);
        assert!(!b.dial(&STANDBY_MAX_PEERS.to_string()).start(true));
    }
}
