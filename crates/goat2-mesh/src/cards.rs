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

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;

use goat2_contracts::{BotId, Epoch, MachineRef, ThreadCard, ThreadId, ThreadStatus};
use rand::RngCore as _;

/// Removal records kept for catch-up; a cursor older than the oldest one dropped is unservable.
pub const MAX_REMOVALS: usize = 4096;

/// Default per-machine hot card cap for 100-1,000 machine fleet scale.
pub const MAX_HOT_CARDS: usize = 2_000;

/// Maximum explicitly retained cards per remote machine.
pub const MAX_PINNED_CARDS: usize = 64;

/// Maximum additional non-pinned protected (`needs_you` / active) cards retained above `cap` per
/// machine before oldest protected cards (active first, then inbox) are bounded into `omitted`.
pub const MAX_PROTECTED_OVERFLOW: usize = 2_048;

/// Lightweight parent context preserved for open inbox children even when their quiet parent card
/// is evicted under cap pressure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxParentMeta {
    pub title: String,
    pub bot_id: Option<BotId>,
}

/// A change to forward to clients, numbered in this projection.
#[derive(Debug, Clone, PartialEq)]
pub enum CardChange {
    /// The current card; its `card_seq` is this projection's seq and `machine` is set.
    Changed(Arc<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
}

/// Puts what this host knows about a thread of another machine on its card: the machine's node id and the card, whose
/// `originClient` and `externalJobId` were cleared.
pub type CardLabels = Arc<dyn Fn(&str, &mut ThreadCard) + Send + Sync>;

/// Drop what the machine sent in the fields that belong to this host, and put this host's own labels there.
pub(crate) fn label(labels: &std::sync::OnceLock<CardLabels>, node: &str, card: &mut ThreadCard) {
    card.origin_client = None;
    card.external_job_id = None;
    if let Some(labels) = labels.get() {
        labels(node, card);
    }
}

/// Source-numbered changes to be persisted by the owning host.
#[derive(Debug, Clone)]
pub enum MirrorChange {
    Snapshot {
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    },
    Delta {
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        removals: Vec<(ThreadId, u64)>,
    },
    Detached {
        node_id: String,
        at_ms: i64,
    },
    Purge {
        node_id: String,
    },
}

/// A client cursor this projection cannot serve: another generation, ahead of it, or older than its removals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unservable;

struct Held {
    card: Arc<ThreadCard>,
    activity: Activity,
}

/// A replay being collected: the epoch announced with `cards_reset` (none for a cursorless resubscribe), the
/// cards so far, and the newest of the machine's seqs seen in it.
struct Staging {
    announced: Option<Epoch>,
    cards: HashMap<ThreadId, ThreadCard>,
    fences: Fences,
}

/// Why a machine's cards must be replayed from the start ([MachineCards::replay_reason]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplayReason {
    /// The stream did not match what began it.
    Rejected,
    /// A person opened a thread whose card was left out.
    Opened,
    /// A place may be better filled by a card left out.
    Refill,
}

/// The machine's last seq per thread in one epoch: held and left-out threads, and removed threads up to
/// [MAX_REMOVALS] records; dropping the oldest record raises `floor`, at or below which an unknown thread's event
/// is refused.
#[derive(Default)]
struct Fences {
    last: HashMap<ThreadId, u64>,
    removals: BTreeMap<u64, ThreadId>,
    floor: u64,
}

impl Fences {
    /// True (and recorded) when `seq` is newer than anything known for the thread.
    fn admit(&mut self, id: &ThreadId, seq: u64) -> bool {
        let fresh = match self.last.get(id) {
            Some(last) => seq > *last,
            None => seq > self.floor,
        };
        if fresh {
            self.last.insert(id.clone(), seq);
        }
        fresh
    }

    fn removed(&mut self, id: &ThreadId, seq: u64) {
        self.removals.insert(seq, id.clone());
        while self.removals.len() > MAX_REMOVALS {
            let Some((s, i)) = self.removals.pop_first() else {
                break;
            };
            if self.last.get(&i) == Some(&s) {
                self.last.remove(&i);
            }
            self.floor = self.floor.max(s);
        }
    }
}

