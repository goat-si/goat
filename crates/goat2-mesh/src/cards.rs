//! One remote machine's cards as this host holds them (R-D; owner option B 2026-11-30; PRD perf.md #14 inv. 2-3).
//! The host numbers the machine's cards itself: `seq` rises across the machine's own epoch changes, and
//! `generation` names this projection, so a client cursor `{generation, seq}` stays valid until the projection
//! starts over (contract `RemoteCardCursor`). Every live operation touches only the cards it changes (maps keyed by
//! thread and ordered by seq): a catch-up is one range read, never a scan of the machine's cards. A remote store
//! that changes epoch replays its cards; the projection diffs that replay against what it held and reports only
//! the differences, so clients see card changes and removals, never a reset.
//!
//! Order: a machine's host once delivered two threads' cards out of seq order; since goat2-host-core
//! `core::card_forward` one forwarder relays every live card in cardSeq order across threads (also its catch-up
//! after a lag), so after `cards_caught_up` live frames arrive in seq order (goat2-host-ws `CardsSeen` docs). Each
//! thread is still judged against its own last seq (that also drops a live card the answer already covered);
//! removed threads keep a bounded record whose oldest entries raise a floor; anything sent twice is refused by its
//! thread's fence (reviews of bac49cdf4da, fad8e6032ff and 9a996bac840). In memory the projection resumes from its
//! last `cards_caught_up` cursor; the disk mirror (FLEET-WIRE-2) saves the newest source seq applied after that
//! cursor, which the ordered relay makes a cursor no card below it is still owed to.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;

use goat2_contracts::{Epoch, MachineRef, ThreadCard, ThreadId};

mod apply;
mod replay;
mod types;

pub use types::{
    CardChange, CardLabels, InboxParentMeta, MAX_HOT_CARDS, MAX_PINNED_CARDS,
    MAX_PROTECTED_OVERFLOW, MAX_REMOVALS, MirrorChange, Unservable, is_active_card, is_inbox_card,
    is_protected_card,
};
pub(crate) use types::{DEFAULT_HOT_CARDS, ReplayReason, label};
use types::{Fences, Held, Rank, Staging, new_generation};

pub struct MachineCards {
    machine: Arc<MachineRef>,
    /// This host's own labels for the machine's cards ([Self::label]); shared by the hub's projections.
    labels: Arc<std::sync::OnceLock<CardLabels>>,
    generation: Epoch,
    last_seq: u64,
    cap: NonZeroUsize,
    /// Hard upper bound on non-pinned held cards (protected overflow ceiling >= `cap`).
    protected_cap: NonZeroUsize,
    /// The machine's store epoch and its last `cards_caught_up` cursor: where to resubscribe from.
    remote: Option<(Epoch, u64)>,
    fences: Fences,
    held: HashMap<ThreadId, Held>,
    /// seq -> (thread, held): held cards (true) and removals (false).
    by_seq: BTreeMap<u64, (ThreadId, bool)>,
    seq_of: HashMap<ThreadId, u64>,
    /// Seqs of the removals in `by_seq`, oldest first.
    gone: BTreeSet<u64>,
    /// Catch-up from a seq below this is unservable.
    floor: u64,
    /// Held cards, least wanted first (see [Rank]).
    by_activity: BTreeSet<Rank>,
    /// Threads the machine has that this projection leaves out (over the cap): ids only. Memory: held cards up to
    /// the cap, one id and one seq per thread the machine has, removal records up to [MAX_REMOVALS], and during a
    /// replay the replayed cards themselves until `caught_up` (review of 9a996bac840, cc-02 P2 5).
    omitted: BTreeSet<ThreadId>,
    /// Subset of `omitted` that were protected cards evicted/rejected past `protected_cap`.
    omitted_protected: BTreeSet<ThreadId>,
    /// Omitted card count restored from SQLite cache hydration after a restart, cleared once a
    /// full replay (`commit`) recomputes the exact `omitted` set.
    hydrated_omitted: u64,
    /// Held threads with an active `needs_you` request (non-fenced): O(K) hub inbox fan-in without
    /// scanning all held cards across 100 machines.
    inbox_ids: BTreeSet<ThreadId>,
    /// Reference counts of parent thread ids referenced by cards in `inbox_ids`, so parent title/bot
    /// changes also advance `inbox_revision`.
    inbox_parents: HashMap<ThreadId, usize>,
    /// Bounded parent title/bot metadata preserved for parents referenced by `inbox_parents` when
    /// the parent card itself is evicted or omitted under cap pressure.
    inbox_parent_meta: HashMap<ThreadId, InboxParentMeta>,
    /// Bumped only when an inbox-projected card (or its parent's title/bot) changes.
    inbox_revision: u64,
    pins: VecDeque<ThreadId>,
    /// Threads clients paged in from the owner: a change to one this projection leaves out is reported in
    /// `watched_out`, never held.
    watched: crate::rollups::Watched,
    watched_out: Vec<CardChange>,
    staging: Option<Staging>,
    /// The stream did not match what began it: every frame is ignored until a new replay begins.
    rejected: bool,
    /// A place may be better filled by a card left out: a replay would refill the projection.
    refill: bool,
    /// The refill is for a card a person opened: it does not wait for its turn.
    refill_now: bool,
    /// Replays committed for this machine since the projection began (owner 2026-11-30, perf.md #14: a machine that
    /// replays more than a few times an hour means the cap needs a bounded keep-list of the best left-out cards).
    replays: u64,
    mirror_enabled: bool,
    mirror_seq: u64,
    mirror_pending: Vec<MirrorChange>,
}

