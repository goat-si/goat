//! Remembers relays that just answered 4404 (`close_code::OFFLINE`) for a member so repeated dials to
//! an offline member do not open a new DNS/TCP/TLS/WebSocket connection to every relay on every call.
//!
//! Ports `pen/internal/pathrace/offline_memory.go` (#7079):
//! - After two consecutive 4404s before message 2 on a relay, that relay counts as failed 4404 at
//!   once for 5 s, doubling per subsequent 4404 up to 30 s (bounded per dial by `max_wait`, e.g.
//!   1 s for `goat2-raft` streams).
//! - Direct candidates are never skipped.
//! - Cleared on inbound session, successful dial, view/uplink/relay changes, and basis changes; any
//!   dial started before a reset is marked stale and cannot write back to the memory.
//! - Expiry checks both wall clock (`Clock::wall`, counting sleep) and monotonic/awake clock
//!   (`Clock::now`, unaffected by wall-clock rollbacks); whichever says the wait is over ends it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use goat2_pen_proto::wire::{close_code, relay_key};

use crate::clock::SharedClock;

/// How long a relay's second 4404 in a row for a member is remembered; each further 4404 doubles
/// the wait up to [`OFFLINE_MAX_WAIT`].
pub const OFFLINE_FIRST_WAIT: Duration = Duration::from_secs(5);
/// Maximum wait a relay's 4404 is remembered.
pub const OFFLINE_MAX_WAIT: Duration = Duration::from_secs(30);
/// Consecutive 4404s required before remembering a relay as offline (a single 4404 can come from a
/// relay replacing a live member's uplink).
const OFFLINE_AFTER: u32 = 2;
/// Bounded map capacity (evicts the entry with the oldest `last` sequence).
const OFFLINE_MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OfflineKey {
    relay: String,
    node_id: String,
    noise_pub: String,
}

#[derive(Debug, Clone)]
struct OfflineEntry {
    streak: u32,
    last: u64,
    at_wall: SystemTime,
    at_mono: Instant,
    wait: Duration,
}

#[derive(Debug)]
struct DialEntry {
    node_id: String,
    noise_pub: String,
    max_wait: Duration,
    since: u64,
    stale: bool,
    relays: HashMap<OfflineKey, bool>,
}

#[derive(Debug, Default)]
struct OfflineState {
    entries: HashMap<OfflineKey, OfflineEntry>,
    dials: HashMap<u64, DialEntry>,
    next_dial_id: u64,
    counted: u64,
    basis: String,
}

impl OfflineState {
    fn reset(&mut self) {
        self.entries.clear();
        for dial in self.dials.values_mut() {
            dial.stale = true;
        }
    }

    fn make_room(&mut self) {
        if self.entries.len() < OFFLINE_MAX_ENTRIES {
            return;
        }
        if let Some(oldest) = self
            .entries
            .iter()
            .min_by_key(|(_, e)| e.last)
            .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
    }
}

/// Shared memory of relays that recently answered 4404 for a member.
#[derive(Clone)]
pub struct OfflineMemory {
    clock: SharedClock,
    state: Arc<Mutex<OfflineState>>,
}

impl std::fmt::Debug for OfflineMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineMemory").finish_non_exhaustive()
    }
}

impl OfflineMemory {
    pub fn new(clock: SharedClock) -> Self {
        Self {
            clock,
            state: Arc::new(Mutex::new(OfflineState::default())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OfflineState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts one dial's handle into this memory. When `basis` differs from the last dial's, all
    /// remembered entries are cleared first.
    pub fn dial(
        &self,
        node_id: &str,
        noise_pub: &str,
        max_wait: Duration,
        basis: &str,
    ) -> Arc<OfflineDial> {
        let mut st = self.lock();
        if basis != st.basis {
            st.reset();
            st.basis = basis.to_owned();
        }
        st.next_dial_id = st.next_dial_id.wrapping_add(1);
        let id = st.next_dial_id;
        let since = st.counted;
        st.dials.insert(
            id,
            DialEntry {
                node_id: node_id.to_owned(),
                noise_pub: noise_pub.to_owned(),
                max_wait,
                since,
                stale: false,
                relays: HashMap::new(),
            },
        );
        Arc::new(OfflineDial {
            mem: self.clone(),
            id,
        })
    }

    /// Forgets everything remembered and marks every in-flight dial stale.
    pub fn reset(&self) {
        self.lock().reset();
    }

    /// Forgets everything remembered for `noise_pub` and marks its in-flight dials stale.
    pub fn forget_peer(&self, noise_pub: &str) {
        let mut st = self.lock();
        st.entries.retain(|k, _| k.noise_pub != noise_pub);
        for dial in st.dials.values_mut() {
            if dial.noise_pub == noise_pub {
                dial.stale = true;
            }
        }
    }
}

/// One dial's handle into [`OfflineMemory`]. Dropping it ends the dial cleanly.
pub struct OfflineDial {
    mem: OfflineMemory,
    id: u64,
}

impl std::fmt::Debug for OfflineDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineDial").field("id", &self.id).finish()
    }
}

impl Drop for OfflineDial {
    fn drop(&mut self) {
        self.end();
    }
}

impl OfflineDial {
    /// Removes this dial from the memory so it records nothing further.
    pub fn end(&self) {
        let mut st = self.mem.lock();
        st.dials.remove(&self.id);
    }