pub struct MachineCards {
    machine: MachineRef,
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

fn new_generation() -> Epoch {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    Epoch::new(b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// Priority tier in [Activity]: inbox / `needs_you` cards outrank running/queued cards, which
/// outrank quiet cards.
const TIER_QUIET: u8 = 0;
const TIER_ACTIVE: u8 = 1;
const TIER_INBOX: u8 = 2;

/// True when the card carries an open person-attention / inbox signal and is not fenced.
pub fn is_inbox_card(card: &ThreadCard) -> bool {
    card.fenced.is_none()
        && (card.status == ThreadStatus::NeedsYou
            || card.needs_you.is_some()
            || card.open_asks > 0
            || card.open_resends.unwrap_or_default() > 0)
}

/// True when the card is actively running or queued (not fenced).
pub fn is_active_card(card: &ThreadCard) -> bool {
    card.fenced.is_none()
        && (matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued)
            || card.active_run_id.is_some())
}

/// True when the card is protected from `REMOTE_CARDS_CAP` LRU eviction (`needs_you`, inbox asks,
/// or actively running/queued).
pub fn is_protected_card(card: &ThreadCard) -> bool {
    is_inbox_card(card) || is_active_card(card)
}

/// True when the card projects into the Hub's remote inbox (`subscribe_inbox`).
fn projects_to_inbox(card: &ThreadCard) -> bool {
    card.fenced.is_none() && card.needs_you.is_some()
}

fn inbox_projection_differs(old: &ThreadCard, new: &ThreadCard) -> bool {
    old.fenced != new.fenced
        || old.needs_you != new.needs_you
        || old.needs_you_at != new.needs_you_at
        || old.title != new.title
        || old.updated_at != new.updated_at
        || old.parent != new.parent
        || old.bot_id != new.bot_id
}

fn parent_projection_differs(old: &ThreadCard, new: &ThreadCard) -> bool {
    old.title != new.title || old.bot_id != new.bot_id
}

/// Priority tier (`2` = inbox/`needs_you`, `1` = running/queued, `0` = quiet), then when it last
/// moved, as an instant (RFC 3339 strings with other offsets or precision don't sort as text;
/// review of bac49cdf4da). An unreadable time counts as the oldest. Inbox and running cards rank
/// above every quiet one and are protected from quiet-card eviction up to `protected_cap`.
type Activity = (u8, i64, u32);

/// Which cards a full projection keeps: inbox cards first, then running/queued cards, then more
/// recent activity, then the smaller thread id; the same order live and in a replay (review of
/// 9a996bac840, P2 2). Sorted ascending, the first is the one to give way.
type Rank = (Activity, Reverse<ThreadId>);

fn rank(card: &ThreadCard) -> Rank {
    (activity(card), Reverse(card.id.clone()))
}

fn activity(card: &ThreadCard) -> Activity {
    let tier = if is_inbox_card(card) {
        TIER_INBOX
    } else if is_active_card(card) {
        TIER_ACTIVE
    } else {
        TIER_QUIET
    };
    let text = card.last_activity_at.as_deref().unwrap_or(&card.updated_at);
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|t| (tier, t.timestamp(), t.timestamp_subsec_nanos()))
        .unwrap_or((tier, i64::MIN, 0))
}

/// Equal apart from the numbering the projection sets.
fn same(a: &ThreadCard, b: &ThreadCard) -> bool {
    let mut b = b.clone();
    b.card_seq = a.card_seq;
    b.machine = a.machine.clone();
    *a == b
}

pub(crate) const DEFAULT_HOT_CARDS: NonZeroUsize = match NonZeroUsize::new(MAX_HOT_CARDS) {
    Some(value) => value,
    None => panic!("MAX_HOT_CARDS must be non-zero"),
};

impl MachineCards {
    /// An empty projection of `machine` holding at most [`MAX_HOT_CARDS`] cards.
    pub fn with_default_cap(machine: MachineRef) -> Self {
        Self::new(machine, DEFAULT_HOT_CARDS)
    }

