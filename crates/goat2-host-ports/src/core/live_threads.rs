//! What the host keeps in memory of a thread that is watched or runs, and the host-wide byte budget for
//! idle live thread rings (PERF-P1-03). Moved unchanged from goat2-host-core `core/mod.rs` and
//! `core/live_residency.rs`.
//!
//! Every thread that was watched or ran gets a [LiveThread]: a `broadcast` ring of
//! [LIVE_RING_CAPACITY] slots that tokio allocates whole when the channel is made. Before this
//! budget an entry stayed until the thread was deleted, so a long-lived host kept one ring per
//! thread it had ever shown or run.
//!
//! Tiers:
//! - **hot**: someone watches it (a receiver is alive) or a run uses it (streaming text, running
//!   items, or ended streams of the current run) or native work runs in it. Never evicted.
//! - **warm**: idle (none of the above), kept while the idle entries fit in the budget.
//! - **cold**: evicted, oldest use first. The next watch or run event makes a fresh entry.
//!
//! An idle entry equals a fresh [new_live] entry apart from its ring, and a ring without
//! receivers holds nothing (tokio drops a value sent with no receiver). Evicting it therefore
//! loses no state: a subscriber that comes back gets the same snapshot (no streams) from a new
//! entry, and the thread's lines come from the store as before.
//!
//! The budget is enforced at every watch and every run's end (the moments an entry is made or
//! turns idle), and every [LIVE_SWEEP_INTERVAL] for entries whose last viewer left since (tokio
//! gives no hook on a receiver's drop): idle rings exceed the budget for at most one interval.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{ItemId, ThreadId, TurnItem};
use tokio::sync::broadcast;

use super::streaming_text::StreamingText;
use crate::api::ThreadLive;

pub struct LiveThread {
    pub tx: broadcast::Sender<ThreadLive>,
    pub streaming: Vec<StreamingText>,
    pub running_items: HashMap<ItemId, Arc<TurnItem>>,
    /// The native subagents and workflows that run now (`Host::publish_live_work`).
    pub live_work: goat2_engine_api::native_work::NativeWorkFeed,
    /// Items of the current run whose stream ended (`Host::stream_done`): a late delta for one
    /// (a driver's trailing delta after the item completed) is dropped, never starting a new
    /// stream after the item.completed. Cleared with the streams at the run's end
    /// (`Host::stream_clear`); deltas of an ended run are dropped by the actor (turn check).
    pub ended: HashSet<ItemId>,
    /// Its latest watch or creation ([next_use]): idle entries over the budget
    /// go least recently used first.
    pub last_use: u64,
}

impl LiveThread {
    /// Leaves only the items `keep` names.
    pub fn keep_running_items(&mut self, keep: &[ItemId]) {
        let mut running = std::mem::take(&mut self.running_items);
        self.running_items = keep
            .iter()
            .filter_map(|id| running.remove_entry(id))
            .collect();
    }
}

/// At most [goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX] streaming `command_output` items
/// keep a tail host-wide: past it the least recently written one drops its text (its length and
/// base stay, so later appends keep their offsets and a snapshot starts at its end).
pub fn bound_command_tails(live: &mut HashMap<ThreadId, LiveThread>) {
    loop {
        let tails = live
            .values()
            .flat_map(|t| t.streaming.iter())
            .filter(|s| s.holds_command_tail())
            .count();
        if tails <= goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX {
            return;
        }
        let Some(oldest) = live
            .values_mut()
            .flat_map(|t| t.streaming.iter_mut())
            .filter(|s| s.holds_command_tail())
            .min_by_key(|s| s.written)
        else {
            return;
        };
        oldest.text.clear();
        oldest.base = oldest.units;
    }
}

/// A thread nobody watched and nothing ran in yet.
pub fn new_live() -> LiveThread {
    LiveThread {
        tx: broadcast::channel(LIVE_RING_CAPACITY).0,
        streaming: Vec::new(),
        running_items: HashMap::new(),
        live_work: goat2_engine_api::native_work::NativeWorkFeed::default(),
        ended: HashSet::new(),
        last_use: next_use(),
    }
}

/// Slots in each thread's live ring (lag detection is based on it; unchanged by the budget).
pub const LIVE_RING_CAPACITY: usize = 1024;

/// Default bytes of idle live rings a host keeps (`HostOptions::live_idle_budget_bytes`):
/// about 85 rings (96 KiB each) stay warm.
pub const LIVE_IDLE_BUDGET_BYTES: u64 = 8 * 1024 * 1024;

/// How often the host sweeps idle rings whose last viewer left (`Host::spawn_live_sweep`).
pub const LIVE_SWEEP_INTERVAL: Duration = Duration::from_secs(30);

/// Orders uses of live entries host-wide (least recently used idle entry goes first).
static LIVE_USES: AtomicU64 = AtomicU64::new(1);

pub fn next_use() -> u64 {
    LIVE_USES.fetch_add(1, Ordering::Relaxed)
}

/// Bytes tokio allocates for one ring: `Box<[Mutex<Slot<ThreadLive>>]>` with
/// `Slot { rem: usize, pos: u64, val: Option<ThreadLive> }` (tokio 1.x `sync/broadcast.rs`).
pub const fn ring_bytes() -> u64 {
    (LIVE_RING_CAPACITY * std::mem::size_of::<std::sync::Mutex<(usize, u64, Option<ThreadLive>)>>())
        as u64
}

/// Whether the entry must stay (see the module doc).
pub fn is_hot(entry: &LiveThread) -> bool {
    entry.tx.receiver_count() > 0
        || !entry.streaming.is_empty()
        || !entry.running_items.is_empty()
        || !entry.ended.is_empty()
        || entry.live_work.is_hot()
}

/// What one entry holds: its ring plus the text, items and ended ids a run keeps in it (table
/// capacity counted, so a cleared table that kept its allocation still counts).
pub fn entry_bytes(entry: &LiveThread) -> u64 {
    let streams: usize = entry
        .streaming
        .iter()
        .map(|s| std::mem::size_of_val(s) + s.text.capacity())
        .sum::<usize>()
        + (entry.streaming.capacity() - entry.streaming.len())
            * std::mem::size_of::<StreamingText>();
    let items = entry.running_items.capacity() * std::mem::size_of::<(ItemId, Arc<TurnItem>)>();
    let ended = entry.ended.capacity() * std::mem::size_of::<ItemId>();
    ring_bytes() + (streams + items + ended) as u64
}

/// The live map by tier, for tests and the devlog measurements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveResidency {
    pub hot_entries: usize,
    pub hot_bytes: u64,
    pub idle_entries: usize,
    pub idle_bytes: u64,
}

#[cfg(any(test, feature = "test-support"))]
pub fn residency(live: &HashMap<ThreadId, LiveThread>) -> LiveResidency {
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
pub fn enforce(live: &mut HashMap<ThreadId, LiveThread>, budget: u64) -> Vec<ThreadId> {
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
