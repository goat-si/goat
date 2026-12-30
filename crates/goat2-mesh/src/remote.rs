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

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    Epoch, MachineRef, RemoteCardCursor, RemoteCardsTruncated, ResetReason, ThreadCard, ThreadId,
};
use tokio::sync::{broadcast, watch};

use crate::cards::{CardChange, MachineCards, MirrorChange};
pub use crate::cards::{InboxParentMeta, MAX_HOT_CARDS};
use crate::rollups::MachineRollups;

#[path = "remote_groups.rs"]
mod groups;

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

type UnlinkedInboxEntry = (Arc<MachineRef>, u64, u32, Vec<Arc<ThreadCard>>);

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

/// Bounded O(1) lookup table for recently departed machines.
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
        if self.order.len() > self.max_entries * 2 {
            self.order
                .retain(|(s, id)| self.by_id.get(id).is_some_and(|(cur, _)| cur == s));
        }
    }

    fn get(&self, node_id: &str) -> Option<Arc<MachineRef>> {
        self.by_id.get(node_id).map(|(_, m)| m.clone())
    }
}

/// One machine's open `needs_you` cards and immediate parent metadata, collected in O(K).
#[derive(Debug, Clone)]
pub struct RemoteInboxMachine {
    pub machine: Arc<MachineRef>,
    pub cards: Vec<Arc<ThreadCard>>,
    pub parents: HashMap<ThreadId, InboxParentMeta>,
}

