//! The discovered-peer cache (`pen/internal/mdns/discovery.go:340-590`): keyed by node id (else instance), bounded,
//! mesh-filtered at insert time, TTLs clamped to 240 s, and an RFC 6762 §10.1 one-second hold after a goodbye.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use super::record::{
    MAX_ADDRS_PER_PEER, MAX_CACHED_PEERS, MAX_CAPS_PER_PEER, MAX_TTL, Record, is_valid_peer_addr,
};
use super::wire::{MAX_TXT_BYTES, MAX_TXT_RECORDS};
use crate::directaddrs::go_to_lower;

/// The hold before a record that received a TTL 0 goodbye is evicted (RFC 6762 §10.1).
pub const GOODBYE_HOLD: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
struct Entry {
    rec: Record,
    expires_at: Instant,
    goodbye_pending: bool,
}

#[derive(Debug, Default)]
struct Inner {
    entries: HashMap<String, Entry>,
    mesh_filter: String,
    requery_needed: bool,
}

/// The peer cache. Every method takes the time explicitly, so tests drive it without sleeping.
#[derive(Debug, Default)]
pub struct Cache {
    inner: Mutex<Inner>,
}

fn cache_key(rec: &Record) -> Option<String> {
    let node = rec.node_id.trim();
    if !node.is_empty() {
        return Some(format!("node:{}", go_to_lower(node)));
    }
    let inst = rec.instance.trim();
    if !inst.is_empty() {
        return Some(format!("inst:{}", go_to_lower(inst)));
    }
    None
}

/// The record as stored: valid unique addresses (at most 8), trimmed caps (at most 16), TXT within the caps in key
/// order. The flag is set when the record had addresses and none survived (`discovery.go:395`).
fn sanitize(rec: &Record) -> (Record, bool) {
    let mut out = rec.clone();
    let had_addrs = !rec.addresses.is_empty();
    if had_addrs {
        let mut filtered = Vec::with_capacity(rec.addresses.len().min(MAX_ADDRS_PER_PEER));
        for a in &rec.addresses {
            if filtered.len() >= MAX_ADDRS_PER_PEER {
                break;
            }
            let a = a.to_canonical();
            if is_valid_peer_addr(a) && !filtered.contains(&a) {
                filtered.push(a);
            }
        }
        out.addresses = filtered;
    }
    out.caps = out
        .caps
        .iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .take(MAX_CAPS_PER_PEER)
        .map(str::to_owned)
        .collect();
    let mut capped = BTreeMap::new();
    let mut total = 0;
    for (k, v) in out.txt.iter().filter(|(k, _)| !k.is_empty()) {
        if capped.len() >= MAX_TXT_RECORDS {
            break;
        }
        let len = k.len() + v.len() + usize::from(!v.is_empty());
        if total + len > MAX_TXT_BYTES {
            continue;
        }
        capped.insert(k.clone(), v.clone());
        total += len;
    }
    out.txt = capped;
    let all_invalid = had_addrs && out.addresses.is_empty();
    (out, all_invalid)
}

impl Inner {
    fn prune(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, e| now < e.expires_at);
        before - self.entries.len()
    }
}

