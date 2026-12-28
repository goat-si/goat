//! How long a machine that was offline (4404) on a standby relay is not looked for there again: 60 s, doubling to an
//! hour. The rules are those of the node (`goat2_pen_net::pathrace::standby_backoff`).
//!
//! The full wait holds while a primary relay answers 4404: the primary works and the machine is not there. When the
//! primaries themselves are down the machine may be moving to the standby relay right now, so only
//! [`STANDBY_OUTAGE_WAIT`] holds then.
//!
//! One process owns a phone's Pen files, so the entries in memory are the truth and every change replaces the file. A
//! machine is named by its node id, which is what a relay answers 4404 for and what the app forgets a machine by.

use super::direct_hints::write_file;
use super::offline_memory::OFFLINE_MAX_WAIT;
use crate::svc::Cancel;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The wait after a machine's first 4404 on a standby relay.
pub const STANDBY_FIRST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait.
pub const STANDBY_MAX_WAIT: Duration = Duration::from_secs(3600);
/// The wait that still holds while no primary relay answers.
pub const STANDBY_OUTAGE_WAIT: Duration = OFFLINE_MAX_WAIT;
/// Machines remembered. Past it the one whose wait ends first is forgotten.
pub const STANDBY_MAX_PEERS: usize = 512;
/// The file, beside the direct address file.
pub const STANDBY_OFFLINE_FILE: &str = "standby-offline.json";
/// Far more than [`STANDBY_MAX_PEERS`] entries take.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// How long an entry without an answer is kept: longer than any race.
const UNANSWERED_FOR: u64 = 60;

/// The wall clock the waits are measured on (they outlive a process, so no monotonic reading fits).
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// One saved wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandbyEntry {
    /// The machine's node id.
    pub peer: String,
    /// The current wait.
    pub wait_secs: u64,
    /// When the wait ends, Unix seconds.
    pub next_allowed_unix_secs: u64,
}

/// Where the waits are kept between runs of the app.
pub trait StandbyStore: Send + Sync {
    /// The saved waits (none when there are none or they cannot be read).
    fn load(&self) -> Vec<StandbyEntry>;
    /// Replaces the saved waits. False when it could not: the next change tries again.
    fn save(&self, entries: &[StandbyEntry]) -> bool;
}

#[derive(Default, Serialize, Deserialize)]
struct FileData {
    peers: Vec<StandbyEntry>,
}

/// The waits in one file, written whole and owner-only (0600 on Unix). No waits leave no file.
pub struct StandbyFile(PathBuf);

impl StandbyFile {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }
}

impl StandbyStore for StandbyFile {
    fn load(&self) -> Vec<StandbyEntry> {
        let mut raw = Vec::new();
        let read =
            std::fs::File::open(&self.0).and_then(|f| f.take(MAX_FILE_BYTES).read_to_end(&mut raw));
        if read.is_err() {
            return Vec::new();
        }
        serde_json::from_slice::<FileData>(&raw)
            .unwrap_or_default()
            .peers
    }

    fn save(&self, entries: &[StandbyEntry]) -> bool {
        if entries.is_empty() {
            return write_file(&self.0, None).is_ok();
        }
        let data = FileData {
            peers: entries.to_vec(),
        };
        serde_json::to_vec(&data).is_ok_and(|raw| write_file(&self.0, Some(&raw)).is_ok())
    }
}

#[derive(Debug, Clone, Copy)]
struct Wait {
    /// Names the dials this entry belongs to: a new one is drawn after each time the machine was reached.
    epoch: u64,
    /// 0 while the first dial of the epoch has no answer yet.
    secs: u64,
    until: u64,
}

/// Whether `w` still holds. Only its first part does while no primary answers.
fn holds(w: &Wait, now: u64, primary_offline: bool) -> bool {
    let part = if primary_offline {
        w.secs
    } else {
        w.secs.min(STANDBY_OUTAGE_WAIT.as_secs())
    };
    now < w.until.saturating_sub(w.secs).saturating_add(part)
}