impl MachineCards {
    /// An empty projection of `machine` holding at most [`MAX_HOT_CARDS`] cards.
    pub fn with_default_cap(machine: MachineRef) -> Self {
        Self::new(machine, DEFAULT_HOT_CARDS)
    }

    /// An empty projection of `machine` holding at most `cap` quiet cards (and up to
    /// `cap + MAX_PROTECTED_OVERFLOW` non-pinned protected cards).
    pub fn new(machine: MachineRef, cap: NonZeroUsize) -> Self {
        Self::new_arc(Arc::new(machine), cap)
    }

    pub(crate) fn new_arc(machine: Arc<MachineRef>, cap: NonZeroUsize) -> Self {
        let protected_cap =
            NonZeroUsize::new(cap.get().saturating_add(MAX_PROTECTED_OVERFLOW)).unwrap_or(cap);
        Self::with_protected_cap_arc(machine, cap, protected_cap)
    }

    /// An empty projection with explicit quiet `cap` and hard non-pinned `protected_cap` (>= `cap`).
    pub fn with_protected_cap(
        machine: MachineRef,
        cap: NonZeroUsize,
        protected_cap: NonZeroUsize,
    ) -> Self {
        Self::with_protected_cap_arc(Arc::new(machine), cap, protected_cap)
    }

    fn with_protected_cap_arc(
        machine: Arc<MachineRef>,
        cap: NonZeroUsize,
        protected_cap: NonZeroUsize,
    ) -> Self {
        MachineCards {
            machine,
            labels: Arc::default(),
            generation: new_generation(),
            last_seq: 0,
            cap,
            protected_cap: protected_cap.max(cap),
            remote: None,
            fences: Fences::default(),
            held: HashMap::new(),
            by_seq: BTreeMap::new(),
            seq_of: HashMap::new(),
            gone: BTreeSet::new(),
            floor: 0,
            by_activity: BTreeSet::new(),
            omitted: BTreeSet::new(),
            omitted_protected: BTreeSet::new(),
            hydrated_omitted: 0,
            inbox_ids: BTreeSet::new(),
            inbox_parents: HashMap::new(),
            inbox_parent_meta: HashMap::new(),
            inbox_revision: 0,
            pins: VecDeque::new(),
            watched: Default::default(),
            watched_out: Vec::new(),
            staging: None,
            rejected: false,
            refill: false,
            refill_now: false,
            replays: 0,
            mirror_enabled: false,
            mirror_seq: 0,
            mirror_pending: Vec::new(),
        }
    }

    /// Restore source-numbered cards into a fresh hub-local projection.
    pub fn hydrated(
        machine: MachineRef,
        cap: NonZeroUsize,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    ) -> Self {
        Self::hydrated_with_omitted(machine, cap, epoch, seq, cards, 0)
    }

    /// Restore source-numbered cards plus any persisted cache-evicted `omitted_count` so partial
    /// fleet coverage survives a Hub restart until the next full replay.
    pub fn hydrated_with_omitted(
        machine: MachineRef,
        cap: NonZeroUsize,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        omitted_count: u64,
    ) -> Self {
        Self::hydrated_arc_with_omitted(Arc::new(machine), cap, epoch, seq, cards, omitted_count)
    }

