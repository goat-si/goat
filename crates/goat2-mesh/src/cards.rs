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

use goat2_contracts::{Epoch, MachineRef, ThreadCard, ThreadId, ThreadStatus};
use rand::RngCore as _;

/// Removal records kept for catch-up; a cursor older than the oldest one dropped is unservable.
pub const MAX_REMOVALS: usize = 4096;

/// Default per-machine hot card cap for 100-1,000 machine fleet scale.
pub const MAX_HOT_CARDS: usize = 2_000;

/// Maximum explicitly retained cards per remote machine.
pub const MAX_PINNED_CARDS: usize = 64;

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
    generation: Epoch,
    last_seq: u64,
    cap: NonZeroUsize,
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
    pins: VecDeque<ThreadId>,
    staging: Option<Staging>,
    /// The stream did not match what began it: every frame is ignored until a new replay begins.
    rejected: bool,
    /// A place may be better filled by a card left out: a replay would refill the projection.
    refill: bool,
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

/// Whether the card runs or waits on a person, then when it last moved, as an instant (RFC 3339 strings with other
/// offsets or precision don't sort as text; review of bac49cdf4da). An unreadable time counts as the oldest. A running
/// or waiting card ranks above every idle one, so over the cap it never gives way to newer idle cards
/// (docs/lanes/goat2_fleet_scale_100.md H5: at 100 machines a machine with thousands of finished threads still shows
/// the ones in flight).
type Activity = (bool, i64, u32);

/// Which cards a full projection keeps: running or waiting cards first, then more recent activity, then the smaller
/// thread id; the same order
/// live and in a replay (review of 9a996bac840, P2 2). Sorted ascending, the first is the one to give way.
type Rank = (Activity, Reverse<ThreadId>);

fn rank(card: &ThreadCard) -> Rank {
    (activity(card), Reverse(card.id.clone()))
}