impl Cache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty cache that admits only records of mesh_id.
    pub fn with_mesh_filter(mesh_id: &str) -> Self {
        let cache = Self::default();
        cache.lock().mesh_filter = mesh_id.to_owned();
        cache
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the insert-time mesh filter; a non-empty one prunes the entries of other meshes at once.
    pub fn set_mesh_filter(&self, mesh_id: &str) {
        let mut g = self.lock();
        g.mesh_filter = mesh_id.to_owned();
        if !mesh_id.is_empty() {
            g.entries.retain(|_, e| e.rec.mesh_id == mesh_id);
        }
    }

    /// Inserts or updates a record, or, for TTL 0, puts an existing entry into the one-second goodbye hold. Returns
    /// whether the cache changed (`discovery.go:470`).
    pub fn upsert(&self, rec: &Record, now: Instant) -> bool {
        let Some(key) = cache_key(rec) else {
            return false;
        };
        let mut g = self.lock();
        if rec.ttl == 0 {
            if !g.mesh_filter.is_empty() && !rec.mesh_id.is_empty() && rec.mesh_id != g.mesh_filter
            {
                return false;
            }
            g.prune(now);
            let Some(existing) = g.entries.get_mut(&key) else {
                return false;
            };
            if !rec.mesh_id.is_empty()
                && !existing.rec.mesh_id.is_empty()
                && rec.mesh_id != existing.rec.mesh_id
            {
                return false;
            }
            let hold = now + GOODBYE_HOLD;
            let shortened = hold < existing.expires_at;
            if shortened {
                existing.expires_at = hold;
            }
            let changed = !existing.goodbye_pending || shortened;
            existing.goodbye_pending = true;
            if changed {
                g.requery_needed = true;
            }
            return changed;
        }

        let (mut next, all_invalid) = sanitize(rec);
        if all_invalid {
            return false;
        }
        next.ttl = next.ttl.min(MAX_TTL);
        // Mesh filtering before the capacity check, so a flood from another mesh cannot fill the table.
        if !g.mesh_filter.is_empty() && next.mesh_id != g.mesh_filter {
            return false;
        }
        g.prune(now);
        // An update without a node id never overwrites or shadows a node-keyed peer that owns the same instance.
        if key.starts_with("inst:") {
            let inst = go_to_lower(next.instance.trim());
            if g.entries
                .iter()
                .any(|(k, e)| k.starts_with("node:") && go_to_lower(e.rec.instance.trim()) == inst)
            {
                return false;
            }
        }
        if let Some(existing) = g.entries.get(&key) {
            let old = &existing.rec;
            if key.starts_with("node:")
                && !old.mesh_id.is_empty()
                && !next.mesh_id.is_empty()
                && next.mesh_id != old.mesh_id
            {
                return false;
            }
            if next.instance.is_empty() {
                next.instance = old.instance.clone();
            }
            if next.host_name.is_empty() {
                next.host_name = old.host_name.clone();
            }
            if next.port == 0 {
                next.port = old.port;
            }
            if next.node_id.is_empty() {
                next.node_id = old.node_id.clone();
            }
            if next.mesh_id.is_empty() {
                next.mesh_id = old.mesh_id.clone();
            }
            if next.version.is_empty() {
                next.version = old.version.clone();
            }
            if next.addresses.is_empty() && !old.addresses.is_empty() {
                next.addresses = old.addresses.clone();
            }
        } else if g.entries.len() >= MAX_CACHED_PEERS {
            return false;
        }
        next.observed_at = Some(now);
        let expires_at = now + Duration::from_secs(u64::from(next.ttl));
        g.entries.insert(
            key,
            Entry {
                rec: next,
                expires_at,
                goodbye_pending: false,
            },
        );
        true
    }

    /// Whether a goodbye put an entry into the hold since the last call; clears the flag.
    pub fn take_requery_needed(&self) -> bool {
        std::mem::take(&mut self.lock().requery_needed)
    }

    /// Removes the entries whose expiry is at or before now; returns how many.
    pub fn prune(&self, now: Instant) -> usize {
        self.lock().prune(now)
    }

    /// Prunes, then returns the live peers (only mesh_filter's when it is non-empty), sorted by instance then node id.
    pub fn peers(&self, now: Instant, mesh_filter: &str) -> Vec<Record> {
        let mut g = self.lock();
        g.prune(now);
        let mut out: Vec<Record> = g
            .entries
            .values()
            .filter(|e| mesh_filter.is_empty() || e.rec.mesh_id == mesh_filter)
            .map(|e| e.rec.clone())
            .collect();
        out.sort_by(|a, b| {
            a.instance
                .cmp(&b.instance)
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
        out
    }

    /// The number of entries, without pruning.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }
}