    pub(crate) fn hydrated_arc_with_omitted(
        machine: Arc<MachineRef>,
        cap: NonZeroUsize,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        omitted_count: u64,
    ) -> Self {
        let mut result = Self::new_arc(machine, cap);
        result.begin_replay();
        for card in cards {
            result.changed(card);
        }
        result.caught_up(epoch, seq);
        result.hydrated_omitted = omitted_count;
        result
    }

    pub(crate) fn enable_mirror(&mut self) {
        self.mirror_enabled = true;
        self.mirror_seq = self.remote.as_ref().map_or(0, |(_, seq)| *seq);
    }

    pub(crate) fn set_machine_arc(&mut self, machine: Arc<MachineRef>) {
        self.machine = machine;
    }

    pub(crate) fn into_generation(self) -> Epoch {
        self.generation
    }

    pub(crate) fn take_mirror(&mut self) -> Vec<MirrorChange> {
        std::mem::take(&mut self.mirror_pending)
    }

    pub(super) fn mirror_delta(
        &mut self,
        seq: u64,
        cards: Vec<ThreadCard>,
        removals: Vec<(ThreadId, u64)>,
    ) {
        if !self.mirror_enabled {
            return;
        }
        if let Some((epoch, caught_up)) = &self.remote {
            self.mirror_seq = self.mirror_seq.max(*caught_up).max(seq);
            self.mirror_pending.push(MirrorChange::Delta {
                machine: (*self.machine).clone(),
                epoch: epoch.clone(),
                seq: self.mirror_seq,
                cards,
                removals,
            });
        }
    }

    pub fn generation(&self) -> &Epoch {
        &self.generation
    }

    /// The newest seq of this projection (the client cursor after a full catch-up).
    pub fn seq(&self) -> u64 {
        self.last_seq
    }

    /// Where to resubscribe to the machine from. `None`: resubscribe without a cursor, after
    /// [Self::begin_replay] (nothing applied yet, a replay cut short or rejected, or a refill wanted).
    pub fn resume_from(&self) -> Option<(Epoch, u64)> {
        if self.needs_replay() {
            return None;
        }
        self.remote.clone()
    }

    /// True when the machine's cards must be replayed from the start; the link owner checks it after every event
    /// and, while the link is open, resubscribes without a cursor at once.
    pub fn needs_replay(&self) -> bool {
        // a replay already under way is the answer, not a reason to start another (review of 9a996bac840, cc-02 P1 2)
        (self.refill || self.rejected) && self.staging.is_none()
    }

    /// Why the cards must be replayed ([Self::needs_replay]), when they must.
    pub(crate) fn replay_reason(&self) -> Option<ReplayReason> {
        self.needs_replay().then_some(if self.rejected {
            ReplayReason::Rejected
        } else if self.refill_now {
            ReplayReason::Opened
        } else {
            ReplayReason::Refill
        })
    }

    /// Keep a requested card in addition to the hot-card budget.
    pub fn pin(&mut self, id: ThreadId) {
        if self.pins.contains(&id) {
            return;
        }
        let expired = if self.pins.len() == MAX_PINNED_CARDS {
            self.pins.pop_front()
        } else {
            None
        };
        if self.omitted.contains(&id) || (self.hydrated_omitted > 0 && !self.held.contains_key(&id))
        {
            self.refill = true;
            self.refill_now = true;
        }
        self.pins.push_back(id);
        if expired.is_some() && self.nonpinned_held() > self.protected_cap.get() {
            self.refill = true;
        }
    }

    /// Report later changes of these threads also while they are left out.
    pub fn watch(&mut self, ids: impl IntoIterator<Item = ThreadId>) {
        for id in ids {
            self.watched.add(id);
        }
    }

    /// Changes of watched threads that are left out, since the last call.
    pub fn take_watched(&mut self) -> Vec<CardChange> {
        let mut out = std::mem::take(&mut self.watched_out);
        // A thread that is held again was told of with the held cards, in a newer version.
        out.retain(|change| match change {
            CardChange::Changed(card) => !self.held.contains_key(&card.id),
            CardChange::Removed { thread_id, .. } => !self.held.contains_key(thread_id),
        });
        out
    }

    /// Whether the machine has this thread and this projection leaves it out.
    pub fn leaves_out(&self, id: &ThreadId) -> bool {
        self.omitted.contains(id)
    }