#[derive(Default)]
struct State {
    waits: BTreeMap<String, Wait>,
    epochs: u64,
    store: Option<Arc<dyn StandbyStore>>,
    /// Set while a store is being read, and cancelled once its waits are here.
    loading: Option<Cancel>,
    /// Machines reached before a store was attached: its older waits for them are void.
    reached: BTreeSet<String>,
    /// Every machine was forgotten before a store was attached.
    wiped: bool,
    /// The store lacks a change.
    unsaved: bool,
}

impl State {
    /// Drops unanswered entries, and cuts every wait to end at most one wait from now: a clock set back would otherwise
    /// hold a machine for as long as it was set back.
    fn settle(&mut self, now: u64) {
        self.waits
            .retain(|_, w| w.secs > 0 || w.until.saturating_add(UNANSWERED_FOR) > now);
        for w in self.waits.values_mut() {
            let latest = now.saturating_add(w.secs);
            if w.until > latest {
                w.until = latest;
                self.unsaved = true;
            }
        }
    }

    fn insert(&mut self, peer: &str, secs: u64, until: u64) -> u64 {
        if self.waits.len() >= STANDBY_MAX_PEERS
            && let Some(first) = self
                .waits
                .iter()
                .min_by_key(|(_, w)| w.until)
                .map(|(p, _)| p.clone())
        {
            self.waits.remove(&first);
        }
        self.epochs += 1;
        let epoch = self.epochs;
        self.waits
            .insert(peer.to_owned(), Wait { epoch, secs, until });
        epoch
    }

    fn save(&mut self) {
        let Some(store) = self.store.as_ref().filter(|_| self.unsaved) else {
            return;
        };
        let entries: Vec<_> = self
            .waits
            .iter()
            .filter(|(_, w)| w.secs > 0)
            .map(|(peer, w)| StandbyEntry {
                peer: peer.clone(),
                wait_secs: w.secs,
                next_allowed_unix_secs: w.until,
            })
            .collect();
        self.unsaved = !store.save(&entries);
    }
}

/// The machines remembered by one process.
#[derive(Clone)]
pub struct StandbyBackoff {
    now: WallClock,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for StandbyBackoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyBackoff").finish_non_exhaustive()
    }
}

impl StandbyBackoff {
    /// Waits kept in memory until [`Self::attach`].
    pub fn new(now: WallClock) -> Self {
        Self {
            now,
            state: Arc::default(),
        }
    }

    /// The state with every wait bounded by the present clock, and that clock.
    fn settled(&self) -> (MutexGuard<'_, State>, u64) {
        let now = (self.now)()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.settle(now);
        st.save();
        (st, now)
    }

    /// Announces that a store is being read for [`Self::attach`], so a dial can wait for it.
    pub fn expect_store(&self) {
        self.settled().0.loading.get_or_insert_with(Cancel::new);
    }

    /// Takes over the waits `store` holds and saves every later change there. A wait this process started itself stays,
    /// and a dial that began before the store was read goes on under the saved wait.
    pub fn attach(&self, store: Arc<dyn StandbyStore>) {
        let mut saved = store.load();
        let (mut st, now) = self.settled();
        let wiped = std::mem::take(&mut st.wiped) && !saved.is_empty();
        if wiped {
            saved.clear();
        }
        let reached = std::mem::take(&mut st.reached);
        st.store = Some(store);
        st.unsaved = wiped
            || st.waits.values().any(|w| w.secs > 0)
            || saved.iter().any(|e| reached.contains(&e.peer));
        for e in saved.into_iter().take(STANDBY_MAX_PEERS) {
            if e.peer.is_empty() || reached.contains(&e.peer) {
                continue;
            }
            let secs = e
                .wait_secs
                .clamp(STANDBY_FIRST_WAIT.as_secs(), STANDBY_MAX_WAIT.as_secs());
            match st.waits.get_mut(&e.peer) {
                Some(w) if w.secs > 0 => {}
                Some(w) => (w.secs, w.until) = (secs, e.next_allowed_unix_secs),
                None => {
                    st.insert(&e.peer, secs, e.next_allowed_unix_secs);
                }
            }
        }
        st.settle(now);
        if let Some(loading) = st.loading.take() {
            loading.cancel();
        }
    }

