//! Every remote machine's cards as this host holds them, for the host's card subscriptions (R-D slice S8; PRD
//! perf.md #14 invariants 2-3 and 6, lane E's conditions on the remote-card design, 2026-11-30).
//!
//! One [MachineCards] per linked machine, behind one mutex that is never held across an await: a [Feed] (one per
//! machine, owned by that machine's link task) applies a batch of the machine's frames under the lock and publishes
//! the resulting changes as ONE [RemoteEvent] on a bounded broadcast before it lets the lock go (a broadcast send
//! never waits on a subscriber). Every hub change publishes the same way, so events go out in exactly the order the
//! projection changed, also across a detach and the next attach of the same machine (a paused old feed cannot
//! publish after its successor; review r1 P1 2): every subscriber sees each machine's changes in that machine's seq
//! order. [RemoteCards::answer] copies, under the lock, what a
//! subscription needs for its cursor: per machine one seq-range read from the projection, never a scan.
//!
//! Two ways a machine's link ends (P0-B, 3-plane fleet sync, owner 2026-12-08):
//! - **Detached** ([RemoteCards::detach]): this host's resource policy closed the link (the active-link cap's LRU
//!   eviction, a working machine's grace running out, a summary demotion, idle eviction). The machine is still a
//!   member: its projection, its generation and its saved remote cursor stay, subscribers see it only as
//!   unreachable, and the next [RemoteCards::attach] of the same node id resumes the same projection (the link
//!   reopens from [MachineCards::resume_from], a delta, never a wipe).
//! - **Left** ([RemoteCards::forget], or the owning [Feed] dropped while it still owns its machine): the machine is
//!   no longer a member (forget, unpair, disabled, removed from Pen, identity rotated, host stop). Its cards go
//!   and every subscription gets one machine-scoped reset ([RemoteEvent::Left]).
//!
//! Detached machines still count against the machine cap; when an attach finds the hub full, the detached machine
//! detached longest ago leaves (Left) to make room. Attached machines are never evicted.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    Epoch, GroupRollupSummary, MachineRef, RemoteCardCursor, RemoteCardsTruncated, ResetReason,
    ThreadCard, ThreadId,
};
use tokio::sync::{broadcast, watch};

use crate::cards::{CardChange, MachineCards, MirrorChange};
pub use crate::cards::{InboxParentMeta, MAX_HOT_CARDS};
use crate::rollups::{MachineRollups, MachineRows, RollupFrame};

/// Enqueues owned source-frame changes; implementations must not perform disk I/O here.
pub trait CardMirror: Send + Sync {
    fn enqueue(&self, change: MirrorChange);
}

/// Remote events a subscriber may fall behind by before it lags (and catches up in place from its cursor).
pub const REMOTE_EVENTS_CAPACITY: usize = 4096;

/// Default machine cap for `RemoteCards` (aligned with `goat2_contracts::MAX_CURSOR_REMOTES` so
/// `CardCursor.remotes` always serializes cleanly).
pub const MAX_REMOTE_MACHINES: usize = goat2_contracts::MAX_CURSOR_REMOTES;

/// Scale-opt-in machine cap for 100-1,000+ machine fleets (used with [`RemoteCards::with_machine_cap`]
/// and [`crate::fleet_delta::FleetDeltaHub`]).
pub const MAX_FLEET_MACHINES: usize = 1_024;

/// One machine's changes, published after its feed applied them.
#[derive(Debug, Clone)]
pub enum RemoteEvent {
    Changes {
        machine: Arc<MachineRef>,
        generation: Epoch,
        /// The projection's newest seq after this batch (every change here is at or below it).
        seq: u64,
        changes: Arc<[CardChange]>,
        /// The machine has sent its first `cards_caught_up` in this generation.
        synced: bool,
        omitted: u64,
    },
    /// Changes of threads clients paged in that the projection leaves out ([RemoteCards::watch_threads]). Only a
    /// subscription that watches threads reads it.
    Watched {
        machine: Arc<MachineRef>,
        generation: Epoch,
        changes: Arc<[CardChange]>,
    },
    /// The machine's link went up or down (a cursorless subscription stops waiting for an unreachable machine).
    Reachable { node_id: String, reachable: bool },
    /// The machine left the mesh: every subscription drops its cards (one machine-scoped reset, no cards after).
    Left {
        machine: Arc<MachineRef>,
        generation: Epoch,
    },
}