    /// Whether the machine told of a later change than `remote_seq` to a thread that is left out.
    pub fn is_behind(&self, id: &ThreadId, remote_seq: u64) -> bool {
        !self.held.contains_key(id)
            && self
                .fences
                .last
                .get(id)
                .is_some_and(|last| *last > remote_seq)
    }

    pub(super) fn report_watched(&mut self, mut card: ThreadCard) {
        if !self.held.contains_key(&card.id) && self.watched.contains(&card.id) {
            card.card_seq = self.next();
            card.machine = Some((*self.machine).clone());
            self.watched_out.push(CardChange::Changed(Arc::new(card)));
        }
    }

    pub(super) fn report_watched_removal(&mut self, id: &ThreadId) {
        if !self.held.contains_key(id) && self.watched.contains(id) {
            let card_seq = self.next();
            self.watched_out.push(CardChange::Removed {
                thread_id: id.clone(),
                card_seq,
            });
        }
    }

    /// Cards of the machine this projection leaves out.
    pub fn omitted(&self) -> u64 {
        (self.omitted.len() as u64).saturating_add(self.hydrated_omitted)
    }

    /// Protected (`needs_you` / active) cards omitted because non-pinned protected retention hit
    /// `protected_cap`.
    pub fn protected_omitted(&self) -> u64 {
        self.omitted_protected.len() as u64
    }

    /// Replays committed so far (the host reports it in its perf/stall record).
    pub fn replays(&self) -> u64 {
        self.replays
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// Everything after `after` in this projection's order: current cards and removals.
    pub fn catch_up(&self, generation: &Epoch, after: u64) -> Result<Vec<CardChange>, Unservable> {
        if *generation != self.generation || after > self.last_seq || after < self.floor {
            return Err(Unservable);
        }
        Ok(self
            .by_seq
            .range(after + 1..)
            .map(|(seq, (id, live))| match (live, self.held.get(id)) {
                (true, Some(h)) => CardChange::Changed(h.card.clone()),
                _ => CardChange::Removed {
                    thread_id: id.clone(),
                    card_seq: *seq,
                },
            })
            .collect())
    }

    /// Whether this projection currently holds the thread's card.
    pub fn contains_thread(&self, id: &ThreadId) -> bool {
        self.held.contains_key(id)
    }

    /// Look up one held card in O(1).
    pub fn card(&self, id: &ThreadId) -> Option<Arc<ThreadCard>> {
        self.held.get(id).map(|h| h.card.clone())
    }

    /// Look up parent title/bot metadata for an inbox child's parent, falling back to the bounded
    /// metadata cache when the quiet parent card itself was evicted under cap pressure.
    pub fn inbox_parent_meta(&self, id: &ThreadId) -> Option<InboxParentMeta> {
        if let Some(h) = self.held.get(id) {
            return Some(InboxParentMeta {
                title: h.card.title.clone(),
                bot_id: h.card.bot_id.clone(),
            });
        }
        self.inbox_parent_meta.get(id).cloned()
    }

    /// Held cards currently projecting into the Hub's remote inbox.
    pub fn inbox_len(&self) -> usize {
        self.inbox_ids.len()
    }

    /// Monotonic revision bumped only when this machine's inbox projection changes.
    pub fn inbox_revision(&self) -> u64 {
        self.inbox_revision
    }

    /// Only the held cards with an open `needs_you` request, in O(K) without scanning quiet cards.
    pub fn inbox_cards(&self) -> Vec<Arc<ThreadCard>> {
        self.inbox_ids
            .iter()
            .filter_map(|id| self.held.get(id).map(|h| h.card.clone()))
            .collect()
    }

    /// Iterate over all held cards without cloning the collection.
    pub fn iter_cards(&self) -> impl Iterator<Item = &Arc<ThreadCard>> {
        self.held.values().map(|h| &h.card)
    }

    /// Every held card in seq order (a client starting from nothing).
    pub fn cards(&self) -> Vec<Arc<ThreadCard>> {
        self.by_seq
            .values()
            .filter_map(|(id, live)| live.then(|| self.held.get(id)).flatten())
            .map(|h| h.card.clone())
            .collect()
    }

    pub(super) fn next(&mut self) -> u64 {
        self.last_seq += 1;
        self.last_seq
    }

    pub(super) fn nonpinned_held(&self) -> usize {
        let pinned_held = self
            .pins
            .iter()
            .filter(|id| self.held.contains_key(*id))
            .count();
        self.held.len().saturating_sub(pinned_held)
    }
}

#[cfg(test)]
#[path = "cards_tests.rs"]
mod tests;
