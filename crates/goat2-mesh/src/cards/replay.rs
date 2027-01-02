//! Replay staging, live frame ingestion, relabeling, and replay diff commit for [`super::MachineCards`].

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use goat2_contracts::{Epoch, ThreadCard, ThreadId};

use super::types::{Fences, Staging, is_protected_card, label, projects_to_inbox, rank, same};
use super::{CardChange, CardLabels, InboxParentMeta, MachineCards, MirrorChange};

impl MachineCards {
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
                machine: (*self.machine).clone(),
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
}
