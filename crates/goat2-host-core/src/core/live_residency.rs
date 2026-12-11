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
//!
//! The budget is enforced at every watch and every run's end (the moments an entry is made or
//! turns idle), and every [LIVE_SWEEP_INTERVAL] for entries whose last viewer left since (tokio
//! gives no hook on a receiver's drop): idle rings exceed the budget for at most one interval.
//! That sweep is armed only while it has work (Perf-R8): a viewer whose leaving could leave idle
//! rings over the budget. An idle host (no viewers, idle rings within the budget) never wakes it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::ThreadId;

use super::{LiveThread, ThreadLive};

/// Slots in each thread's live ring (lag detection is based on it; unchanged by the budget).
pub(super) const LIVE_RING_CAPACITY: usize = 1024;

/// Default bytes of idle live rings a host keeps ([super::HostOptions::live_idle_budget_bytes]):
/// about 85 rings (96 KiB each) stay warm.
pub const LIVE_IDLE_BUDGET_BYTES: u64 = 8 * 1024 * 1024;

/// How often the host sweeps idle rings whose last viewer left ([super::Host::spawn_live_sweep]).
pub const LIVE_SWEEP_INTERVAL: Duration = Duration::from_secs(30);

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

/// What one entry holds: its ring plus the text, items and ended ids a run keeps in it (table
/// capacity counted, so a cleared table that kept its allocation still counts).
pub(super) fn entry_bytes(entry: &LiveThread) -> u64 {
    let streams: usize = entry
        .streaming
        .iter()
        .map(|s| std::mem::size_of_val(s) + s.text.capacity())
        .sum::<usize>()
        + (entry.streaming.capacity() - entry.streaming.len())
            * std::mem::size_of::<super::StreamingText>();
    let items = entry.running_items.capacity()
        * std::mem::size_of::<(
            goat2_contracts::ItemId,
            std::sync::Arc<goat2_contracts::TurnItem>,
        )>();
    let ended = entry.ended.capacity() * std::mem::size_of::<goat2_contracts::ItemId>();
    ring_bytes() + (streams + items + ended) as u64
}

/// Whether the periodic sweep has work: idle rings over the budget already, or viewers holding
/// rings that would put idle rings over the budget once they leave. Otherwise nothing can go over
/// it without a watch (which wakes the sweep) or a run's end (which enforces the budget itself).
pub(super) fn sweep_armed(live: &HashMap<ThreadId, LiveThread>, budget: u64) -> bool {
    let (mut idle, mut viewed) = (0u64, 0u64);
    for entry in live.values() {
        if !is_hot(entry) {
            idle += entry_bytes(entry);
        } else if entry.tx.receiver_count() > 0 {
            viewed += entry_bytes(entry);
        }
    }
    idle > budget || (viewed > 0 && idle + viewed > budget)
}

/// The live map by tier, for tests and the devlog measurements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveResidency {
    pub hot_entries: usize,
    pub hot_bytes: u64,
    pub idle_entries: usize,
    pub idle_bytes: u64,
}

#[cfg(test)]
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

impl super::Host {
    /// Enforce the idle budget now (what the periodic sweep runs).
    pub(crate) fn sweep_live(&self) -> Vec<ThreadId> {
        let mut live = self.inner.live.lock().expect("live");
        enforce(&mut live, self.inner.opts.live_idle_budget_bytes)
    }

    /// Part 4 P4-D: whether `id` holds the one warm slot for idle engines: of the threads someone
    /// watches (a live receiver), the one watched or created last.
    pub(crate) fn holds_warm_slot(&self, id: &ThreadId) -> bool {
        let live = self.inner.live.lock().expect("live");
        let watched = live
            .iter()
            .filter(|(_, entry)| entry.tx.receiver_count() > 0)
            .map(|(thread, entry)| (thread, entry.last_use));
        goat2_host_kit::idle_reclaim::warm_slot(watched) == Some(id)
    }

    /// Every [LIVE_SWEEP_INTERVAL] while viewers are here: drop idle rings over the budget whose
    /// viewers left since the last watch or run end. With no such viewer the task sleeps until a
    /// watch wakes it ([sweep_armed]).
    pub(crate) fn spawn_live_sweep(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            loop {
                let armed = {
                    let live = host.inner.live.lock().expect("live");
                    sweep_armed(&live, host.inner.opts.live_idle_budget_bytes)
                };
                if !armed {
                    host.inner.live_sweep_wake.notified().await;
                    continue;
                }
                tokio::time::sleep(LIVE_SWEEP_INTERVAL).await;
                host.inner.live_sweep_passes.fetch_add(1, Ordering::Relaxed);
                host.sweep_live();
            }
        });
        self.track(&task);
    }
}

#[cfg(test)]
impl super::Host {
    /// Passes the idle-ring sweep task ran.
    pub(crate) fn live_sweep_passes(&self) -> u64 {
        self.inner.live_sweep_passes.load(Ordering::Relaxed)
    }

    /// Sweeps the bot expiry task ran.
    pub(crate) fn expiry_passes(&self) -> u64 {
        self.inner.expiry_passes.load(Ordering::Relaxed)
    }

    /// The live map by tier (tests and the devlog measurements).
    pub(crate) fn live_residency(&self) -> LiveResidency {
        residency(&self.inner.live.lock().expect("live"))
    }

    pub(crate) fn has_live_entry(&self, id: &ThreadId) -> bool {
        self.inner.live.lock().expect("live").contains_key(id)
    }
}