    /// Reports whether every relay tried in this dial's race had two consecutive 4404s (either
    /// remembered or observed during this dial). False once reset or ended.
    pub fn all_relays_offline(&self) -> bool {
        let st = self.mem.lock();
        let Some(dial) = st.dials.get(&self.id) else {
            return false;
        };
        if dial.stale || dial.relays.is_empty() {
            return false;
        }
        dial.relays.values().all(|offline| *offline)
    }

    /// Counts `relay_url` as offline in this dial without a dial of its own (a standby relay still cooling down).
    pub(crate) fn assume_offline(&self, relay_url: &str) {
        let mut st = self.mem.lock();
        if let Some(dial) = st.dials.get_mut(&self.id) {
            let key = OfflineKey {
                relay: relay_key(relay_url),
                node_id: dial.node_id.clone(),
                noise_pub: dial.noise_pub.clone(),
            };
            dial.relays.insert(key, true);
        }
    }

    /// Checks whether `relay_url`'s remembered 4404 still holds for this dial, registering
    /// `relay_url` in this dial's relay set.
    pub fn is_offline(&self, relay_url: &str) -> bool {
        let mut st = self.mem.lock();
        let Some(dial) = st.dials.get_mut(&self.id) else {
            return false;
        };
        let key = OfflineKey {
            relay: relay_key(relay_url),
            node_id: dial.node_id.clone(),
            noise_pub: dial.noise_pub.clone(),
        };
        let max_wait = dial.max_wait;
        dial.relays.insert(key.clone(), false);
        let offline = st.entries.get(&key).is_some_and(|e| {
            let wait = e.wait.min(max_wait);
            if wait.is_zero() {
                return false;
            }
            let wall_ok = match self.mem.clock.wall().duration_since(e.at_wall) {
                Ok(age) => age < wait,
                Err(_) => false,
            };
            let mono_ok = self.mem.clock.now().saturating_duration_since(e.at_mono) < wait;
            wall_ok && mono_ok
        });
        if let Some(dial) = st.dials.get_mut(&self.id) {
            dial.relays.insert(key, offline);
        }
        offline
    }

    /// Records how `relay_url` ended before the member's message 2 (`code == 4404` for offline,
    /// any other code clears the entry).
    pub fn ended(&self, relay_url: &str, code: u16) {
        let mut st = self.mem.lock();
        let Some((node_id, noise_pub, since, stale)) = st
            .dials
            .get(&self.id)
            .map(|d| (d.node_id.clone(), d.noise_pub.clone(), d.since, d.stale))
        else {
            return;
        };
        let key = OfflineKey {
            relay: relay_key(relay_url),
            node_id,
            noise_pub,
        };
        if stale || st.entries.get(&key).is_some_and(|e| e.last > since) {
            return;
        }
        if code != close_code::OFFLINE {
            st.entries.remove(&key);
            return;
        }
        if !st.entries.contains_key(&key) {
            st.make_room();
        }
        st.counted = st.counted.wrapping_add(1);
        let counted = st.counted;
        let now_wall = self.mem.clock.wall();
        let now_mono = self.mem.clock.now();
        let entry = st.entries.entry(key.clone()).or_insert(OfflineEntry {
            streak: 0,
            last: 0,
            at_wall: now_wall,
            at_mono: now_mono,
            wait: Duration::ZERO,
        });
        entry.last = counted;
        entry.at_wall = now_wall;
        entry.at_mono = now_mono;
        entry.streak = entry.streak.saturating_add(1);
        let remembered = if entry.streak >= OFFLINE_AFTER {
            entry.wait = entry
                .wait
                .saturating_mul(2)
                .max(OFFLINE_FIRST_WAIT)
                .min(OFFLINE_MAX_WAIT);
            true
        } else {
            false
        };
        if remembered && let Some(dial) = st.dials.get_mut(&self.id) {
            dial.relays.insert(key, true);
        }
    }