/// What a subscription gets for one machine when it (re)subscribes with a cursor or without one.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineAnswer {
    pub machine: Arc<MachineRef>,
    /// Where the subscription stands once these changes are sent.
    pub cursor: RemoteCardCursor,
    /// Set when the subscription sent a cursor and its entry for this machine cannot be served or is missing
    /// (lane C, 2026-11-30): a machine-scoped reset comes first, then `changes` is every card the projection holds.
    pub reset: Option<ResetReason>,
    pub changes: Vec<CardChange>,
    pub synced: bool,
    pub reachable: bool,
    pub omitted: u64,
}

/// The answer for one subscription's remote cursor entries.
#[derive(Debug, Default, PartialEq)]
pub struct RemoteAnswer {
    /// Machines this host holds, sorted by node id.
    pub machines: Vec<MachineAnswer>,
    /// Entries of the subscription's cursor for machines this host no longer holds (they left while the client
    /// was away), with the generation the entry named: each gets one machine-scoped reset with no cards after it.
    /// The machine is the one that left (its name is kept for the last [MAX_REMOTE_MACHINES] that left), else a
    /// ref with the node id as its name.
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
    /// The [Feed] that writes this machine (its token), or 0 while the machine is detached.
    owner: u64,
    /// When it was detached (a hub-wide order), for the cap's LRU; 0 while attached.
    detached_at: u64,
    /// The machine's own counts per group; none until it reports them.
    rollups: Option<MachineRollups>,
}

/// Per machine counters for the host's perf record and `/debug/mesh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCounters {
    pub node_id: String,
    pub held: usize,
    pub omitted: u64,
    pub replays: u64,
    pub seq: u64,
    pub synced: bool,
    pub reachable: bool,
    /// A link owns the machine (false: detached, its cards kept).
    pub attached: bool,
}

/// Bounded O(1) lookup table for recently departed machines (eliminates linear scans during
/// detach churn and gone-machine resolution in [`RemoteCards::answer`]).
struct LeftHistory {
    max_entries: usize,
    next_seq: u64,
    order: VecDeque<(u64, String)>,
    by_id: HashMap<String, (u64, Arc<MachineRef>)>,
}

impl LeftHistory {
    fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            next_seq: 0,
            order: VecDeque::new(),
            by_id: HashMap::new(),
        }
    }

    fn record(&mut self, machine: Arc<MachineRef>) {
        self.next_seq += 1;
        let seq = self.next_seq;
        let id = machine.node_id.clone();
        self.by_id.insert(id.clone(), (seq, machine));
        self.order.push_back((seq, id));
        while self.by_id.len() > self.max_entries {
            let Some((old_seq, old_id)) = self.order.pop_front() else {
                break;
            };
            if self.by_id.get(&old_id).is_some_and(|(s, _)| *s == old_seq) {
                self.by_id.remove(&old_id);
            }
        }
        // Compact superseded duplicate entries in `order` if repeated churn on a few ids grew it.
        if self.order.len() > self.max_entries * 2 {
            self.order
                .retain(|(s, id)| self.by_id.get(id).is_some_and(|(cur, _)| cur == s));
        }
    }

    fn get(&self, node_id: &str) -> Option<Arc<MachineRef>> {
        self.by_id.get(node_id).map(|(_, m)| m.clone())
    }
}

/// One reachable machine's open `needs_you` cards and their immediate parent metadata (title/bot,
/// preserved even if the quiet parent card was evicted under cap pressure), collected in O(K) by
/// [`RemoteCards::inbox_snapshot`] without cloning quiet threads.
#[derive(Debug, Clone)]
pub struct RemoteInboxMachine {
    pub machine: Arc<MachineRef>,
    pub cards: Vec<Arc<ThreadCard>>,
    pub parents: HashMap<ThreadId, InboxParentMeta>,
}

