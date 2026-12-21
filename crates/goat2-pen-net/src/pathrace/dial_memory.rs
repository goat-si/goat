//! Bounded per-`(peer_id, network_fingerprint)` winning direct candidate/port memory with 24h TTL
//! and deterministic clock injection (Go `pen/internal/pathrace/dial_memory.go`).

use crate::clock::SharedClock;
use crate::limits::{DIAL_MEMORY_MAX_ENTRIES, DIAL_MEMORY_TTL};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    peer_id: String,
    network_fingerprint: String,
}

#[derive(Debug, Clone)]
struct Entry {
    candidate: String,
    recorded_at: Instant,
}

struct Inner {
    clock: SharedClock,
    ttl: Duration,
    max_entries: usize,
    entries: HashMap<Key, Entry>,
    /// Front = LRU, back = MRU.
    order: VecDeque<Key>,
}

impl Inner {
    fn is_expired(&self, now: Instant, recorded_at: Instant) -> bool {
        now.saturating_duration_since(recorded_at) >= self.ttl
    }

    fn touch_mru(&mut self, key: &Key) {
        if let Some(pos) = self.order.iter().position(|k| k == key)
            && let Some(moved) = self.order.remove(pos)
        {
            self.order.push_back(moved);
        }
    }

    fn remove_key(&mut self, key: &Key) -> bool {
        if self.entries.remove(key).is_some() {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            true
        } else {
            false
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        let expired: Vec<Key> = self
            .entries
            .iter()
            .filter(|(_, e)| self.is_expired(now, e.recorded_at))
            .map(|(k, _)| k.clone())
            .collect();
        for k in expired {
            self.remove_key(&k);
        }
    }
}

/// Bounded per-`(peer_id, network_fingerprint)` cache of the last known working direct endpoint/port
/// with 24-hour TTL and LRU eviction.
#[derive(Clone)]
pub struct DialMemory {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for DialMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.lock();
        f.debug_struct("DialMemory")
            .field("len", &st.entries.len())
            .field("max_entries", &st.max_entries)
            .field("ttl", &st.ttl)
            .finish()
    }
}

impl DialMemory {
    /// Creates an empty `DialMemory` with default 24h TTL and [`DIAL_MEMORY_MAX_ENTRIES`] cap.
    pub fn new(clock: SharedClock) -> Self {
        Self::with_limits(clock, DIAL_MEMORY_TTL, DIAL_MEMORY_MAX_ENTRIES)
    }