    /// Records that the member's message 2 verified on `relay_url`.
    pub fn answered(&self, relay_url: &str) {
        let mut st = self.mem.lock();
        let Some((node_id, noise_pub)) = st
            .dials
            .get(&self.id)
            .map(|d| (d.node_id.clone(), d.noise_pub.clone()))
        else {
            return;
        };
        let key = OfflineKey {
            relay: relay_key(relay_url),
            node_id,
            noise_pub,
        };
        st.entries.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    #[test]
    fn remembers_after_two_4404s_doubles_to_30s_and_honors_max_wait_and_both_clocks() {
        let clock = ManualClock::new();
        let mem = OfflineMemory::new(clock.clone());
        let relay = "https://relay-a.example";

        // 1st 4404 does not yet remember.
        let d1 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(!d1.is_offline(relay));
        d1.ended(relay, close_code::OFFLINE);
        assert!(!d1.all_relays_offline());
        d1.end();

        // 2nd consecutive 4404 triggers 5 s wait.
        let d2 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(!d2.is_offline(relay));
        d2.ended(relay, close_code::OFFLINE);
        assert!(d2.all_relays_offline());
        d2.end();

        // Within 5 s: fast-fails for regular services, capped at 1 s for Raft.
        let d3 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(d3.is_offline(relay));
        assert!(d3.all_relays_offline());
        d3.end();

        clock.advance(Duration::from_secs(2));
        let d_raft = mem.dial("node-b", "pub-b", Duration::from_secs(1), "b1");
        assert!(!d_raft.is_offline(relay), "1 s Raft cap already elapsed");
        d_raft.end();

        let d_still = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(d_still.is_offline(relay), "5 s service wait still active");
        d_still.end();

        // Past 5 s -> expires; 3rd 4404 doubles wait to 10 s.
        clock.advance(Duration::from_secs(4));
        let d4 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(!d4.is_offline(relay));
        d4.ended(relay, close_code::OFFLINE);
        d4.end();

        clock.advance(Duration::from_secs(8));
        let d5 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(d5.is_offline(relay), "10 s wait still holds at 8 s");
        d5.end();

        // Basis change clears memory.
        let d_basis = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b2");
        assert!(!d_basis.is_offline(relay));
        d_basis.end();
    }

    #[test]
    fn stale_dial_cannot_write_after_forget_peer_or_reset() {
        let clock = ManualClock::new();
        let mem = OfflineMemory::new(clock.clone());
        let relay = "https://relay-a.example";

        let d1 = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        d1.is_offline(relay);
        d1.ended(relay, close_code::OFFLINE);
        d1.end();

        let in_flight = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        in_flight.is_offline(relay);
        mem.forget_peer("pub-b");
        in_flight.ended(relay, close_code::OFFLINE);
        assert!(!in_flight.all_relays_offline());
        in_flight.end();

        let after = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
        assert!(!after.is_offline(relay));
        after.end();
    }

    #[tokio::test]
    async fn race_with_offline_memory_fast_fails_relays_after_two_4404s_while_still_dialing_direct()
    {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use futures_util::future::BoxFuture;

        use crate::clock::Cancel;
        use crate::conn::{BoxConn, LinkError};
        use crate::pathrace::plan::RelayWinnerCache;
        use crate::pathrace::runtime::{PathDialer, Pending, Race, RaceError, StartError};

        struct DummyPending;
        impl Pending for DummyPending {
            type Secure = ();
            fn confirm(self) -> BoxFuture<'static, Result<(), StartError>> {
                Box::pin(async { Ok(()) })
            }
            fn abort(self, _: u16) -> BoxFuture<'static, ()> {
                Box::pin(async {})
            }
            fn close_secure((): (), _: u16) -> BoxFuture<'static, ()> {
                Box::pin(async {})
            }
        }

        struct OfflineDialer {
            relay_dials: AtomicUsize,
            direct_dials: AtomicUsize,
        }
        impl PathDialer for OfflineDialer {
            fn dial_relay(
                &self,
                _url: String,
                _node_id: String,
            ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
                self.relay_dials.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(LinkError::closed(close_code::OFFLINE)) })
            }
            fn dial_direct(
                &self,
                _url: String,
                _node_id: String,
            ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
                self.direct_dials.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(LinkError::Failed("refused".into())) })
            }
        }

        let clock = ManualClock::new();
        let mem = OfflineMemory::new(clock.clone());
        let dialer = Arc::new(OfflineDialer {
            relay_dials: AtomicUsize::new(0),
            direct_dials: AtomicUsize::new(0),
        });
        let start = Arc::new(
            |_: BoxConn| -> BoxFuture<'static, Result<DummyPending, StartError>> {
                Box::pin(async { Err(StartError::Other("unused".into())) })
            },
        );
        let direct = vec!["ws://192.0.2.1:9000".to_owned()];
        let relays = vec!["https://relay-a.example".to_owned()];

        for _ in 0..10 {
            let off = mem.dial("node-b", "pub-b", OFFLINE_MAX_WAIT, "b1");
            let mut race = Race::new(clock.clone(), RelayWinnerCache::new());
            race.offline = Some(Arc::clone(&off));
            let err = race
                .open(
                    dialer.clone(),
                    &direct,
                    &relays,
                    &[],
                    "node-b",
                    start.clone(),
                    &Cancel::new(),
                )
                .await
                .unwrap_err();
            assert!(matches!(err, RaceError::Start(s) if s.code() == close_code::OFFLINE));
            off.end();
        }
        assert_eq!(
            dialer.relay_dials.load(Ordering::SeqCst),
            2,
            "10 dials to an offline member must make at most 2 relay dials"
        );
        assert_eq!(
            dialer.direct_dials.load(Ordering::SeqCst),
            10,
            "direct candidates must still be dialed on every attempt"
        );
    }
}
