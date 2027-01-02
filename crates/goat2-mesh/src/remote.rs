//! Remote machines' cards on this host (R-D S8; perf.md #14 inv. 2-3, 6).
//!
//! One [MachineCards] per machine behind one mutex (never held across an await): a [Feed] applies
//! a frame batch under the lock and publishes ONE [RemoteEvent] before releasing it, preserving
//! per-machine seq order across detach/reattach.
//!
//! Two ways a link ends (P0-B):
//! - **Detached** ([RemoteCards::detach]): resource policy closed the link; cards, generation,
//!   remote cursor, and retained inbox items stay until the next attach or forget.
//! - **Left** ([RemoteCards::forget], or owning [Feed] dropped): machine leaves and every
//!   subscription gets one machine-scoped reset ([RemoteEvent::Left]).
//!
//! Detached machines count against the cap; a full hub evicts the oldest detached machine.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    Epoch, MachineRef, RemoteCardCursor, RemoteCardsTruncated, ResetReason, ThreadCard, ThreadId,
};
use tokio::sync::{broadcast, watch};

use crate::cards::{CardChange, MachineCards, MirrorChange};
pub use crate::cards::{InboxParentMeta, MAX_HOT_CARDS};
use crate::rollups::MachineRollups;

mod feed;
#[path = "remote_groups.rs"]
mod groups;
mod history;
mod inbox;
mod lifecycle;
mod queries;

pub use feed::Feed;
use history::LeftHistory;
use inbox::UnlinkedInboxEntry;

/// Enqueues owned source-frame changes; implementations must not perform disk I/O here.
pub trait CardMirror: Send + Sync {
    fn enqueue(&self, change: MirrorChange);
}

/// Remote events a subscriber may fall behind by before it lags (and catches up in place from its cursor).
pub const REMOTE_EVENTS_CAPACITY: usize = 4096;

/// Default machine cap for `RemoteCards` (aligned with `goat2_contracts::MAX_CURSOR_REMOTES` so
/// `CardCursor.remotes` always serializes cleanly).
pub const MAX_REMOTE_MACHINES: usize = goat2_contracts::MAX_CURSOR_REMOTES;

/// Scale-opt-in machine cap for 100-1,000+ machine fleets.
pub const MAX_FLEET_MACHINES: usize = 1_024;

/// One machine's changes, published after its feed applied them.
#[derive(Debug, Clone)]
pub enum RemoteEvent {
    Changes {
        machine: Arc<MachineRef>,
        generation: Epoch,
        seq: u64,
        changes: Arc<[CardChange]>,
        synced: bool,
        omitted: u64,
    },
    /// Changes of threads clients paged in that the projection leaves out ([RemoteCards::watch_threads]).
    Watched {
        machine: Arc<MachineRef>,
        generation: Epoch,
        changes: Arc<[CardChange]>,
    },
    /// The machine's link went up or down.
    Reachable { node_id: String, reachable: bool },
    /// The machine left the mesh: every subscription drops its cards with one scoped reset.
    Left {
        machine: Arc<MachineRef>,
        generation: Epoch,
    },
}

/// Subscription answer for one machine.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineAnswer {
    pub machine: Arc<MachineRef>,
    pub cursor: RemoteCardCursor,
    pub reset: Option<ResetReason>,
    pub changes: Vec<CardChange>,
    pub synced: bool,
    pub reachable: bool,
    pub omitted: u64,
}

/// Subscription answer for remote cursor entries.
#[derive(Debug, Default, PartialEq)]
pub struct RemoteAnswer {
    pub machines: Vec<MachineAnswer>,
    /// Cursor entries for machines that left while the client was away (one scoped reset each).
    pub gone: Vec<(Arc<MachineRef>, Epoch)>,
}

/// Why a machine could not be attached.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttachError {
    #[error("this machine is already attached")]
    Attached,
    #[error("this host reached its remote machine cap")]
    Full,
}

struct Entry {
    machine: Arc<MachineRef>,
    cards: MachineCards,
    replay_wake: Arc<tokio::sync::Notify>,
    synced: bool,
    reachable: bool,
    /// Retains inbox items across policy detach / cache hydration until live link reports status.
    inbox_retained: bool,
    /// The [Feed] that writes this machine (its token), or 0 while the machine is detached.
    owner: u64,
    /// When it was detached (a hub-wide order), for the cap's LRU; 0 while attached.
    detached_at: u64,
    /// The machine's own counts per group; none until it reports them.
    rollups: Option<MachineRollups>,
}

/// Per-machine counters for `/debug/mesh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCounters {
    pub node_id: String,
    pub held: usize,
    pub omitted: u64,
    pub replays: u64,
    pub seq: u64,
    pub synced: bool,
    pub reachable: bool,
    pub attached: bool,
}

/// One machine's open `needs_you` cards and immediate parent metadata, collected in O(K).
#[derive(Debug, Clone)]
pub struct RemoteInboxMachine {
    pub machine: Arc<MachineRef>,
    pub cards: Vec<Arc<ThreadCard>>,
    pub parents: HashMap<ThreadId, InboxParentMeta>,
}

pub struct RemoteCards {
    machines: Mutex<BTreeMap<Arc<str>, Entry>>,
    unlinked_inbox: Mutex<BTreeMap<Arc<str>, UnlinkedInboxEntry>>,
    left: Mutex<LeftHistory>,
    events: broadcast::Sender<RemoteEvent>,
    bots: broadcast::Sender<Arc<MachineRef>>,
    subscriber_seq: watch::Sender<u64>,
    inbox_seq: watch::Sender<u64>,
    rollup_seq: watch::Sender<u64>,
    cap: NonZeroUsize,
    machine_cap: usize,
    tokens: std::sync::atomic::AtomicU64,
    mirror: Option<Arc<dyn CardMirror>>,
    labels: Arc<std::sync::OnceLock<crate::cards::CardLabels>>,
}

