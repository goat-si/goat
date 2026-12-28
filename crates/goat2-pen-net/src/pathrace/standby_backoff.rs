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
    /// write. False when it could not, at once and with nothing changed: this runs on async threads, so it never waits
    /// for another writer.
    fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool;
}

/// The store of a process without a home.
#[derive(Default)]
struct InMemory(Mutex<Vec<StandbyEntry>>);

impl StandbyStore for InMemory {
    fn load(&self) -> Vec<StandbyEntry> {
        lock(&self.0).clone()
    }

    fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool {
        let mut held = lock(&self.0);
        *held = change(std::mem::take(&mut *held));
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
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
        .filter(|e| {
            e.wait_secs > 0 || e.next_allowed_unix_secs.saturating_add(UNANSWERED_FOR) > now
        })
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

/// Makes room for one more peer: the one whose wait ends first goes.
fn make_room<W>(t: &mut BTreeMap<String, W>, until: impl Fn(&W) -> u64) {
    if t.len() >= STANDBY_MAX_PEERS
        && let Some(first) = t
            .iter()
            .min_by_key(|(_, w)| until(w))
            .map(|(p, _)| p.clone())
    {
        t.remove(&first);
    }
}

/// Whether a wait of `secs` that ends at `until` still holds; only its first part does while no primary answers.
fn holds(secs: u64, until: u64, now: u64, primary_offline: bool) -> bool {
    let part = if primary_offline {
        secs
    } else {
        secs.min(STANDBY_OUTAGE_WAIT.as_secs())
    };
    now < until.saturating_sub(secs).saturating_add(part)
}

/// What one process knows beside the store. None of it is ever written over what another process saved.
#[derive(Default)]
struct Own {
    /// Peers that were offline while the store took no change, and until when: a single first wait, for this process.
    offline: BTreeMap<String, u64>,
    /// Peers reached while the store took no change, with the epoch they had: that entry, and no later one, still has to
    /// go.
    reached: BTreeMap<String, u64>,
    /// Counts the peers reached, for the dials the store does not know.
    clears: u64,
}

impl Own {
    fn drop_reached(&self, t: &mut Table) {
        for (peer, epoch) in &self.reached {
            if t.get(peer).is_some_and(|w| w.epoch == *epoch) {
                t.remove(peer);
            }
        }
    }
}

/// The remembered peers of one node.
#[derive(Clone)]
pub struct StandbyBackoff {
    now: WallClock,
    store: Arc<dyn StandbyStore>,
    own: Arc<Mutex<Own>>,
}

impl std::fmt::Debug for StandbyBackoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyBackoff").finish_non_exhaustive()
    }
}

impl StandbyBackoff {
    /// Entries kept in `store`, or in memory without one.
    pub fn new(now: WallClock, store: Option<Arc<dyn StandbyStore>>) -> Self {
        Self {
            now,
            store: store.unwrap_or_else(|| Arc::new(InMemory::default())),
            own: Arc::default(),
        }
    }

    fn now(&self) -> u64 {
        (self.now)()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// The store's entries. Those cut to the present clock are written back, or the same cut would be made on every
    /// read and the wait never end.
    fn read(&self, own: &mut Own, now: u64) -> Table {
        let read = self.store.load();
        let mut t = table(read.clone(), now);
        let cut = read.iter().any(|e| {
            t.get(&e.peer)
                .is_some_and(|w| w.until < e.next_allowed_unix_secs)
        });
        if (cut || !own.reached.is_empty())
            && let Some(written) = self.write(own, now, |_| {})
        {
            return written;
        }
        own.drop_reached(&mut t);
        t
    }

    /// Changes the store's entries; none when it takes no change now.
    fn write(&self, own: &mut Own, now: u64, change: impl Fn(&mut Table)) -> Option<Table> {
        let mut next = None;
        let saved = self.store.update(&mut |read| {
            let mut t = table(read, now);
            own.drop_reached(&mut t);
            change(&mut t);
            let out = entries(&t);
            next = Some(t);
            out
        });
        if !saved {
            return None;
        }
        own.reached.clear();
        next
    }

    /// Starts one dial to `peer` (its Noise key, base64url).
    pub fn dial(&self, peer: &str) -> Arc<StandbyDial> {
        Arc::new(StandbyDial {
            of: self.clone(),
            peer: peer.to_owned(),
            started: Mutex::new(None),
        })
    }

    /// Forgets `peer`: it reached this node, or this node reached it. A dial already under way, in any process,
    /// records nothing more. A peer without an entry costs one read and no write.
    pub fn clear(&self, peer: &str) {
        let now = self.now();
        let mut own = lock(&self.own);
        own.clears = own.clears.wrapping_add(1);
        own.offline.remove(peer);
        if let Some(w) = self.read(&mut own, now).get(peer) {
            own.reached.insert(peer.to_owned(), w.epoch);
            self.write(&mut own, now, |_| {});
        }
    }

    /// The rest of `peer`'s wait.
    pub fn wait_left(&self, peer: &str) -> Duration {
        let now = self.now();
        let mut own = lock(&self.own);
        let saved = self.read(&mut own, now).get(peer).map_or(0, |w| w.until);
        let until = own.offline.get(peer).map_or(saved, |u| saved.max(*u));
        Duration::from_secs(until.saturating_sub(now))
    }
}

/// How a dial went to the standby relays.
#[derive(Debug, Clone, Copy)]
struct Started {
    /// The peer's epoch in the store; none when the store did not take the dial, whose 4404 then stays in this process.
    epoch: Option<u64>,
    /// [`Own::clears`] at the start.
    clears: u64,
}

/// One dial's view of the backoff.
pub struct StandbyDial {
    of: StandbyBackoff,
    peer: String,
    started: Mutex<Option<Started>>,
}

impl std::fmt::Debug for StandbyDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyDial").finish_non_exhaustive()
    }
}

