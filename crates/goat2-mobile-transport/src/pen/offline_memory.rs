//! Remembers relays that just answered 4404 for a machine, so repeated dials to a machine that is off open no new
//! connection to every relay each time. The rules are those of the node (`goat2_pen_net::pathrace::offline_memory`):
//!
//! - after two 4404s in a row a relay counts as failed 4404 at once for 5 s, doubling with each further 4404 up to 30 s;
//! - direct candidates are never skipped;
//! - a dial that reaches the machine, a network path change and forgetting the machine clear it, and a dial started
//!   before that writes nothing back;
//! - the wait ends on the wall clock (which counts device sleep) or on the monotonic one, whichever is first.

use super::standby_backoff::WallClock;
use super::wire::{close_code, relay_key};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

/// How long a relay's second 4404 in a row is remembered.
pub const OFFLINE_FIRST_WAIT: Duration = Duration::from_secs(5);
/// The longest a relay's 4404 is remembered.
pub const OFFLINE_MAX_WAIT: Duration = Duration::from_secs(30);
/// 4404s in a row before a relay is remembered (one can come from a relay replacing a live machine's uplink).
const OFFLINE_AFTER: u32 = 2;
const OFFLINE_MAX_ENTRIES: usize = 4096;

/// A relay and the node id it answered for.
type Key = (String, String);

#[derive(Clone, Copy)]
struct Entry {
    streak: u32,
    last: u64,
    at_wall: SystemTime,
    at_mono: Instant,
    wait: Duration,
}

struct Dial {
    node_id: String,
    since: u64,
    stale: bool,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    dials: HashMap<u64, Dial>,
    next_dial: u64,
    counted: u64,
    /// The network path generation the entries belong to.
    generation: u64,
}

impl State {
    fn forget(&mut self, matches: impl Fn(&str) -> bool) {
        self.entries.retain(|(_, node), _| !matches(node));
        for d in self.dials.values_mut().filter(|d| matches(&d.node_id)) {
            d.stale = true;
        }
    }
}

/// The relays that just answered 4404, by machine.
#[derive(Clone)]
pub struct OfflineMemory {
    wall: WallClock,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for OfflineMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineMemory").finish_non_exhaustive()
    }
}

impl OfflineMemory {
    pub fn new(wall: WallClock) -> Self {
        Self {
            wall,
            state: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts one dial to `node_id` on the network path `generation`. The first dial of a newer path forgets everything.
    pub fn dial(&self, node_id: &str, generation: u64) -> OfflineDial {
        let mut st = self.lock();
        if generation > st.generation {
            st.forget(|_| true);
            st.generation = generation;
        }
        st.next_dial += 1;
        let id = st.next_dial;
        let dial = Dial {
            node_id: node_id.to_owned(),
            since: st.counted,
            stale: generation < st.generation,
        };
        st.dials.insert(id, dial);
        OfflineDial {
            of: self.clone(),
            id,
        }
    }

    /// Forgets `node_id`. Its dials under way record nothing more.
    pub fn forget_node(&self, node_id: &str) {
        self.lock().forget(|n| n == node_id);
    }

    /// Forgets every machine.
    pub fn forget_all(&self) {
        self.lock().forget(|_| true);
    }
}

/// One dial's handle. Dropping it ends the dial.
pub struct OfflineDial {
    of: OfflineMemory,
    id: u64,
}

impl Drop for OfflineDial {
    fn drop(&mut self) {
        self.of.lock().dials.remove(&self.id);
    }
}

impl OfflineDial {
    /// Whether `relay`'s remembered 4404 still holds.
    pub fn is_offline(&self, relay: &str) -> bool {
        let st = self.of.lock();
        let Some(dial) = st.dials.get(&self.id).filter(|d| !d.stale) else {
            return false;
        };
        st.entries
            .get(&(relay_key(relay), dial.node_id.clone()))
            .is_some_and(|e| {
                let wall = (self.of.wall)().duration_since(e.at_wall);
                wall.is_ok_and(|age| age < e.wait) && e.at_mono.elapsed() < e.wait
            })
    }

    /// `relay` ended this dial before the machine's message 2, with `code` (0 when it had none).
    pub fn ended(&self, relay: &str, code: u16) {
        let mut st = self.of.lock();
        let Some(dial) = st.dials.get(&self.id).filter(|d| !d.stale) else {
            return;
        };
        let (key, since) = ((relay_key(relay), dial.node_id.clone()), dial.since);
        let known = st.entries.get(&key).copied();
        if known.is_some_and(|e| e.last > since) {
            // A dial that started later already counted.
            return;
        }
        if code != close_code::OFFLINE {
            st.entries.remove(&key);
            return;
        }
        if known.is_none()
            && st.entries.len() >= OFFLINE_MAX_ENTRIES
            && let Some(oldest) = st
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last)
                .map(|(k, _)| k.clone())
        {
            st.entries.remove(&oldest);
        }
        st.counted += 1;
        let (streak, wait) = known.map_or((1, Duration::ZERO), |e| (e.streak + 1, e.wait));
        let entry = Entry {
            streak,
            last: st.counted,
            at_wall: (self.of.wall)(),
            at_mono: Instant::now(),
            wait: if streak >= OFFLINE_AFTER {
                (wait * 2).clamp(OFFLINE_FIRST_WAIT, OFFLINE_MAX_WAIT)
            } else {
                Duration::ZERO
            },
        };
        st.entries.insert(key, entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "https://relay.example";

    fn memory() -> OfflineMemory {
        let start = Instant::now();
        OfflineMemory::new(Arc::new(move || SystemTime::UNIX_EPOCH + start.elapsed()))
    }

    fn answers(m: &OfflineMemory, node: &str, code: u16) {
        m.dial(node, 0).ended(R, code);
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_4404_is_remembered_for_5_s_doubling_to_30() {
        let m = memory();
        answers(&m, "n", close_code::OFFLINE);
        assert!(!m.dial("n", 0).is_offline(R));
        for want in [5, 10, 20, 30, 30] {
            answers(&m, "n", close_code::OFFLINE);
            tokio::time::advance(Duration::from_secs(want) - Duration::from_millis(1)).await;
            assert!(m.dial("n", 0).is_offline("wss://RELAY.example:443/"));
            assert!(!m.dial("other", 0).is_offline(R));
            tokio::time::advance(Duration::from_millis(1)).await;
            assert!(!m.dial("n", 0).is_offline(R), "{want} s passed");
        }
        answers(&m, "n", 0);
        answers(&m, "n", close_code::OFFLINE);
        assert!(!m.dial("n", 0).is_offline(R), "another failure ends a row");
    }

    #[tokio::test(start_paused = true)]
    async fn a_reached_machine_and_a_new_network_path_forget_and_fence_older_dials() {
        let m = memory();
        for forget in [(|m| m.forget_node("n")) as fn(&OfflineMemory), |m| {
            drop(m.dial("x", 1))
        }] {
            answers(&m, "n", close_code::OFFLINE);
            let late = m.dial("n", 0);
            forget(&m);
            late.ended(R, close_code::OFFLINE);
            late.ended(R, close_code::OFFLINE);
            assert!(!m.dial("n", 1).is_offline(R));
        }
    }
}