impl RemoteCards {
    /// Set this host's labels for remote cards, once, and label every held card. False when they were set before.
    pub fn set_card_labels(&self, labels: crate::cards::CardLabels) -> bool {
        if self.labels.set(labels).is_err() {
            return false;
        }
        let mut machines = self.lock();
        for entry in machines.values_mut() {
            let changes = entry.cards.relabel_all();
            self.publish_relabeled(entry, changes);
        }
        true
    }

    /// Label one card again: this host learned about the thread after its card came.
    pub fn relabel(&self, node_id: &str, id: &ThreadId) {
        let mut machines = self.lock();
        if let Some(entry) = machines.get_mut(node_id) {
            let changes = entry.cards.relabel(id);
            self.publish_relabeled(entry, changes);
        }
    }

    fn publish_relabeled(&self, entry: &mut Entry, changes: Vec<CardChange>) {
        if let Some(mirror) = &self.mirror {
            for op in entry.cards.take_mirror() {
                mirror.enqueue(op);
            }
        }
        if !changes.is_empty() && self.events.receiver_count() > 0 {
            self.publish(RemoteEvent::Changes {
                machine: Arc::clone(&entry.machine),
                generation: entry.cards.generation().clone(),
                seq: entry.cards.seq(),
                changes: changes.into(),
                synced: entry.synced,
                omitted: entry.cards.omitted(),
            });
        }
    }

    /// Roster invalidations carry the authenticated source only, never a profile.
    pub fn watch_bots(&self) -> broadcast::Receiver<Arc<MachineRef>> {
        self.bots.subscribe()
    }

    /// A hub whose machine projections hold at most [`MAX_HOT_CARDS`] cards each, capped at
    /// [`MAX_REMOTE_MACHINES`] remote machines.
    pub fn with_default_cap() -> Arc<Self> {
        Self::new(crate::cards::DEFAULT_HOT_CARDS)
    }

    /// A hub whose machine projections hold at most `cap` cards each, capped at
    /// [`MAX_REMOTE_MACHINES`] remote machines (guaranteed compatible with `CardCursor.remotes`).
    pub fn new(cap: NonZeroUsize) -> Arc<Self> {
        Self::with_machine_cap(cap, MAX_REMOTE_MACHINES)
    }

    /// A hub with explicit per-machine card cap and remote machine cap (clamped to
    /// `1..=MAX_FLEET_MACHINES`) for scale-opt-in callers that paginate via `FleetDeltaHub`.
    pub fn with_machine_cap(card_cap: NonZeroUsize, machine_cap: usize) -> Arc<Self> {
        Self::with_mirror(card_cap, machine_cap, None)
    }

    pub fn with_mirror(
        card_cap: NonZeroUsize,
        machine_cap: usize,
        mirror: Option<Arc<dyn CardMirror>>,
    ) -> Arc<Self> {
        let machine_cap = machine_cap.clamp(1, MAX_FLEET_MACHINES);
        Arc::new(RemoteCards {
            machines: Mutex::new(BTreeMap::new()),
            unlinked_inbox: Mutex::new(BTreeMap::new()),
            left: Mutex::new(LeftHistory::new(machine_cap)),
            events: broadcast::channel(REMOTE_EVENTS_CAPACITY).0,
            bots: broadcast::channel(64).0,
            subscriber_seq: watch::channel(0u64).0,
            inbox_seq: watch::channel(0u64).0,
            rollup_seq: watch::channel(0u64).0,
            cap: card_cap,
            machine_cap,
            tokens: std::sync::atomic::AtomicU64::new(0),
            mirror,
            labels: Arc::default(),
        })
    }

    /// Maximum remote machines this hub will attach concurrently.
    pub fn machine_cap(&self) -> usize {
        self.machine_cap
    }

    /// Active live subscribers watching remote card or inbox events.
    pub fn subscriber_count(&self) -> usize {
        self.events.receiver_count() + self.inbox_seq.receiver_count()
    }

    /// Watch receiver incremented whenever a new live remote-card subscriber attaches.
    pub fn watch_subscribers(&self) -> watch::Receiver<u64> {
        self.subscriber_seq.subscribe()
    }

    /// Subscribe before [Self::answer] so no change is missed; dedupe by each machine's seq.
    pub fn subscribe(&self) -> broadcast::Receiver<RemoteEvent> {
        let rx = self.events.subscribe();
        self.subscriber_seq.send_modify(|n| *n = n.wrapping_add(1));
        rx
    }

    /// Watch receiver bumped when remote inbox (`needs_you`) projection changes.
    pub fn watch_inbox(&self) -> watch::Receiver<u64> {
        let rx = self.inbox_seq.subscribe();
        self.subscriber_seq.send_modify(|n| *n = n.wrapping_add(1));
        rx
    }

    fn bump_inbox(&self) {
        self.inbox_seq.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn token(&self) -> u64 {
        self.tokens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Arc<str>, Entry>> {
        self.machines.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn publish(&self, event: RemoteEvent) {
        // no subscriber is not an error: the next subscription reads the projection
        let _ = self.events.send(event);
    }
}

/// `remotesTruncated` for `cards_caught_up` from per machine omitted counts (only machines with some left out).
pub fn truncated<'a>(
    omitted: impl IntoIterator<Item = (&'a str, u64)>,
) -> Vec<RemoteCardsTruncated> {
    omitted
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(node, n)| RemoteCardsTruncated {
            node_id: node.to_owned(),
            omitted_cards: n,
        })
        .collect()
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