    /// Creates an empty `DialMemory` with explicit TTL and entry cap.
    pub fn with_limits(clock: SharedClock, ttl: Duration, max_entries: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                clock,
                ttl,
                max_entries,
                entries: HashMap::new(),
                order: VecDeque::new(),
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records `candidate` as the winning direct endpoint for `(peer_id, network_fingerprint)`.
    /// Empty `peer_id` or `candidate` is ignored; existing keys update in place without evicting others.
    pub fn record(&self, peer_id: &str, network_fingerprint: &str, candidate: &str) {
        if peer_id.is_empty() || candidate.is_empty() {
            return;
        }
        let mut st = self.lock();
        if st.ttl.is_zero() || st.max_entries == 0 {
            return;
        }
        let now = st.clock.now();
        let key = Key {
            peer_id: peer_id.to_owned(),
            network_fingerprint: network_fingerprint.to_owned(),
        };
        if let Some(existing) = st.entries.get_mut(&key) {
            existing.candidate = candidate.to_owned();
            existing.recorded_at = now;
            st.touch_mru(&key);
            return;
        }
        if st.entries.len() >= st.max_entries {
            st.prune_expired(now);
        }
        while st.entries.len() >= st.max_entries {
            match st.order.pop_front() {
                Some(old) => {
                    st.entries.remove(&old);
                }
                None => break,
            }
        }
        st.entries.insert(
            key.clone(),
            Entry {
                candidate: candidate.to_owned(),
                recorded_at: now,
            },
        );
        st.order.push_back(key);
    }

    /// Returns the live remembered direct candidate for `(peer_id, network_fingerprint)`.
    /// Expired entries are lazily removed; live lookups promote LRU order without extending TTL.
    pub fn lookup(&self, peer_id: &str, network_fingerprint: &str) -> Option<String> {
        if peer_id.is_empty() {
            return None;
        }
        let mut st = self.lock();
        if st.ttl.is_zero() {
            return None;
        }
        let now = st.clock.now();
        let key = Key {
            peer_id: peer_id.to_owned(),
            network_fingerprint: network_fingerprint.to_owned(),
        };
        let (candidate, expired) = match st.entries.get(&key) {
            Some(e) => (e.candidate.clone(), st.is_expired(now, e.recorded_at)),
            None => return None,
        };
        if expired {
            st.remove_key(&key);
            return None;
        }
        st.touch_mru(&key);
        Some(candidate)
    }

    /// Deduplicates `direct` preserving order and moves the live remembered candidate for
    /// `(peer_id, network_fingerprint)` to index 0 if present in `direct`.
    /// Fallback candidates are never removed, and unadvertised candidates are never injected.
    pub fn order_candidates(
        &self,
        peer_id: &str,
        network_fingerprint: &str,
        direct: &[String],
    ) -> (Vec<String>, Option<String>) {
        let mut seen = HashSet::with_capacity(direct.len());
        let mut dedup = Vec::with_capacity(direct.len());
        for u in direct {
            if seen.insert(u.as_str()) {
                dedup.push(u.clone());
            }
        }
        let Some(remembered) = self.lookup(peer_id, network_fingerprint) else {
            return (dedup, None);
        };
        let Some(idx) = dedup.iter().position(|u| u == &remembered) else {
            return (dedup, None);
        };
        if idx == 0 {
            return (dedup, Some(remembered));
        }
        let mut ordered = Vec::with_capacity(dedup.len());
        ordered.push(dedup[idx].clone());
        ordered.extend_from_slice(&dedup[..idx]);
        ordered.extend_from_slice(&dedup[idx + 1..]);
        (ordered, Some(remembered))
    }

    /// Immediately removes the entry for `(peer_id, network_fingerprint)` iff its candidate matches.
    pub fn evict_on_failure(
        &self,
        peer_id: &str,
        network_fingerprint: &str,
        candidate: &str,
    ) -> bool {
        if peer_id.is_empty() || candidate.is_empty() {
            return false;
        }
        let mut st = self.lock();
        let key = Key {
            peer_id: peer_id.to_owned(),
            network_fingerprint: network_fingerprint.to_owned(),
        };
        let matches = st
            .entries
            .get(&key)
            .is_some_and(|e| e.candidate == candidate);
        if matches { st.remove_key(&key) } else { false }
    }

    /// Removes all remembered entries for `peer_id` across every network fingerprint.
    pub fn forget_peer(&self, peer_id: &str) {
        if peer_id.is_empty() {
            return;
        }
        let mut st = self.lock();
        let keys: Vec<Key> = st
            .entries
            .keys()
            .filter(|k| k.peer_id == peer_id)
            .cloned()
            .collect();
        for k in keys {
            st.remove_key(&k);
        }
    }

    /// Evicts every entry whose `network_fingerprint` does not match `active_fingerprint`.
    /// Returns the number of evicted entries.
    pub fn on_network_change(&self, active_fingerprint: &str) -> usize {
        let mut st = self.lock();
        let keys: Vec<Key> = st
            .entries
            .keys()
            .filter(|k| k.network_fingerprint != active_fingerprint)
            .cloned()
            .collect();
        let count = keys.len();
        for k in keys {
            st.remove_key(&k);
        }
        count
    }

    /// Removes every entry.
    pub fn forget_all(&self) {
        let mut st = self.lock();
        st.entries.clear();
        st.order.clear();
    }

    /// Number of entries currently stored.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether no entries are stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