impl StandbyDial {
    /// Whether this dial may go to a standby relay now; `primary_offline` is whether a primary relay answered 4404. A
    /// yes is saved before the relay is dialed, so a clear in any process while it is under way finds it. It holds for
    /// every standby relay of the dial: a 4404 on one does not keep it from the next.
    pub(crate) fn start(&self, primary_offline: bool) -> bool {
        let mut started = lock(&self.started);
        if started.is_some() {
            return true;
        }
        let now = self.of.now();
        let mut own = lock(&self.of.own);
        let first = STANDBY_FIRST_WAIT.as_secs();
        if let Some(until) = own.offline.get_mut(&self.peer) {
            *until = (*until).min(now.saturating_add(first));
            if holds(first, *until, now, primary_offline) {
                return false;
            }
        }
        let epoch = match self.of.read(&mut own, now).get(&self.peer) {
            Some(w) if holds(w.secs, w.until, now, primary_offline) => return false,
            Some(w) => Some(w.epoch),
            None => {
                let epoch = rand::random::<u64>() >> 11;
                let saved = self.of.write(&mut own, now, |t| {
                    if !t.contains_key(&self.peer) {
                        make_room(t, |w| w.until);
                        let wait = Wait {
                            epoch,
                            secs: 0,
                            until: now,
                        };
                        t.insert(self.peer.clone(), wait);
                    }
                });
                saved.and_then(|t| t.get(&self.peer).map(|w| w.epoch))
            }
        };
        *started = Some(Started {
            epoch,
            clears: own.clears,
        });
        true
    }

    /// A standby relay answered 4404.
    pub(crate) fn offline(&self) {
        let Some(started) = *lock(&self.started) else {
            return;
        };
        let now = self.of.now();
        let mut own = lock(&self.of.own);
        if let Some(epoch) = started.epoch {
            // Another epoch, or none: the peer was reached after this dial started, here or in another process.
            let saved = self.of.write(&mut own, now, |t| {
                if let Some(w) = t.get_mut(&self.peer).filter(|w| w.epoch == epoch) {
                    // The wait doubles once the previous one ended. An answer inside it (several standby relays or
                    // dials at once, or a dial made while the primaries were down) starts the same wait again.
                    if w.secs == 0 {
                        w.secs = STANDBY_FIRST_WAIT.as_secs();
                    } else if now >= w.until {
                        w.secs = (w.secs * 2).min(STANDBY_MAX_WAIT.as_secs());
                    }
                    w.until = now.saturating_add(w.secs);
                }
            });
            if saved.is_some() {
                return;
            }
        }
        if own.clears == started.clears {
            make_room(&mut own.offline, |until| *until);
            let until = now.saturating_add(STANDBY_FIRST_WAIT.as_secs());
            own.offline.insert(self.peer.clone(), until);
        }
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

    type Saved = Arc<Mutex<Vec<StandbyEntry>>>;

    /// One process's view of the file: `blocked` while another process holds the lock, or the disk takes no write.
    struct Disk {
        saved: Saved,
        blocked: Arc<std::sync::atomic::AtomicBool>,
    }

    impl StandbyStore for Disk {
        fn load(&self) -> Vec<StandbyEntry> {
            self.saved.lock().unwrap().clone()
        }
        fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool {
            if self.blocked.load(std::sync::atomic::Ordering::SeqCst) {
                return false;
            }
            let mut s = self.saved.lock().unwrap();
            *s = change(s.clone());
            true
        }
    }

    /// A process on `disk` and the switch that blocks its writes: a new one is a restart.
    fn blockable(
        clock: &Arc<ManualClock>,
        disk: &Saved,
    ) -> (StandbyBackoff, impl Fn(bool) + use<>) {
        let (c, blocked) = (Arc::clone(clock), Arc::default());
        let store = Disk {
            saved: Arc::clone(disk),
            blocked: Arc::clone(&blocked),
        };
        let b = StandbyBackoff::new(Arc::new(move || c.wall()), Some(Arc::new(store)));
        let switch = move |on| blocked.store(on, std::sync::atomic::Ordering::SeqCst);
        (b, switch)
    }

    fn process(clock: &Arc<ManualClock>, disk: &Saved) -> StandbyBackoff {
        blockable(clock, disk).0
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
        let (clock, disk) = (ManualClock::new(), Saved::default());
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
        let (clock, disk) = (ManualClock::new(), Saved::default());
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
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let b = process(&clock, &disk);
        let (first, late) = (b.dial("p"), b.dial("p"));
        assert!(first.start(true) && late.start(true));
        first.offline();
        assert!(first.start(true), "another standby relay of the same dial");
        first.offline();
        late.offline();
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT, "counted once");
        b.clear("p");
        assert!(disk.lock().unwrap().is_empty());
        late.offline();
        assert_eq!(b.wait_left("p"), Duration::ZERO);
    }