fn activity(card: &ThreadCard) -> Activity {
    let live = matches!(
        card.status,
        ThreadStatus::Running | ThreadStatus::NeedsYou | ThreadStatus::Queued
    ) || card.open_asks > 0;
    let text = card.last_activity_at.as_deref().unwrap_or(&card.updated_at);
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|t| (live, t.timestamp(), t.timestamp_subsec_nanos()))
        .unwrap_or((live, i64::MIN, 0))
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

    /// An empty projection of `machine` holding at most `cap` cards (the most recently active ones).
    pub fn new(machine: MachineRef, cap: NonZeroUsize) -> Self {
        MachineCards {
            machine,
            generation: new_generation(),
            last_seq: 0,
            cap,
            remote: None,
            fences: Fences::default(),
            held: HashMap::new(),
            by_seq: BTreeMap::new(),
            seq_of: HashMap::new(),
            gone: BTreeSet::new(),
            floor: 0,
            by_activity: BTreeSet::new(),
            omitted: BTreeSet::new(),
            pins: VecDeque::new(),
            staging: None,
            rejected: false,
            refill: false,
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
        let mut result = Self::new(machine, cap);
        result.begin_replay();
        for card in cards {
            result.changed(card);
        }
        result.caught_up(epoch, seq);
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

    /// Keep a requested card in addition to the hot-card budget.
    pub fn pin(&mut self, id: ThreadId) {
        if self.pins.contains(&id) {
            return;
        }
        if self.pins.len() == MAX_PINNED_CARDS {
            self.pins.pop_front();
        }
        if self.omitted.contains(&id) {
            self.refill = true;
        }
        self.pins.push_back(id);
    }

    /// Cards of the machine this projection leaves out.
    pub fn omitted(&self) -> u64 {
        self.omitted.len() as u64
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
        self.remote = None;
    }

    /// The link to the machine ended. A replay cut short is dropped, never committed: the next link replays
    /// in full.
    pub fn disconnected(&mut self) {
        if self.staging.take().is_some() {
            self.remote = None;
        }
    }

    /// The machine sent a card.
    pub fn changed(&mut self, card: ThreadCard) -> Vec<CardChange> {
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
            // C5-3: a card republished at the same cardSeq (the host's fence after a failed log write, mark_read's
            // refresh) replaces the held one in place and goes on as a change; an identical repeat changes nothing
            // (lane E, goat2 49a5cb333fc)
            if self.fences.last.get(&card.id) == Some(&card.card_seq)
                && self
                    .held
                    .get(&card.id)
                    .is_some_and(|h| !same(&h.card, &card))
            {
                if self.mirror_enabled {
                    self.mirror_delta(card.card_seq, vec![card.clone()], vec![]);
                }
                return self.apply(card);
            }
            return Vec::new();
        }
        if self.mirror_enabled {
            self.mirror_delta(card.card_seq, vec![card.clone()], vec![]);
        }
        self.apply(card)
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
        if !self.held.contains_key(&thread_id) {
            return Vec::new();
        }
        // a place is free while cards are left out: only a replay can bring them back (the projection keeps only the
        // ids of omitted cards, never the cards)
        if !self.omitted.is_empty() {
            self.refill = true;
        }
        self.remove(&thread_id).into_iter().collect()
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
        let out = self.commit(st.cards);
        self.replays += 1;
        // the replay picked the best set: nothing is left to refill (review of 9a996bac840, P2 3)
        self.refill = false;
        out
    }

    fn reject(&mut self) {
        self.rejected = true;
        self.staging = None;
        self.remote = None;
    }

    /// The replayed set, capped by activity first, then diffed against what is held: removals, then changed and new
    /// cards in the machine's seq order. O(n log n) once per replay.
    fn commit(&mut self, cards: HashMap<ThreadId, ThreadCard>) -> Vec<CardChange> {
        let (mut kept, mut by_recency): (Vec<ThreadCard>, Vec<ThreadCard>) = cards
            .into_values()
            .partition(|card| self.pins.contains(&card.id));
        by_recency.sort_by_key(|c| Reverse(rank(c)));
        let keep = by_recency.len().min(self.cap.get());
        self.omitted = by_recency[keep..].iter().map(|c| c.id.clone()).collect();
        by_recency.truncate(keep);
        kept.extend(by_recency);
        kept.sort_by_key(|c| c.card_seq);
        let keep_ids: HashSet<&ThreadId> = kept.iter().map(|c| &c.id).collect();
        let mut out = Vec::new();
        let drop: Vec<ThreadId> = self
            .held
            .keys()
            .filter(|id| !keep_ids.contains(id))
            .cloned()
            .collect();
        for id in drop {
            out.extend(self.remove(&id));
        }
        for card in kept {
            match self.held.get(&card.id) {
                Some(h) if same(&h.card, &card) => {}
                _ => out.extend(self.apply(card)),
            }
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

    fn apply(&mut self, mut card: ThreadCard) -> Vec<CardChange> {
        let mut out = Vec::new();
        let id = card.id.clone();
        let act = activity(&card);
        let r = rank(&card);
        if !self.held.contains_key(&id) {
            let pinned = self.pins.contains(&id);
            loop {
                let pinned_held = self
                    .pins
                    .iter()
                    .filter(|id| self.held.contains_key(*id))
                    .count();
                let nonpinned = self.held.len() - pinned_held;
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
                    Some(worst) if pinned || worst < r => {
                        let worst_id = worst.1.0;
                        out.extend(self.remove(&worst_id));
                        self.omitted.insert(worst_id);
                    }
                    _ => {
                        self.omitted.insert(id);
                        return out;
                    }
                }
            }
        }
        self.omitted.remove(&id);
        let seq = self.next();
        card.card_seq = seq;
        card.machine = Some(self.machine.clone());
        let mut ranked_down = false;
        if let Some(old) = self.held.remove(&id) {
            self.by_activity
                .remove(&(old.activity, Reverse(id.clone())));
            ranked_down = act < old.activity;
        }
        self.unlink(&id);
        self.by_seq.insert(seq, (id.clone(), true));
        self.seq_of.insert(id.clone(), seq);
        self.by_activity.insert((act, Reverse(id.clone())));
        // A held card that ranked down (went back in time, or finished: fleet scale H5) may now rank below a card left
        // out, but only when it became the lowest held card that is not pinned (pins are never trimmed): every card
        // left out ranked below that card when it was left out, and a finished card that still outranks another such
        // card outranks them all. So a run finishing on a machine over the cap does not replay the whole machine unless
        // it has to.
        if ranked_down
            && !self.omitted.is_empty()
            && self
                .by_activity
                .iter()
                .find(|rank| !self.pins.contains(&rank.1.0))
                .is_some_and(|lowest| lowest.1.0 == id)
        {
            self.refill = true;
        }
        let card = Arc::new(card);
        self.held.insert(
            id,
            Held {
                card: card.clone(),
                activity: act,
            },
        );
        out.push(CardChange::Changed(card));
        out
    }

    fn remove(&mut self, id: &ThreadId) -> Option<CardChange> {
        let old = self.held.remove(id)?;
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