    /// Starts one dial to `peer`.
    pub fn dial(&self, peer: &str) -> Arc<StandbyDial> {
        Arc::new(StandbyDial {
            of: self.clone(),
            peer: peer.to_owned(),
            epoch: Mutex::new(None),
        })
    }

    /// Forgets `peer`: it was reached, or the app forgot it. A dial already under way records nothing more.
    pub fn clear(&self, peer: &str) {
        let (mut st, _) = self.settled();
        if st.store.is_none() && st.reached.len() < STANDBY_MAX_PEERS {
            st.reached.insert(peer.to_owned());
        }
        if st.waits.remove(peer).is_some_and(|w| w.secs > 0) {
            st.unsaved = true;
        }
        st.save();
    }

    /// Forgets every machine.
    pub fn clear_all(&self) {
        let (mut st, _) = self.settled();
        st.wiped = st.store.is_none();
        st.waits.clear();
        st.unsaved = true;
        st.save();
    }

    /// The rest of `peer`'s wait.
    pub fn wait_left(&self, peer: &str) -> Duration {
        let (st, now) = self.settled();
        let until = st.waits.get(peer).map_or(0, |w| w.until);
        Duration::from_secs(until.saturating_sub(now))
    }
}

/// One dial's view of the backoff.
pub struct StandbyDial {
    of: StandbyBackoff,
    peer: String,
    /// The entry this dial went to a standby relay under.
    epoch: Mutex<Option<u64>>,
}

impl std::fmt::Debug for StandbyDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandbyDial").finish_non_exhaustive()
    }
}

impl StandbyDial {
    fn epoch(&self) -> MutexGuard<'_, Option<u64>> {
        self.epoch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Cancelled once no store is being read.
    pub fn loaded(&self) -> Cancel {
        self.of.settled().0.loading.clone().unwrap_or_else(|| {
            let loaded = Cancel::new();
            loaded.cancel();
            loaded
        })
    }

    /// Whether this dial may go to a standby relay now. `primary_offline` is whether a primary relay answered 4404. A yes
    /// holds for every standby relay of the dial: a 4404 on one does not keep it from the next.
    pub fn start(&self, primary_offline: bool) -> bool {
        let mut epoch = self.epoch();
        if epoch.is_some() {
            return true;
        }
        let (mut st, now) = self.of.settled();
        *epoch = match st.waits.get(&self.peer) {
            Some(w) if holds(w, now, primary_offline) => return false,
            Some(w) => Some(w.epoch),
            None => Some(st.insert(&self.peer, 0, now)),
        };
        true
    }

    /// A standby relay answered 4404.
    pub fn offline(&self) {
        let Some(epoch) = *self.epoch() else {
            return;
        };
        let (mut st, now) = self.of.settled();
        // Another epoch, or none: the machine was reached after this dial started.
        let Some(w) = st.waits.get_mut(&self.peer).filter(|w| w.epoch == epoch) else {
            return;
        };
        // The wait doubles once the previous one ended. An answer inside it (several standby relays or dials at once, or a
        // dial made while the primaries were down) starts the same wait again.
        if w.secs == 0 {
            w.secs = STANDBY_FIRST_WAIT.as_secs();
        } else if now >= w.until {
            w.secs = (w.secs * 2).min(STANDBY_MAX_WAIT.as_secs());
        }
        w.until = now.saturating_add(w.secs);
        st.unsaved = true;
        st.save();
    }

    /// The dial reached the machine: its handshake finished, on any path.
    pub fn reached(&self) {
        self.of.clear(&self.peer);
    }
}

#[cfg(test)]
#[path = "standby_backoff_tests.rs"]
mod tests;