    #[test]
    fn a_4404_older_than_a_clear_in_another_process_is_dropped() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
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
        let (clock, disk) = (ManualClock::new(), Saved::default());
        clock.advance(Duration::from_secs(6 * 24 * 3600));
        offline(&process(&clock, &disk), "p");
        clock.rewind_wall(Duration::from_secs(5 * 24 * 3600));
        // A file that claims more than any wait is cut as well.
        disk.lock().unwrap()[0].wait_secs = u64::MAX;
        assert_eq!(process(&clock, &disk).wait_left("p"), STANDBY_MAX_WAIT);
        clock.advance(STANDBY_MAX_WAIT);
        assert!(process(&clock, &disk).dial("p").start(true));
    }

    #[test]
    fn a_blocked_store_leaves_a_first_wait_to_this_process_and_the_file_to_the_others() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let (b, block) = blockable(&clock, &disk);
        block(true);
        offline(&b, "p");
        assert!(!b.dial("p").start(true));
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT);
        block(false);
        offline(&b, "q");
        let other = process(&clock, &disk);
        assert_eq!(other.wait_left("q"), STANDBY_FIRST_WAIT);
        assert_eq!(other.wait_left("p"), Duration::ZERO, "never written later");
        clock.advance(STANDBY_FIRST_WAIT);
        assert!(b.dial("p").start(true));
        b.clear("p");
        assert_eq!(b.wait_left("p"), Duration::ZERO);
    }

    #[test]
    fn a_dial_the_store_did_not_take_never_undoes_a_clear_in_another_process() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let (a, block) = blockable(&clock, &disk);
        let b = process(&clock, &disk);
        block(true);
        let dial = a.dial("p");
        assert!(dial.start(true));
        b.clear("p");
        block(false);
        dial.offline();
        offline(&a, "q");
        assert_eq!(b.wait_left("p"), Duration::ZERO);
        // in its own process the clear counts as well
        block(true);
        let dial = a.dial("r");
        assert!(dial.start(true));
        a.clear("r");
        dial.offline();
        assert_eq!(a.wait_left("r"), Duration::ZERO);
    }

    #[test]
    fn a_clear_the_store_did_not_take_removes_the_entry_it_saw_and_no_later_one() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let (a, block) = blockable(&clock, &disk);
        let b = process(&clock, &disk);
        for peer in ["p", "q"] {
            offline(&b, peer);
        }
        block(true);
        a.clear("p");
        a.clear("q");
        assert!(a.dial("p").start(true), "reached: nothing holds here");
        // the other process reaches p too, and then finds it offline again
        b.clear("p");
        offline(&b, "p");
        block(false);
        assert_eq!(a.wait_left("p"), STANDBY_FIRST_WAIT);
        assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT);
        assert_eq!(
            b.wait_left("q"),
            Duration::ZERO,
            "the late clear still lands"
        );
    }

    #[test]
    fn a_dial_without_an_answer_leaves_no_lasting_entry() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let b = process(&clock, &disk);
        assert!(b.dial("p").start(true));
        let first = disk.lock().unwrap()[0].epoch;
        assert!(b.dial("p").start(true), "it holds nobody back");
        clock.advance(Duration::from_secs(UNANSWERED_FOR));
        assert!(b.dial("p").start(true));
        let saved = disk.lock().unwrap().clone();
        assert!(saved.len() == 1 && saved[0].epoch != first);
    }

    #[test]
    fn remembered_peers_are_bounded() {
        let (clock, disk) = (ManualClock::new(), Saved::default());
        let b = process(&clock, &disk);
        for i in 0..=STANDBY_MAX_PEERS {
            offline(&b, &i.to_string());
            clock.advance(Duration::from_millis(10));
        }
        assert_eq!(disk.lock().unwrap().len(), STANDBY_MAX_PEERS);
        assert!(!b.dial(&STANDBY_MAX_PEERS.to_string()).start(true));
    }
}