pub struct RemoteCards {
    machines: Mutex<BTreeMap<String, Entry>>,
    /// The machines that left most recently, indexed in O(1) for [RemoteAnswer::gone].
    left: Mutex<LeftHistory>,
    events: broadcast::Sender<RemoteEvent>,
    bots: broadcast::Sender<Arc<MachineRef>>,
    subscriber_seq: watch::Sender<u64>,
    /// Monotonic counter bumped only when any reachable machine's `needs_you` inbox set changes
    /// (or a machine with `needs_you` items joins/leaves/changes reachability).
    inbox_seq: watch::Sender<u64>,
    /// Bumped when a machine's group rows change, or its link goes up or down.
    rollup_seq: watch::Sender<u64>,
    cap: NonZeroUsize,
    machine_cap: usize,
    /// Feed tokens and detach order (both only move forward; 0 is never handed out).
    tokens: std::sync::atomic::AtomicU64,
    mirror: Option<Arc<dyn CardMirror>>,
}

impl RemoteCards {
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
        })
    }

    /// Maximum remote machines this hub will attach concurrently.
    pub fn machine_cap(&self) -> usize {
        self.machine_cap
    }

    /// Active live subscribers watching remote card or inbox events (e.g. Desktop UI / phone
    /// `subscribe_cards` or `subscribe_inbox`).
    pub fn subscriber_count(&self) -> usize {
        self.events.receiver_count() + self.inbox_seq.receiver_count()
    }

    /// Watch receiver incremented whenever a new live remote-card subscriber attaches (race-free
    /// wakeup for client-gated mesh probing/linking).
    pub fn watch_subscribers(&self) -> watch::Receiver<u64> {
        self.subscriber_seq.subscribe()
    }

    /// Subscribe before [Self::answer] so no change is missed; dedupe by each machine's seq.
    pub fn subscribe(&self) -> broadcast::Receiver<RemoteEvent> {
        let rx = self.events.subscribe();
        self.subscriber_seq.send_modify(|n| *n = n.wrapping_add(1));
        rx
    }

    /// Watch receiver bumped ONLY when a reachable peer's inbox (`needs_you`) projection changes.
    /// Never lags under heavy quiet-card bursts across 100 machines. Also notifies client-gated
    /// mesh observers via `subscriber_seq` so inbox-only clients still wake peer links.
    pub fn watch_inbox(&self) -> watch::Receiver<u64> {
        let rx = self.inbox_seq.subscribe();
        self.subscriber_seq.send_modify(|n| *n = n.wrapping_add(1));
        rx
    }

    /// Bumped whenever [RemoteCards::rollups] may answer something new for a machine.
    pub fn watch_rollups(&self) -> watch::Receiver<u64> {
        self.rollup_seq.subscribe()
    }

    /// The group rows of `node_id` that changed after `at`, at most `max`; none when the machine reported none.
    pub fn rollups(&self, node_id: &str, at: u64, max: usize) -> Option<MachineRows> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        Some(entry.rollups.as_ref()?.since(at, max, !entry.reachable))
    }

    /// The first rows of a reader ([MachineRollups::first]); none when the machine reported none.
    pub fn first_rollups(
        &self,
        node_id: &str,
        owners: &[ThreadId],
        max: usize,
    ) -> Option<MachineRows> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        Some(entry.rollups.as_ref()?.first(owners, max, !entry.reachable))
    }

    /// The rows a machine reported for the groups under `owners`.
    pub fn owner_rollups(&self, node_id: &str, owners: &[ThreadId]) -> Vec<GroupRollupSummary> {
        self.lock()
            .get(node_id)
            .and_then(|entry| entry.rollups.as_ref())
            .map(|rollups| rollups.under(owners))
            .unwrap_or_default()
    }

    /// A linked machine by its id.
    pub fn machine(&self, node_id: &str) -> Option<Arc<MachineRef>> {
        self.lock().get(node_id).map(|entry| entry.machine.clone())
    }

    /// Report later changes of these threads also while the projection leaves them out.
    pub fn watch_threads(&self, node_id: &str, ids: impl IntoIterator<Item = ThreadId>) {
        if let Some(entry) = self.lock().get_mut(node_id) {
            entry.cards.watch(ids);
        }
    }

    /// Whether the machine has this thread and its projection leaves it out: a removal told for it is only the
    /// projection staying under its cap.
    pub fn leaves_out(&self, node_id: &str, id: &ThreadId) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|entry| entry.cards.leaves_out(id))
    }

    /// The held card of a thread. None when the machine is not linked.
    pub fn held_card(&self, node_id: &str, id: &ThreadId) -> Option<Option<Arc<ThreadCard>>> {
        Some(self.lock().get(node_id)?.cards.card(id))
    }

    /// Whether the machine told of a later change than its own `remote_seq` to a thread that is left out.
    pub fn is_behind(&self, node_id: &str, id: &ThreadId, remote_seq: u64) -> bool {
        self.lock()
            .get(node_id)
            .is_some_and(|entry| entry.cards.is_behind(id, remote_seq))
    }

    /// The number of the last change of a machine's cards here: a held card above it changed later.
    pub fn card_seq(&self, node_id: &str) -> u64 {
        self.lock()
            .get(node_id)
            .map_or(0, |entry| entry.cards.seq())
    }

    /// Collects only open `needs_you` cards (plus their immediate parents) across all reachable
    /// machines in O(M + K) without cloning quiet cards.
    pub fn inbox_snapshot(&self) -> Vec<RemoteInboxMachine> {
        let machines = self.lock();
        let mut out = Vec::new();
        for entry in machines.values() {
            if !entry.reachable || entry.cards.inbox_len() == 0 {
                continue;
            }
            let cards = entry.cards.inbox_cards();
            if cards.is_empty() {
                continue;
            }
            let mut parents = HashMap::new();
            for card in &cards {
                if let Some(parent) = card.parent.as_ref()
                    && !parents.contains_key(&parent.thread_id)
                    && let Some(meta) = entry.cards.inbox_parent_meta(&parent.thread_id)
                {
                    parents.insert(parent.thread_id.clone(), meta);
                }
            }
            out.push(RemoteInboxMachine {
                machine: entry.machine.clone(),
                cards,
                parents,
            });
        }
        out
    }

    /// Total cards omitted from held projections across one machine (`Some(node_id)`) or all
    /// held machines (`None`), so fleet listing/search can report partial coverage explicitly.
    pub fn omitted_count(&self, node_id: Option<&str>) -> u32 {
        let machines = self.lock();
        let total: u64 = if let Some(node) = node_id {
            machines.get(node).map_or(0, |entry| entry.cards.omitted())
        } else {
            machines
                .values()
                .map(|entry| entry.cards.omitted())
                .fold(0u64, u64::saturating_add)
        };
        u32::try_from(total).unwrap_or(u32::MAX)
    }

    /// Whether `node_id` is currently held by this hub (attached or detached).
    pub fn has_machine(&self, node_id: &str) -> bool {
        self.lock().contains_key(node_id)
    }

    /// Atomically validates machine existence (when `node_id` is `Some`), visits all held cards in
    /// scope, and returns the exact omitted card count from the same locked snapshot.
    /// Returns `None` only when `node_id` is `Some(id)` and that machine is not held.
    pub fn visit_cards_with_omitted(
        &self,
        node_id: Option<&str>,
        allowed_nodes: Option<&HashSet<&str>>,
        mut f: impl FnMut(&Arc<MachineRef>, &Arc<ThreadCard>),
    ) -> Option<u32> {
        let machines = self.lock();
        if let Some(node) = node_id {
            let entry = machines.get(node)?;
            for card in entry.cards.iter_cards() {
                f(&entry.machine, card);
            }
            return Some(u32::try_from(entry.cards.omitted()).unwrap_or(u32::MAX));
        }
        let mut total_omitted = 0u64;
        for (id, entry) in machines.iter() {
            if let Some(allowed) = allowed_nodes
                && !allowed.contains(id.as_str())
            {
                continue;
            }
            total_omitted = total_omitted.saturating_add(entry.cards.omitted());
            for card in entry.cards.iter_cards() {
                f(&entry.machine, card);
            }
        }
        Some(u32::try_from(total_omitted).unwrap_or(u32::MAX))
    }

    /// Visits held cards across one machine (`Some(node_id)`) or all machines (`None`) under a
    /// single lock without allocating full-fleet `CardChange` snapshots.
    pub fn visit_cards(
        &self,
        node_id: Option<&str>,
        f: impl FnMut(&Arc<MachineRef>, &Arc<ThreadCard>),
    ) {
        let _ = self.visit_cards_with_omitted(node_id, None, f);
    }

    fn bump_inbox(&self) {
        self.inbox_seq.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn token(&self) -> u64 {
        self.tokens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1)
    }

    /// Restore a cached machine as unreachable until its link attaches.
    pub fn hydrate_detached(
        &self,
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    ) -> Result<(), AttachError> {
        self.hydrate_detached_with_omitted(machine, epoch, seq, cards, 0)
    }

    /// Restore a cached machine plus any persisted cache-evicted `omitted_count` as unreachable
    /// until its link attaches.
    pub fn hydrate_detached_with_omitted(
        &self,
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        omitted_count: u64,
    ) -> Result<(), AttachError> {
        let mut machines = self.lock();
        if machines.contains_key(&machine.node_id) {
            return Err(AttachError::Attached);
        }
        if machines.len() >= self.machine_cap {
            let oldest = machines
                .iter()
                .filter(|(_, e)| e.owner == 0)
                .min_by_key(|(_, e)| e.detached_at)
                .map(|(node, _)| node.clone())
                .ok_or(AttachError::Full)?;
            if let Some(e) = machines.remove(&oldest) {
                self.finish_left(e.machine, e.cards.generation().clone());
            }
        }
        let mut projection = MachineCards::hydrated_with_omitted(
            machine.clone(),
            self.cap,
            epoch,
            seq,
            cards,
            omitted_count,
        );
        if self.mirror.is_some() {
            projection.enable_mirror();
        }
        machines.insert(
            machine.node_id.clone(),
            Entry {
                machine: Arc::new(machine),
                cards: projection,
                replay_wake: Arc::new(tokio::sync::Notify::new()),
                synced: true,
                reachable: false,
                owner: 0,
                detached_at: self.token(),
                rollups: None,
            },
        );
        Ok(())
    }

    /// Start holding `machine`'s cards. A machine this hub holds detached is resumed: same projection, generation and
    /// remote cursor, so subscriptions see only what changed since. Otherwise a new projection generation starts;
    /// when the hub is full, the machine detached longest ago leaves to make room. The returned feed is that
    /// machine's only writer; dropping it while it still owns the machine is the machine leaving the mesh.
    pub fn attach(self: &Arc<Self>, machine: MachineRef) -> Result<Feed, AttachError> {
        let machine = Arc::new(machine);
        let owner = self.token();
        let mut machines = self.lock();
        if let Some(e) = machines.get_mut(&machine.node_id) {
            if e.owner != 0 {
                return Err(AttachError::Attached);
            }
            // resume the detached projection (a renamed machine keeps its cards under its new name)
            e.owner = owner;
            e.detached_at = 0;
            e.machine = machine.clone();
            e.cards.set_machine((*machine).clone());
            return Ok(Feed {
                hub: self.clone(),
                machine,
                replay_wake: e.replay_wake.clone(),
                owner,
            });
        }
        if machines.len() >= self.machine_cap {
            let oldest = machines
                .iter()
                .filter(|(_, e)| e.owner == 0)
                .min_by_key(|(_, e)| e.detached_at)
                .map(|(node, _)| node.clone());
            let Some(oldest) = oldest else {
                return Err(AttachError::Full);
            };
            if let Some(e) = machines.remove(&oldest) {
                self.finish_left(e.machine, e.cards.generation().clone());
            }
        }
        let mut cards = MachineCards::new((*machine).clone(), self.cap);
        if self.mirror.is_some() {
            cards.enable_mirror();
        }
        let replay_wake = Arc::new(tokio::sync::Notify::new());
        machines.insert(
            machine.node_id.clone(),
            Entry {
                cards,
                replay_wake: replay_wake.clone(),
                machine: machine.clone(),
                synced: false,
                reachable: true,
                owner,
                detached_at: 0,
                rollups: None,
            },
        );
        Ok(Feed {
            hub: self.clone(),
            machine,
            replay_wake,
            owner,
        })
    }

    /// Pin a thread on an attached machine and wake its card link if replay is needed.
    pub fn pin_thread(&self, node_id: &str, id: ThreadId) -> bool {
        let mut machines = self.lock();
        let Some(entry) = machines.get_mut(node_id) else {
            return false;
        };
        entry.cards.pin(id);
        if entry.cards.needs_replay() {
            entry.replay_wake.notify_one();
        }
        true
    }

    /// Machines in this hub and whether each currently holds the requested thread card.
    /// This reads the per-machine indexes without copying the cards themselves.
    pub fn thread_machines(&self, id: &ThreadId) -> Vec<(Arc<MachineRef>, bool)> {
        self.lock()
            .values()
            .map(|entry| (entry.machine.clone(), entry.cards.contains_thread(id)))
            .collect()
    }

    /// Detached (non-destructive): the machine's link was closed by this host's resource policy, the machine is still
    /// a member. Its feed stops owning it at once (a later write or drop of that feed changes nothing), its cards,
    /// generation and remote cursor stay, a replay staged by the closed link is dropped, and subscribers see it as
    /// unreachable (no reset, no card removed). False when the machine is not held or already detached.
    pub fn detach(&self, node_id: &str) -> bool {
        let at = self.token();
        let mut machines = self.lock();
        let Some(e) = machines.get_mut(node_id).filter(|e| e.owner != 0) else {
            return false;
        };
        e.owner = 0;
        e.detached_at = at;
        e.cards.disconnected();
        if let Some(mirror) = &self.mirror {
            let at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64;
            mirror.enqueue(MirrorChange::Detached {
                node_id: node_id.to_owned(),
                at_ms,
            });
        }
        if std::mem::replace(&mut e.reachable, false) {
            if e.cards.inbox_len() > 0 {
                self.bump_inbox();
            }
            self.publish(RemoteEvent::Reachable {
                node_id: node_id.to_owned(),
                reachable: false,
            });
        }
        true
    }

    /// Left (purge): the machine is no longer a member (forget, unpair, disabled, removed from Pen, its identity
    /// rotated, host stop). Synchronous, so an immediate reattach never races an aborted link task's delayed
    /// [Feed::drop]; every subscription gets the machine's one scoped reset. True if the machine was held.
    pub fn forget(&self, node_id: &str) -> bool {
        let mut machines = self.lock();
        let gone = machines.remove(node_id);
        if let Some(e) = gone {
            if e.reachable && e.cards.inbox_len() > 0 {
                self.bump_inbox();
            }
            self.finish_left(e.machine, e.cards.generation().clone());
            true
        } else {
            false
        }
    }

    /// Left for every machine, attached or detached (host stop): each gets its one scoped reset.
    pub fn forget_all(&self) {
        let mut machines = self.lock();
        let mut had_inbox = false;
        for (_, e) in std::mem::take(&mut *machines) {
            had_inbox |= e.reachable && e.cards.inbox_len() > 0;
            self.finish_left(e.machine, e.cards.generation().clone());
        }
        if had_inbox {
            self.bump_inbox();
        }
    }

    /// Explicitly forget persisted state, independently of whether this hub still holds it.
    pub fn purge_mirror(&self, node_id: &str) {
        if let Some(mirror) = &self.mirror {
            mirror.enqueue(MirrorChange::Purge {
                node_id: node_id.to_owned(),
            });
        }
    }

    /// Caller holds the machines lock (events go out in change order; lock order: machines, then left).
    fn finish_left(&self, machine: Arc<MachineRef>, generation: Epoch) {
        {
            let mut left = self.left.lock().unwrap_or_else(|p| p.into_inner());
            left.record(machine.clone());
        }
        self.publish(RemoteEvent::Left {
            machine,
            generation,
        });
    }

    /// What a subscription gets for its remote cursor entries (`None`: a subscription without a cursor; the
    /// entries must be sorted by node id, as the contract reads them). Copied under the lock; the caller sends it.
    pub fn answer(&self, after: Option<&[RemoteCardCursor]>) -> RemoteAnswer {
        let machines = self.lock();
        let entry_of = |node: &str| {
            after.and_then(|list| {
                list.binary_search_by(|c| c.node_id.as_str().cmp(node))
                    .ok()
                    .map(|i| &list[i])
            })
        };
        let mut answer = RemoteAnswer::default();
        for (node, e) in machines.iter() {
            let generation = e.cards.generation();
            let (reset, changes) = match entry_of(node) {
                Some(c) => match e.cards.catch_up(&c.epoch, c.card_seq) {
                    Ok(changes) => (None, changes),
                    Err(_) => {
                        let reason = if c.epoch != *generation {
                            ResetReason::EpochChanged
                        } else if c.card_seq > e.cards.seq() {
                            ResetReason::InvalidCursor
                        } else {
                            ResetReason::TooFarBehind
                        };
                        (Some(reason), every(&e.cards))
                    }
                },
                // a cursor without an entry for this machine: reset, then every card (lane C (b), 2026-11-30)
                None if after.is_some() => (Some(ResetReason::EpochChanged), every(&e.cards)),
                None => (None, every(&e.cards)),
            };
            answer.machines.push(MachineAnswer {
                machine: e.machine.clone(),
                cursor: RemoteCardCursor {
                    node_id: node.clone(),
                    epoch: generation.clone(),
                    card_seq: e.cards.seq(),
                },
                reset,
                changes,
                synced: e.synced,
                reachable: e.reachable,
                omitted: e.cards.omitted(),
            });
        }
        if let Some(list) = after {
            let left = self.left.lock().unwrap_or_else(|p| p.into_inner());
            answer.gone = list
                .iter()
                .filter(|c| !machines.contains_key(&c.node_id))
                .map(|c| {
                    let machine = left.get(&c.node_id).unwrap_or_else(|| {
                        Arc::new(MachineRef {
                            node_id: c.node_id.clone(),
                            name: c.node_id.clone(),
                        })
                    });
                    (machine, c.epoch.clone())
                })
                .collect();
        }
        answer
    }

    /// Every card the host holds of one machine and where that leaves a subscription (no reset decided here): for a
    /// subscription that must start that machine over. None when the machine is not held.
    pub fn answer_one(&self, node_id: &str) -> Option<MachineAnswer> {
        let machines = self.lock();
        let e = machines.get(node_id)?;
        Some(MachineAnswer {
            machine: e.machine.clone(),
            cursor: RemoteCardCursor {
                node_id: node_id.to_owned(),
                epoch: e.cards.generation().clone(),
                card_seq: e.cards.seq(),
            },
            reset: None,
            changes: every(&e.cards),
            synced: e.synced,
            reachable: e.reachable,
            omitted: e.cards.omitted(),
        })
    }

    /// Per machine counters, sorted by node id.
    pub fn counters(&self) -> Vec<MachineCounters> {
        self.lock()
            .iter()
            .map(|(node, e)| MachineCounters {
                node_id: node.clone(),
                held: e.cards.len(),
                omitted: e.cards.omitted(),
                replays: e.cards.replays(),
                seq: e.cards.seq(),
                synced: e.synced,
                reachable: e.reachable,
                attached: e.owner != 0,
            })
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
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

fn every(cards: &MachineCards) -> Vec<CardChange> {
    cards.cards().into_iter().map(CardChange::Changed).collect()
}

/// The only writer of one machine's projection (its link task holds it across reconnects).
pub struct Feed {
    hub: Arc<RemoteCards>,
    machine: Arc<MachineRef>,
    replay_wake: Arc<tokio::sync::Notify>,
    /// This feed's token: it writes its machine only while the hub entry names it as owner.
    owner: u64,
}

impl Feed {
    pub(crate) fn bots_changed(&self) {
        if self
            .hub
            .lock()
            .get(&self.machine.node_id)
            .is_some_and(|e| e.owner == self.owner)
        {
            let _ = self.hub.bots.send(self.machine.clone());
        }
    }

    /// The machine runs a build that reports no rows: the ones it sent before would stay as they are for good.
    pub(crate) fn forget_rollups(&self) {
        let mut machines = self.hub.lock();
        if let Some(e) = machines
            .get_mut(&self.machine.node_id)
            .filter(|e| e.owner == self.owner)
            && e.rollups.take().is_some()
        {
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    /// Take the machine's own counts per group.
    pub fn rollups(&self, frames: Vec<RollupFrame>) {
        if frames.is_empty() {
            return;
        }
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(&self.machine.node_id)
            .filter(|e| e.owner == self.owner)
        else {
            return;
        };
        let mut moved = false;
        for frame in frames {
            moved |= MachineRollups::apply(&mut e.rollups, frame);
        }
        if moved {
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    pub(crate) fn replay_wake(&self) -> Arc<tokio::sync::Notify> {
        self.replay_wake.clone()
    }

    pub fn machine(&self) -> &MachineRef {
        &self.machine
    }

    /// Apply a batch of the machine's frames (everything ready on its socket) under one lock and publish the changes
    /// as one event before releasing it. `f` returns the changes and anything else the caller wants back (e.g.
    /// `resume_from`).
    pub fn apply<R>(&mut self, f: impl FnOnce(&mut MachineCards) -> (Vec<CardChange>, R)) -> R {
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(&self.machine.node_id)
            .filter(|e| e.owner == self.owner)
        else {
            drop(machines);
            // a feed that no longer owns its machine (detached or gone) writes into a throwaway projection
            let mut detached = MachineCards::new((*self.machine).clone(), self.hub.cap);
            let (_, r) = f(&mut detached);
            return r;
        };
        let omitted_before = e.cards.omitted();
        let inbox_rev_before = e.cards.inbox_revision();
        let (changes, r) = f(&mut e.cards);
        if e.reachable && e.cards.inbox_revision() != inbox_rev_before {
            self.hub.bump_inbox();
        }
        if let Some(mirror) = &self.hub.mirror {
            for op in e.cards.take_mirror() {
                mirror.enqueue(op);
            }
        }
        let was_synced = e.synced;
        e.synced |= e.cards.resume_from().is_some();
        // a change in how many cards are left out alone is news too: remotesTruncated (review of 25fac5f8ee1, P2 3)
        let news =
            !changes.is_empty() || e.synced != was_synced || e.cards.omitted() != omitted_before;
        if news {
            self.hub.publish(RemoteEvent::Changes {
                machine: self.machine.clone(),
                generation: e.cards.generation().clone(),
                seq: e.cards.seq(),
                changes: changes.into(),
                synced: e.synced,
                omitted: e.cards.omitted(),
            });
        }
        let watched = e.cards.take_watched();
        if !watched.is_empty() {
            self.hub.publish(RemoteEvent::Watched {
                machine: self.machine.clone(),
                generation: e.cards.generation().clone(),
                changes: watched.into(),
            });
        }
        r
    }

    /// The machine's link went up or down.
    pub fn set_reachable(&mut self, reachable: bool) {
        let mut machines = self.hub.lock();
        let Some(e) = machines
            .get_mut(&self.machine.node_id)
            .filter(|e| e.owner == self.owner)
        else {
            return;
        };
        if std::mem::replace(&mut e.reachable, reachable) != reachable {
            if e.cards.inbox_len() > 0 {
                self.hub.bump_inbox();
            }
            self.hub.rollup_seq.send_modify(|n| *n = n.wrapping_add(1));
            self.hub.publish(RemoteEvent::Reachable {
                node_id: self.machine.node_id.clone(),
                reachable,
            });
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let mut machines = self.hub.lock();
        if machines
            .get(&self.machine.node_id)
            .is_some_and(|e| e.owner == self.owner)
            && let Some(e) = machines.remove(&self.machine.node_id)
        {
            if e.reachable && e.cards.inbox_len() > 0 {
                self.hub.bump_inbox();
            }
            self.hub
                .finish_left(self.machine.clone(), e.cards.generation().clone());
        }
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
