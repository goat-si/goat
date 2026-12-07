//! Host-wide byte budget for idle live thread rings (PERF-P1-03).
//!
//! Every thread that was watched or ran gets a [LiveThread]: a `broadcast` ring of
//! [LIVE_RING_CAPACITY] slots that tokio allocates whole when the channel is made. Before this
//! budget an entry stayed until the thread was deleted, so a long-lived host kept one ring per
//! thread it had ever shown or run.
//!
//! Tiers:
//! - **hot**: someone watches it (a receiver is alive) or a run uses it (streaming text, running
//!   items, or ended streams of the current run). Never evicted.
//! - **warm**: idle (none of the above), kept while the idle entries fit in the budget.
//! - **cold**: evicted, oldest use first. The next watch or run event makes a fresh entry.
//!
//! An idle entry equals a fresh [super::new_live] entry apart from its ring, and a ring without
//! receivers holds nothing (tokio drops a value sent with no receiver). Evicting it therefore
//! loses no state: a subscriber that comes back gets the same snapshot (no streams) from a new
//! entry, and the thread's lines come from the store as before.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::ThreadId;

use super::{LiveThread, ThreadLive};

/// Slots in each thread's live ring (lag detection is based on it; unchanged by the budget).
pub(super) const LIVE_RING_CAPACITY: usize = 1024;

/// Default bytes of idle live rings a host keeps ([super::HostOptions::live_idle_budget_bytes]):
/// about 85 rings (96 KiB each) stay warm.
pub const LIVE_IDLE_BUDGET_BYTES: u64 = 8 * 1024 * 1024;

/// Orders uses of live entries host-wide (least recently used idle entry goes first).
static LIVE_USES: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_use() -> u64 {
    LIVE_USES.fetch_add(1, Ordering::Relaxed)
}

/// Bytes tokio allocates for one ring: `Box<[Mutex<Slot<ThreadLive>>]>` with
/// `Slot { rem: usize, pos: u64, val: Option<ThreadLive> }` (tokio 1.x `sync/broadcast.rs`).
pub(super) const fn ring_bytes() -> u64 {
    (LIVE_RING_CAPACITY * std::mem::size_of::<std::sync::Mutex<(usize, u64, Option<ThreadLive>)>>())
        as u64
}

/// Whether the entry must stay (see the module doc).
pub(super) fn is_hot(entry: &LiveThread) -> bool {
    entry.tx.receiver_count() > 0
        || !entry.streaming.is_empty()
        || !entry.running_items.is_empty()
        || !entry.ended.is_empty()
}

/// What one entry holds: its ring plus the text and items a run keeps in it.
pub(super) fn entry_bytes(entry: &LiveThread) -> u64 {
    let streams: usize = entry
        .streaming
        .iter()
        .map(|s| std::mem::size_of_val(s) + s.text.capacity())
        .sum();
    let items = entry.running_items.len() * std::mem::size_of::<(goat2_contracts::ItemId, usize)>();
    ring_bytes() + streams as u64 + items as u64
}

/// The live map by tier, for tests and the devlog measurements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveResidency {
    pub hot_entries: usize,
    pub hot_bytes: u64,
    pub idle_entries: usize,
    pub idle_bytes: u64,
}

pub(super) fn residency(live: &HashMap<ThreadId, LiveThread>) -> LiveResidency {
    let mut out = LiveResidency::default();
    for entry in live.values() {
        if is_hot(entry) {
            out.hot_entries += 1;
            out.hot_bytes += entry_bytes(entry);
        } else {
            out.idle_entries += 1;
            out.idle_bytes += entry_bytes(entry);
        }
    }
    out
}

/// Evict idle entries, least recently used first, until the idle ones fit in `budget` bytes.
/// Hot entries are never touched. Returns the evicted ids. Call it with the live lock held.
pub(super) fn enforce(live: &mut HashMap<ThreadId, LiveThread>, budget: u64) -> Vec<ThreadId> {
    let mut idle: Vec<(u64, u64, &ThreadId)> = live
        .iter()
        .filter(|(_, entry)| !is_hot(entry))
        .map(|(id, entry)| (entry.last_use, entry_bytes(entry), id))
        .collect();
    let mut held: u64 = idle.iter().map(|(_, bytes, _)| bytes).sum();
    if held <= budget {
        return Vec::new();
    }
    idle.sort_unstable_by_key(|(last_use, _, _)| *last_use);
    let mut evicted = Vec::new();
    for (_, bytes, id) in idle {
        if held <= budget {
            break;
        }
        held -= bytes;
        evicted.push(id.clone());
    }
    for id in &evicted {
        live.remove(id);
    }
    tracing::debug!(
        evicted = evicted.len(),
        freed_bytes = evicted.len() as u64 * ring_bytes(),
        "idle live rings over budget: evicted"
    );
    evicted
}

#[cfg(test)]
impl super::Host {
    /// The live map by tier (tests and the devlog measurements).
    pub(crate) fn live_residency(&self) -> LiveResidency {
        residency(&self.inner.live.lock().expect("live"))
    }

    pub(crate) fn has_live_entry(&self, id: &ThreadId) -> bool {
        self.inner.live.lock().expect("live").contains_key(id)
    }
}