pub struct RemoteCards {
    machines: Mutex<BTreeMap<String, Entry>>,
    unlinked_inbox: Mutex<BTreeMap<String, UnlinkedInboxEntry>>,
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
        if !changes.is_empty() {
            self.publish(RemoteEvent::Changes {
                machine: entry.machine.clone(),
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

    fn unlinked(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, UnlinkedInboxEntry>> {
        self.unlinked_inbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Update Plane-1 `needs_you` summaries for an unlinked or detached peer.
    pub fn set_unlinked_inbox(
        &self,
        machine: MachineRef,
        cards: Vec<Arc<ThreadCard>>,
        overflow: u32,
    ) {
        let (node_id, token) = (machine.node_id.clone(), self.token());
        let mut machines = self.lock();
        let (detached, attached_synced, was_retained, detached_at) =
            match machines.get_mut(&node_id) {
                Some(e) if e.owner == 0 => (
                    true,
                    false,
                    std::mem::replace(&mut e.inbox_retained, true),
                    e.detached_at,
                ),
                Some(e) => (false, e.synced, e.inbox_retained, e.detached_at),
                None => (false, false, false, 0),
            };
        let mut live = self.unlinked();
        let changed = if cards.is_empty() && !detached {
            live.remove(&node_id)
                .is_some_and(|(_, _, _, o)| !o.is_empty())
        } else {
            let prev = live.get(&node_id);
            let same = prev.is_some_and(|(m, _, o, c)| {
                m.as_ref() == &machine && *o == overflow && *c == cards
            });
            let first = detached && prev.is_none_or(|(_, at, _, _)| *at <= detached_at);
            live.insert(node_id, (Arc::new(machine), token, overflow, cards));
            !attached_synced && (!same || !was_retained || first)
        };
        drop((live, machines));
        if changed {
            self.bump_inbox();
        }
    }

    /// Clear Plane-1 unlinked inbox summaries and detached retained inbox for an offline/unreachable peer.
    pub fn clear_unlinked_inbox(&self, node_id: &str) {
        let (mut machines, mut live) = (self.lock(), self.unlinked());
        let live_had = live
            .remove(node_id)
            .is_some_and(|(_, _, _, c)| !c.is_empty());
        let detached_had = machines.get_mut(node_id).is_some_and(|e| {
            e.owner == 0
                && std::mem::replace(&mut e.inbox_retained, false)
                && e.cards.inbox_len() > 0
        });
        drop((live, machines));
        if live_had || detached_had {
            self.bump_inbox();
        }
    }

    /// Collects open `needs_you` cards across reachable, policy-detached, and unlinked peers.
    pub fn inbox_snapshot(&self) -> Vec<RemoteInboxMachine> {
        let (machines, live) = (self.lock(), self.unlinked());
        let mut out = Vec::new();
        for (node_id, entry) in machines
            .iter()
            .filter(|(_, e)| e.reachable || e.inbox_retained)
        {
            let mut cards = entry.cards.inbox_cards();
            if (entry.owner == 0 || entry.inbox_retained)
                && let Some((_, at, ov, lh)) = live.get(node_id)
                && *at > entry.detached_at
            {
                if *ov == 0 {
                    let keep: HashSet<&ThreadId> = lh.iter().map(|c| &c.id).collect();
                    cards.retain(|c| keep.contains(&c.id));
                }
                let held: HashSet<ThreadId> = cards.iter().map(|c| c.id.clone()).collect();
                cards.extend(lh.iter().filter(|c| !held.contains(&c.id)).cloned());
            } else if entry.reachable
                && !entry.synced
                && cards.is_empty()
                && let Some((_, _, _, lh)) = live.get(node_id)
            {
                cards.extend(lh.iter().cloned());
            }
            if cards.is_empty() {
                continue;
            }
            let parents = cards
                .iter()
                .filter_map(|c| c.parent.as_ref())
                .filter_map(|p| {
                    Some((
                        p.thread_id.clone(),
                        entry.cards.inbox_parent_meta(&p.thread_id)?,
                    ))
                })
                .collect();
            out.push(RemoteInboxMachine {
                machine: entry.machine.clone(),
                cards,
                parents,
            });
        }
        out.extend(
            live.iter()
                .filter(|(id, (_, _, _, c))| !machines.contains_key(*id) && !c.is_empty())
                .map(|(_, (m, _, _, c))| RemoteInboxMachine {
                    machine: m.clone(),
                    cards: c.clone(),
                    parents: HashMap::new(),
                }),
        );
        out.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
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

    /// Atomically validates machine existence (`node_id`), visits held cards, and returns omitted count.
    pub fn visit_cards_with_omitted(
        &self,
        node_id: Option<&str>,
        allowed_nodes: Option<&HashSet<&str>>,
        mut f: impl FnMut(&Arc<MachineRef>, &Arc<ThreadCard>),
    ) -> Option<u32> {
        let machines = self.lock();
        if let Some(node) = node_id {
            let entry = machines.get(node)?;
            entry.cards.iter_cards().for_each(|c| f(&entry.machine, c));
            return Some(u32::try_from(entry.cards.omitted()).unwrap_or(u32::MAX));
        }
        let mut total = 0u64;
        for (id, entry) in machines.iter() {
            if allowed_nodes.is_some_and(|a| !a.contains(id.as_str())) {
                continue;
            }
            total = total.saturating_add(entry.cards.omitted());
            entry.cards.iter_cards().for_each(|c| f(&entry.machine, c));
        }
        Some(u32::try_from(total).unwrap_or(u32::MAX))
    }

    /// Visits held cards across one machine or all machines under a single lock.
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

    fn evict_oldest_detached_locked(
        &self,
        machines: &mut BTreeMap<String, Entry>,
    ) -> Result<(), AttachError> {
        if machines.len() < self.machine_cap {
            return Ok(());
        }
        let oldest = machines
            .iter()
            .filter(|(_, e)| e.owner == 0)
            .min_by_key(|(_, e)| e.detached_at)
            .map(|(node, _)| node.clone())
            .ok_or(AttachError::Full)?;
        if let Some(e) = machines.remove(&oldest) {
            if (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0 {
                self.bump_inbox();
            }
            self.finish_left(e.machine, e.cards.generation().clone());
        }
        Ok(())
    }

    fn init_projection(&self, cards: &mut MachineCards) {
        if self.mirror.is_some() {
            cards.enable_mirror();
        }
        cards.share_labels(self.labels.clone());
    }

    /// Restore a cached machine as detached until its link attaches.
    pub fn hydrate_detached(
        &self,
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    ) -> Result<(), AttachError> {
        self.hydrate_detached_with_omitted(machine, epoch, seq, cards, 0)
    }

    /// Restore a cached machine plus persisted `omitted_count` as detached until its link attaches.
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
        self.evict_oldest_detached_locked(&mut machines)?;
        let mut projection = MachineCards::hydrated_with_omitted(
            machine.clone(),
            self.cap,
            epoch,
            seq,
            cards,
            omitted_count,
        );
        self.init_projection(&mut projection);
        projection.relabel_all();
        let has_inbox = projection.inbox_len() > 0;
        machines.insert(
            machine.node_id.clone(),
            Entry {
                machine: Arc::new(machine),
                cards: projection,
                replay_wake: Arc::new(tokio::sync::Notify::new()),
                synced: true,
                reachable: false,
                inbox_retained: true,
                owner: 0,
                detached_at: self.token(),
                rollups: None,
            },
        );
        if has_inbox {
            self.bump_inbox();
        }
        Ok(())
    }

    /// Attach `machine`'s card stream (resumes a detached projection or evicts the oldest detached).
    pub fn attach(self: &Arc<Self>, machine: MachineRef) -> Result<Feed, AttachError> {
        let (machine, owner, mut machines) = (Arc::new(machine), self.token(), self.lock());
        if let Some(e) = machines.get_mut(&machine.node_id) {
            if e.owner != 0 {
                return Err(AttachError::Attached);
            }
            e.owner = owner;
            e.machine = machine.clone();
            e.cards.set_machine((*machine).clone());
            return Ok(Feed {
                hub: self.clone(),
                machine,
                replay_wake: e.replay_wake.clone(),
                owner,
            });
        }
        self.evict_oldest_detached_locked(&mut machines)?;
        let mut cards = MachineCards::new((*machine).clone(), self.cap);
        self.init_projection(&mut cards);
        let replay_wake = Arc::new(tokio::sync::Notify::new());
        machines.insert(
            machine.node_id.clone(),
            Entry {
                cards,
                replay_wake: replay_wake.clone(),
                machine: machine.clone(),
                synced: false,
                reachable: true,
                inbox_retained: false,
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

    /// One card this hub holds of a machine, by node id.
    pub fn card(&self, node_id: &str, id: &ThreadId) -> Option<Arc<ThreadCard>> {
        self.lock().get(node_id)?.cards.card(id)
    }

    /// Specific cards held for `node_id` in O(K), ordered by `cardSeq`.
    pub fn cards_by_ids(
        &self,
        node_id: &str,
        ids: &std::collections::HashSet<ThreadId>,
    ) -> Option<(Arc<MachineRef>, Vec<Arc<ThreadCard>>)> {
        let machines = self.lock();
        let entry = machines.get(node_id)?;
        let mut cards: Vec<_> = ids.iter().filter_map(|id| entry.cards.card(id)).collect();
        cards.sort_by_key(|c| c.card_seq);
        Some((entry.machine.clone(), cards))
    }

    /// Machines in this hub and whether each holds `id`.
    pub fn thread_machines(&self, id: &ThreadId) -> Vec<(Arc<MachineRef>, bool)> {
        self.lock()
            .values()
            .map(|e| (e.machine.clone(), e.cards.contains_thread(id)))
            .collect()
    }

    /// Detached (non-destructive): policy closed the link; cards, cursor, and retained inbox stay.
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
            e.inbox_retained = true;
            self.publish(RemoteEvent::Reachable {
                node_id: node_id.to_owned(),
                reachable: false,
            });
        }
        true
    }

    /// Left (purge): machine left the mesh; every subscription gets one scoped reset.
    pub fn forget(&self, node_id: &str) -> bool {
        let mut machines = self.lock();
        let gone = machines.remove(node_id);
        let live_had = self
            .unlinked()
            .remove(node_id)
            .is_some_and(|(_, _, _, c)| !c.is_empty());
        let had = live_had
            || gone
                .as_ref()
                .is_some_and(|e| (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0);
        if had {
            self.bump_inbox();
        }
        let Some(e) = gone else { return false };
        self.finish_left(e.machine, e.cards.generation().clone());
        true
    }

    /// Left for every machine, attached or detached (host stop): each gets its one scoped reset.
    pub fn forget_all(&self) {
        let mut machines = self.lock();
        let mut live = self.unlinked();
        let mut had_inbox = live.values().any(|(_, _, _, c)| !c.is_empty());
        live.clear();
        drop(live);
        for (_, e) in std::mem::take(&mut *machines) {
            had_inbox |= (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0;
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
        if (e.reachable || e.inbox_retained) && e.cards.inbox_revision() != inbox_rev_before {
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
        let was_visible = e.reachable || e.inbox_retained;
        let was_reachable = std::mem::replace(&mut e.reachable, reachable);
        e.inbox_retained = false;
        e.detached_at = 0;
        if was_visible != e.reachable && e.cards.inbox_len() > 0 {
            self.hub.bump_inbox();
        }
        if was_reachable != reachable {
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
            if (e.reachable || e.inbox_retained) && e.cards.inbox_len() > 0 {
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