    /// An empty projection of `machine` holding at most `cap` quiet cards (and up to
    /// `cap + MAX_PROTECTED_OVERFLOW` non-pinned protected cards).
    pub fn new(machine: MachineRef, cap: NonZeroUsize) -> Self {
        let protected_cap =
            NonZeroUsize::new(cap.get().saturating_add(MAX_PROTECTED_OVERFLOW)).unwrap_or(cap);
        Self::with_protected_cap(machine, cap, protected_cap)
    }

    /// An empty projection with explicit quiet `cap` and hard non-pinned `protected_cap` (>= `cap`).
    pub fn with_protected_cap(
        machine: MachineRef,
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
        let mut result = Self::new(machine, cap);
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

    pub(crate) fn set_machine(&mut self, machine: MachineRef) {
        self.machine = machine;
    }

    pub(crate) fn take_mirror(&mut self) -> Vec<MirrorChange> {
        std::mem::take(&mut self.mirror_pending)
    }

    fn mirror_delta(&mut self, seq: u64, cards: Vec<ThreadCard>, removals: Vec<(ThreadId, u64)>) {
        if !self.mirror_enabled {
            return;
        }
        if let Some((epoch, caught_up)) = &self.remote {
            self.mirror_seq = self.mirror_seq.max(*caught_up).max(seq);
            self.mirror_pending.push(MirrorChange::Delta {
                machine: self.machine.clone(),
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

    fn report_watched(&mut self, mut card: ThreadCard) {
        if !self.held.contains_key(&card.id) && self.watched.contains(&card.id) {
            card.card_seq = self.next();
            card.machine = Some(self.machine.clone());
            self.watched_out.push(CardChange::Changed(Arc::new(card)));
        }
    }

    fn report_watched_removal(&mut self, id: &ThreadId) {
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

    /// The machine sent `cards_reset`: its cards follow and are compared at `caught_up`.
    pub fn reset(&mut self, epoch: Epoch) {
        self.stage(Some(epoch));
    }

    /// The host resubscribes to the machine without a cursor: its cards are staged and compared at `caught_up`.
    /// Call it only once frames of the previous subscription can no longer arrive (a new link, or frames filtered
    /// by `sub_id`): anything that arrives after it counts as part of the replay (review of 4171b1f63b3, P3 2).
    pub fn begin_replay(&mut self) {
        self.stage(None);
    }

    fn stage(&mut self, announced: Option<Epoch>) {
        self.staging = Some(Staging {
            announced,
            cards: HashMap::new(),
            fences: Fences::default(),
        });
        self.rejected = false;
        self.refill = false;
        self.refill_now = false;
        self.remote = None;
    }

    /// The link to the machine ended. A replay cut short is dropped, never committed: the next link replays
    /// in full.
    pub fn disconnected(&mut self) {
        if self.staging.take().is_some() {
            self.remote = None;
        }
    }

    /// External jobs belong to the host that serves a card, so what the machine sent in those fields is dropped and this
    /// host's own labels take their place. Every card of the machine passes here before it is held or mirrored.
    fn label(&self, card: &mut ThreadCard) {
        label(&self.labels, &self.machine.node_id, card);
    }

    pub(crate) fn share_labels(&mut self, labels: Arc<std::sync::OnceLock<CardLabels>>) {
        self.labels = labels;
    }

    /// Label a held or staged card again after this host's labels changed. The change has this projection's next seq.
    pub(crate) fn relabel(&mut self, id: &ThreadId) -> Vec<CardChange> {
        if let Some(mut card) = self.staging.as_mut().and_then(|st| st.cards.remove(id)) {
            self.label(&mut card);
            if let Some(st) = self.staging.as_mut() {
                st.cards.insert(id.clone(), card);
            }
        }
        let Some(held) = self.held.get(id) else {
            return Vec::new();
        };
        let mut card = (*held.card).clone();
        self.label(&mut card);
        if same(&held.card, &card) {
            return Vec::new();
        }
        if let Some(seq) = self.fences.last.get(id).copied() {
            card.card_seq = seq;
            if self.mirror_enabled {
                self.mirror_delta(seq, vec![card.clone()], vec![]);
            }
        }
        self.apply(card)
    }

    pub(crate) fn relabel_all(&mut self) -> Vec<CardChange> {
        let staged = self.staging.iter().flat_map(|st| st.cards.keys());
        let ids: BTreeSet<ThreadId> = self.held.keys().chain(staged).cloned().collect();
        ids.iter().flat_map(|id| self.relabel(id)).collect()
    }

    /// The machine sent a card.
    pub fn changed(&mut self, mut card: ThreadCard) -> Vec<CardChange> {
        self.label(&mut card);
        if self.rejected {
            return Vec::new();
        }
        if let Some(st) = self.staging.as_mut() {
            if st.fences.admit(&card.id, card.card_seq) {
                st.cards.insert(card.id.clone(), card);
            } else if st.fences.last.get(&card.id) == Some(&card.card_seq)
                && st.cards.contains_key(&card.id)
            {
                // the same cardSeq again with other content replaces the staged card (contract C5-3)
                st.cards.insert(card.id.clone(), card);
            }
            return Vec::new();
        }
        if !self.fences.admit(&card.id, card.card_seq) {
            // A card republished at the same cardSeq replaces the held one in place when its
            // content changed, promotes an omitted (non-removed) card that became protected or
            // pinned, or refreshes preserved metadata for an omitted parent referenced by an open
            // inbox child. Tombstoned threads are never in `self.omitted` and remain rejected.
            if self.fences.last.get(&card.id) == Some(&card.card_seq) {
                let replace_held = self
                    .held
                    .get(&card.id)
                    .is_some_and(|h| !same(&h.card, &card));
                let promote_omitted = self.omitted.contains(&card.id)
                    && (self.pins.contains(&card.id) || is_protected_card(&card));
                if replace_held || promote_omitted {
                    if self.mirror_enabled {
                        self.mirror_delta(card.card_seq, vec![card.clone()], vec![]);
                    }
                    return self.apply(card);
                }
                if self.omitted.contains(&card.id) && self.inbox_parents.contains_key(&card.id) {
                    self.record_omitted_parent_meta(&card);
                }
                if self.omitted.contains(&card.id) {
                    self.report_watched(card);
                }
            }
            return Vec::new();
        }
        if self.mirror_enabled {
            self.mirror_delta(card.card_seq, vec![card.clone()], vec![]);
        }
        let watched = self.watched.contains(&card.id).then(|| card.clone());
        let out = self.apply(card);
        if let Some(card) = watched {
            self.report_watched(card);
        }
        out
    }

    /// The machine removed a thread.
    pub fn removed(&mut self, thread_id: ThreadId, remote_seq: u64) -> Vec<CardChange> {
        if self.rejected {
            return Vec::new();
        }
        if let Some(st) = self.staging.as_mut() {
            if st.fences.admit(&thread_id, remote_seq) {
                st.fences.removed(&thread_id, remote_seq);
                st.cards.remove(&thread_id);
            }
            return Vec::new();
        }
        if !self.fences.admit(&thread_id, remote_seq) {
            return Vec::new();
        }
        if self.mirror_enabled {
            self.mirror_delta(remote_seq, vec![], vec![(thread_id.clone(), remote_seq)]);
        }
        self.fences.removed(&thread_id, remote_seq);
        self.omitted.remove(&thread_id);
        self.omitted_protected.remove(&thread_id);
        let removed_parent_meta = self.inbox_parent_meta.remove(&thread_id).is_some();
        if !self.held.contains_key(&thread_id) {
            if removed_parent_meta && self.inbox_parents.contains_key(&thread_id) {
                self.inbox_revision = self.inbox_revision.wrapping_add(1);
            }
            self.report_watched_removal(&thread_id);
            return Vec::new();
        }
        // a place is free while cards are left out: only a replay can bring them back (the projection keeps only the
        // ids of omitted cards, never the cards)
        if !self.omitted.is_empty() || self.hydrated_omitted > 0 {
            self.refill = true;
        }
        self.remove(&thread_id, false).into_iter().collect()
    }

    /// The machine sent `cards_caught_up` with its cursor. After a replay this reports the differences.
    pub fn caught_up(&mut self, epoch: Epoch, remote_seq: u64) -> Vec<CardChange> {
        if self.rejected {
            return Vec::new();
        }
        let Some(st) = self.staging.take() else {
            // live: the machine's epoch can only change through a replay; anything else is a stream to refuse
            match &self.remote {
                Some((e, _)) if *e != epoch => self.reject(),
                _ => {
                    self.remote = Some((epoch, remote_seq));
                    self.mirror_delta(remote_seq, vec![], vec![]);
                }
            }
            return Vec::new();
        };
        // a replay commits only under the epoch it was announced with
        if st.announced.is_some_and(|e| e != epoch) {
            self.reject();
            return Vec::new();
        }
        self.fences = st.fences;
        // The replay covers everything up to its caught_up cursor: a thread it doesn't hold was gone by then, so a
        // late card at or below that cursor (published before the snapshot, delivered after it) is stale (review
        // of 4171b1f63b3, P2 1).
        self.fences.floor = self.fences.floor.max(remote_seq);
        self.remote = Some((epoch.clone(), remote_seq));
        if self.mirror_enabled {
            self.mirror_seq = remote_seq;
            self.mirror_pending.push(MirrorChange::Snapshot {
                machine: self.machine.clone(),
                epoch,
                seq: remote_seq,
                cards: st.cards.values().cloned().collect(),
            });
        }
        let watched: Vec<(ThreadId, Option<ThreadCard>)> = self
            .watched
            .iter()
            .map(|id| (id.clone(), st.cards.get(id).cloned()))
            .collect();
        let out = self.commit(st.cards);
        for (id, card) in watched {
            match card {
                Some(card) => self.report_watched(card),
                None => self.report_watched_removal(&id),
            }
        }
        self.replays += 1;
        // the replay picked the best set: nothing is left to refill (review of 9a996bac840, P2 3)
        self.refill = false;
        self.refill_now = false;
        out
    }

    fn reject(&mut self) {
        self.rejected = true;
        self.staging = None;
        self.remote = None;
    }

    /// The replayed set, keeping every pinned card, protected (`needs_you` / active) cards up to
    /// `self.protected_cap` (inbox strictly ahead of active), and the most recent quiet cards up to
    /// `self.cap`, then diffed against what is held: removals, then changed and new cards in the
    /// machine's seq order. Preserves `InboxParentMeta` for any referenced parent omitted by cap.
    fn commit(&mut self, cards: HashMap<ThreadId, ThreadCard>) -> Vec<CardChange> {
        let mut pinned = Vec::new();
        let mut protected = Vec::new();
        let mut quiet = Vec::new();
        for card in cards.into_values() {
            if self.pins.contains(&card.id) {
                pinned.push(card);
            } else if is_protected_card(&card) {
                protected.push(card);
            } else {
                quiet.push(card);
            }
        }
        protected.sort_by_key(|c| Reverse(rank(c)));
        let keep_protected = protected.len().min(self.protected_cap.get());
        let omitted_prot: Vec<ThreadCard> = protected.split_off(keep_protected);
        let quiet_budget = self.cap.get().saturating_sub(keep_protected);
        quiet.sort_by_key(|c| Reverse(rank(c)));
        let keep_quiet = quiet.len().min(quiet_budget);
        let omitted_quiet: Vec<ThreadCard> = quiet.split_off(keep_quiet);

        let mut kept = Vec::with_capacity(pinned.len() + protected.len() + quiet.len());
        kept.extend(pinned);
        kept.extend(protected);
        kept.extend(quiet);
        kept.sort_by_key(|c| c.card_seq);

        let keep_ids: HashSet<ThreadId> = kept.iter().map(|c| c.id.clone()).collect();
        let needed_parents: HashSet<ThreadId> = kept
            .iter()
            .filter(|c| projects_to_inbox(c))
            .filter_map(|c| c.parent.as_ref().map(|p| p.thread_id.clone()))
            .filter(|pid| !keep_ids.contains(pid))
            .collect();

        self.omitted.clear();
        self.omitted_protected.clear();
        self.hydrated_omitted = 0;
        let mut next_parent_meta: HashMap<ThreadId, InboxParentMeta> = HashMap::new();
        for card in omitted_prot {
            if needed_parents.contains(&card.id) {
                next_parent_meta.insert(
                    card.id.clone(),
                    InboxParentMeta {
                        title: card.title,
                        bot_id: card.bot_id,
                    },
                );
            }
            self.omitted.insert(card.id.clone());
            self.omitted_protected.insert(card.id);
        }
        for card in omitted_quiet {
            if needed_parents.contains(&card.id) {
                next_parent_meta.insert(
                    card.id.clone(),
                    InboxParentMeta {
                        title: card.title,
                        bot_id: card.bot_id,
                    },
                );
            }
            self.omitted.insert(card.id);
        }

        let mut out = Vec::new();
        let drop: Vec<ThreadId> = self
            .held
            .keys()
            .filter(|id| !keep_ids.contains(*id))
            .cloned()
            .collect();
        for id in drop {
            out.extend(self.remove(&id, false));
        }
        for card in kept {
            match self.held.get(&card.id) {
                Some(h) if same(&h.card, &card) => {}
                _ => out.extend(self.apply(card)),
            }
        }
        if self.inbox_parent_meta != next_parent_meta {
            self.inbox_parent_meta = next_parent_meta;
            self.inbox_revision = self.inbox_revision.wrapping_add(1);
        }
        out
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

    fn next(&mut self) -> u64 {
        self.last_seq += 1;
        self.last_seq
    }

    fn nonpinned_held(&self) -> usize {
        let pinned_held = self
            .pins
            .iter()
            .filter(|id| self.held.contains_key(*id))
            .count();
        self.held.len().saturating_sub(pinned_held)
    }

    fn add_inbox_parent(&mut self, parent_id: &ThreadId) {
        *self.inbox_parents.entry(parent_id.clone()).or_insert(0) += 1;
        // If this parent was already omitted before the child became an inbox item (so its
        // title/bot metadata was never cached), request a replay to recover its metadata.
        if !self.held.contains_key(parent_id)
            && !self.inbox_parent_meta.contains_key(parent_id)
            && (self.omitted.contains(parent_id) || self.hydrated_omitted > 0)
        {
            self.refill = true;
        }
    }

    fn remove_inbox_parent(&mut self, parent_id: &ThreadId) {
        if let Some(count) = self.inbox_parents.get_mut(parent_id) {
            if *count <= 1 {
                self.inbox_parents.remove(parent_id);
                self.inbox_parent_meta.remove(parent_id);
            } else {
                *count -= 1;
            }
        }
    }

    fn record_omitted_parent_meta(&mut self, card: &ThreadCard) {
        if !self.inbox_parents.contains_key(&card.id) {
            return;
        }
        let next = InboxParentMeta {
            title: card.title.clone(),
            bot_id: card.bot_id.clone(),
        };
        if self.inbox_parent_meta.get(&card.id) != Some(&next) {
            self.inbox_parent_meta.insert(card.id.clone(), next);
            self.inbox_revision = self.inbox_revision.wrapping_add(1);
        }
    }

    fn evict_for_cap(
        &mut self,
        id: &ThreadId,
        was_protected: bool,
        incoming_inbox_parent: Option<&ThreadId>,
    ) -> Option<CardChange> {
        if (self.inbox_parents.contains_key(id) || incoming_inbox_parent == Some(id))
            && let Some(old) = self.held.get(id)
        {
            self.inbox_parent_meta.insert(
                id.clone(),
                InboxParentMeta {
                    title: old.card.title.clone(),
                    bot_id: old.card.bot_id.clone(),
                },
            );
        }
        let change = self.remove(id, true);
        self.omitted.insert(id.clone());
        if was_protected {
            self.omitted_protected.insert(id.clone());
        }
        change
    }

    fn apply(&mut self, mut card: ThreadCard) -> Vec<CardChange> {
        let mut out = Vec::new();
        let id = card.id.clone();
        let act = activity(&card);
        let r = rank(&card);
        let pinned = self.pins.contains(&id);
        let protected = is_protected_card(&card);
        let incoming_inbox_parent = projects_to_inbox(&card)
            .then(|| card.parent.as_ref().map(|p| p.thread_id.clone()))
            .flatten();
        if !self.held.contains_key(&id) {
            loop {
                let nonpinned = self.nonpinned_held();
                let must_trim = if pinned {
                    nonpinned > self.cap.get()
                } else {
                    nonpinned >= self.cap.get()
                };
                if !must_trim {
                    break;
                }
                let worst = self
                    .by_activity
                    .iter()
                    .find(|rank| !self.pins.contains(&rank.1.0))
                    .cloned();
                match worst {
                    // Always evict quiet cards ahead of pinned/protected cards.
                    Some(worst)
                        if worst.0.0 == TIER_QUIET && (pinned || protected || worst < r) =>
                    {
                        let worst_id = worst.1.0;
                        out.extend(self.evict_for_cap(
                            &worst_id,
                            false,
                            incoming_inbox_parent.as_ref(),
                        ));
                    }
                    _ if pinned => {
                        if nonpinned <= self.protected_cap.get() {
                            break;
                        }
                        match worst {
                            Some(worst) => {
                                let worst_id = worst.1.0;
                                out.extend(self.evict_for_cap(
                                    &worst_id,
                                    worst.0.0 != TIER_QUIET,
                                    incoming_inbox_parent.as_ref(),
                                ));
                            }
                            None => break,
                        }
                    }
                    _ if protected => {
                        if nonpinned < self.protected_cap.get() {
                            break;
                        }
                        match worst {
                            Some(worst) if worst < r => {
                                let worst_id = worst.1.0;
                                out.extend(self.evict_for_cap(
                                    &worst_id,
                                    true,
                                    incoming_inbox_parent.as_ref(),
                                ));
                            }
                            _ => {
                                self.omitted.insert(id.clone());
                                self.omitted_protected.insert(id.clone());
                                self.record_omitted_parent_meta(&card);
                                return out;
                            }
                        }
                    }
                    _ => {
                        self.omitted.insert(id.clone());
                        self.omitted_protected.remove(&id);
                        self.record_omitted_parent_meta(&card);
                        return out;
                    }
                }
            }
        }
        self.omitted.remove(&id);
        self.omitted_protected.remove(&id);
        let prev_parent_meta = self.inbox_parent_meta.remove(&id);
        let seq = self.next();
        card.card_seq = seq;
        card.machine = Some(self.machine.clone());
        let mut ranked_down = false;
        let old_card = self.held.remove(&id).map(|old| {
            self.by_activity
                .remove(&(old.activity, Reverse(id.clone())));
            ranked_down = act < old.activity;
            old.card
        });
        let was_inbox = old_card.as_deref().is_some_and(projects_to_inbox);
        let now_inbox = projects_to_inbox(&card);
        let mut inbox_dirty = false;
        if was_inbox && !now_inbox {
            self.inbox_ids.remove(&id);
            if let Some(parent) = old_card.as_deref().and_then(|c| c.parent.as_ref()) {
                self.remove_inbox_parent(&parent.thread_id);
            }
            inbox_dirty = true;
        } else if !was_inbox && now_inbox {
            self.inbox_ids.insert(id.clone());
            if let Some(parent) = card.parent.as_ref() {
                self.add_inbox_parent(&parent.thread_id);
            }
            inbox_dirty = true;
        } else if was_inbox
            && now_inbox
            && let Some(prev) = old_card.as_deref()
        {
            if prev.parent != card.parent {
                if let Some(parent) = prev.parent.as_ref() {
                    self.remove_inbox_parent(&parent.thread_id);
                }
                if let Some(parent) = card.parent.as_ref() {
                    self.add_inbox_parent(&parent.thread_id);
                }
            }
            if inbox_projection_differs(prev, &card) {
                inbox_dirty = true;
            }
        }
        if self.inbox_parents.contains_key(&id) {
            let parent_changed = if let Some(prev) = old_card.as_deref() {
                parent_projection_differs(prev, &card)
            } else if let Some(prev_meta) = prev_parent_meta.as_ref() {
                prev_meta.title != card.title || prev_meta.bot_id != card.bot_id
            } else {
                true
            };
            if parent_changed {
                inbox_dirty = true;
            }
        }
        if inbox_dirty {
            self.inbox_revision = self.inbox_revision.wrapping_add(1);
        }
        self.unlink(&id);
        self.by_seq.insert(seq, (id.clone(), true));
        self.seq_of.insert(id.clone(), seq);
        self.by_activity.insert((act, Reverse(id.clone())));
        let card = Arc::new(card);
        self.held.insert(
            id.clone(),
            Held {
                card: card.clone(),
                activity: act,
            },
        );
        out.push(CardChange::Changed(card));
        // If a previously protected card settled into quiet while we were temporarily over cap,
        // trim excess quiet non-pinned cards back toward cap without touching protected cards.
        if !pinned && !protected {
            while self.nonpinned_held() > self.cap.get() {
                let worst = self
                    .by_activity
                    .iter()
                    .find(|rank| !self.pins.contains(&rank.1.0))
                    .cloned();
                match worst {
                    Some(worst) if worst.0.0 == TIER_QUIET => {
                        let worst_id = worst.1.0;
                        out.extend(self.evict_for_cap(&worst_id, false, None));
                    }
                    _ => break,
                }
            }
        }
        // Enforce hard ceiling on non-pinned held cards (handles expired pins moving into the
        // non-pinned set), evicting lowest-rank non-pinned cards first.
        while self.nonpinned_held() > self.protected_cap.get() {
            let worst = self
                .by_activity
                .iter()
                .find(|rank| !self.pins.contains(&rank.1.0))
                .cloned();
            match worst {
                Some(worst) => {
                    let worst_id = worst.1.0;
                    out.extend(self.evict_for_cap(&worst_id, worst.0.0 != TIER_QUIET, None));
                }
                None => break,
            }
        }
        // If protected capacity freed up (e.g. a held protected card settled into quiet and was
        // trimmed) while protected cards remain omitted, request a replay to refill them.
        if !self.omitted_protected.is_empty() && self.nonpinned_held() < self.protected_cap.get() {
            self.refill = true;
        }
        // A held card that ranked down (went back in time, or finished) may now rank below a card left
        // out, but only when it became the lowest held card that is not pinned (pins are never trimmed): every card
        // left out ranked below that card when it was left out, and a finished card that still outranks another such
        // card outranks them all. So a run finishing on a machine over the cap does not replay the whole machine unless
        // it has to.
        if ranked_down
            && (!self.omitted.is_empty() || self.hydrated_omitted > 0)
            && self.held.contains_key(&id)
            && self
                .by_activity
                .iter()
                .find(|rank| !self.pins.contains(&rank.1.0))
                .is_some_and(|lowest| lowest.1.0 == id)
        {
            self.refill = true;
        }
        out
    }

    fn remove(&mut self, id: &ThreadId, evicted: bool) -> Option<CardChange> {
        let old = self.held.remove(id)?;
        if self.inbox_ids.remove(id) {
            if let Some(parent) = old.card.parent.as_ref() {
                self.remove_inbox_parent(&parent.thread_id);
            }
            self.inbox_revision = self.inbox_revision.wrapping_add(1);
        } else if !evicted && self.inbox_parents.contains_key(id) {
            self.inbox_revision = self.inbox_revision.wrapping_add(1);
        }
        self.by_activity
            .remove(&(old.activity, Reverse(id.clone())));
        self.unlink(id);
        let seq = self.next();
        self.by_seq.insert(seq, (id.clone(), false));
        self.seq_of.insert(id.clone(), seq);
        self.gone.insert(seq);
        while self.gone.len() > MAX_REMOVALS {
            let Some(s) = self.gone.pop_first() else {
                break;
            };
            if let Some((i, _)) = self.by_seq.remove(&s)
                && self.seq_of.get(&i) == Some(&s)
            {
                self.seq_of.remove(&i);
            }
            self.floor = self.floor.max(s);
        }
        Some(CardChange::Removed {
            thread_id: id.clone(),
            card_seq: seq,
        })
    }

    /// Drops the thread's previous entry in the seq order.
    fn unlink(&mut self, id: &ThreadId) {
        if let Some(s) = self.seq_of.remove(id) {
            self.by_seq.remove(&s);
            self.gone.remove(&s);
        }
    }
}

#[cfg(test)]
#[path = "cards_tests.rs"]
mod tests;
