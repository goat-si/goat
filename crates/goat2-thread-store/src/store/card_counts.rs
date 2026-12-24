//! The card set with live status counts: the counts move with every card put in or taken out of
//! the set, so [Store::card_status_counts] answers without copying or walking a card.

use std::collections::BTreeSet;
use std::ops::Deref;

use super::*;
use crate::rollups::RollupIndex;

/// Unarchived threads of this store by what they are doing: top-level threads by status, and
/// sub-agents (workers, or threads with a parent) with a run. This is what a peer's host status
/// reports as its thread counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CardStatusCounts {
    pub running: u32,
    pub waiting: u32,
    pub queued: u32,
    pub subagents_running: u32,
}

impl CardStatusCounts {
    /// What one card adds to the counts.
    pub fn of(card: &ThreadCard) -> Self {
        let mut c = Self::default();
        if card.archived_at.is_some() {
            return c;
        }
        if card.kind == ThreadKind::Worker || card.parent.is_some() {
            if card.status == ThreadStatus::Running || card.active_run_id.is_some() {
                c.subagents_running = 1;
            }
            return c;
        }
        match card.status {
            ThreadStatus::NeedsYou => c.waiting = 1,
            ThreadStatus::Running => c.running = 1,
            ThreadStatus::Queued => c.queued = 1,
            _ => {}
        }
        c
    }

    /// The counts of a whole card set, walked (the reference [CardSet] keeps equal).
    pub fn of_cards<'a>(cards: impl IntoIterator<Item = &'a ThreadCard>) -> Self {
        let mut c = Self::default();
        for card in cards {
            c.add(Self::of(card));
        }
        c
    }

    // Wrapping: every card's share is added once and taken back once, so the counts stay exact
    // and an arithmetic slip can never panic a store lock holder.
    fn add(&mut self, o: Self) {
        self.running = self.running.wrapping_add(o.running);
        self.waiting = self.waiting.wrapping_add(o.waiting);
        self.queued = self.queued.wrapping_add(o.queued);
        self.subagents_running = self.subagents_running.wrapping_add(o.subagents_running);
    }

    fn sub(&mut self, o: Self) {
        self.running = self.running.wrapping_sub(o.running);
        self.waiting = self.waiting.wrapping_sub(o.waiting);
        self.queued = self.queued.wrapping_sub(o.queued);
        self.subagents_running = self.subagents_running.wrapping_sub(o.subagents_running);
    }
}

/// [Shared::cards]: reads go to the map; every change goes through [CardSet::insert],
/// [CardSet::remove] or [CardSet::clear], which keep [CardSet::counts], the group rollups and the order by
/// `cardSeq` equal to the map.
#[derive(Default)]
pub(super) struct CardSet {
    map: HashMap<ThreadId, ThreadCard>,
    counts: CardStatusCounts,
    pub(super) rollups: RollupIndex,
    by_seq: BTreeSet<(u64, ThreadId)>,
}

impl Deref for CardSet {
    type Target = HashMap<ThreadId, ThreadCard>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl CardSet {
    pub(super) fn insert(&mut self, id: ThreadId, card: ThreadCard) -> Option<ThreadCard> {
        self.counts.add(CardStatusCounts::of(&card));
        self.rollups.put(&card);
        let seq = card.card_seq;
        let old = self.map.insert(id.clone(), card);
        if let Some(old) = &old {
            self.counts.sub(CardStatusCounts::of(old));
            if old.card_seq != seq {
                self.by_seq.remove(&(old.card_seq, id.clone()));
            }
        }
        self.by_seq.insert((seq, id));
        old
    }

    pub(super) fn remove(&mut self, id: &ThreadId) -> Option<ThreadCard> {
        let old = self.map.remove(id);
        if let Some(old) = &old {
            self.counts.sub(CardStatusCounts::of(old));
            self.by_seq.remove(&(old.card_seq, id.clone()));
            self.rollups.remove(id.as_str());
        }
        old
    }

    pub(super) fn clear(&mut self) {
        self.map.clear();
        self.counts = CardStatusCounts::default();
        self.rollups.clear();
        self.by_seq.clear();
    }

    /// The cards with a `cardSeq` above `after`, in its order: only those are visited.
    pub(super) fn after(&self, after: u64) -> impl Iterator<Item = &ThreadCard> {
        self.by_seq
            .range((after.saturating_add(1), ThreadId::new(""))..)
            .filter_map(|(_, id)| self.map.get(id))
    }

    pub(super) fn counts(&self) -> CardStatusCounts {
        self.counts
    }
}

impl Store {
    /// The status counts of every card in the store (see [CardStatusCounts]), kept as cards
    /// change: O(1), no card is copied.
    pub fn card_status_counts(&self) -> CardStatusCounts {
        lock(&self.shared).cards.counts()
    }
}
