//! Card application, cap eviction, inbox parent tracking, and removal for [`super::MachineCards`].

use std::cmp::Reverse;
use std::sync::Arc;

use goat2_contracts::{ThreadCard, ThreadId};

use super::types::{
    Held, TIER_QUIET, activity, inbox_projection_differs, is_protected_card,
    parent_projection_differs, projects_to_inbox, rank,
};
use super::{CardChange, InboxParentMeta, MAX_REMOVALS, MachineCards};

impl MachineCards {
    pub(super) fn add_inbox_parent(&mut self, parent_id: &ThreadId) {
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

    pub(super) fn remove_inbox_parent(&mut self, parent_id: &ThreadId) {
        if let Some(count) = self.inbox_parents.get_mut(parent_id) {
            if *count <= 1 {
                self.inbox_parents.remove(parent_id);
                self.inbox_parent_meta.remove(parent_id);
            } else {
                *count -= 1;
            }
        }
    }

    pub(super) fn record_omitted_parent_meta(&mut self, card: &ThreadCard) {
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

    pub(super) fn apply(&mut self, mut card: ThreadCard) -> Vec<CardChange> {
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
        card.machine = Some((*self.machine).clone());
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

    pub(super) fn remove(&mut self, id: &ThreadId, evicted: bool) -> Option<CardChange> {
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
