//! Turning a scope into patches: the full view, the rows changed after a revision, and the header.

use super::scope::{AttentionGroup, RemovalKind, ScopeState, Tracked};
use super::{
    BoardMemberRecord, BoardPatch, BoardScopeStats, ProjectedBoardAttention, ProjectedBoardSummary,
};
use std::collections::BTreeSet;
use std::ops::Bound;

fn project_group(root: &str, group: &AttentionGroup) -> Option<ProjectedBoardAttention> {
    let first_seq = *group.entries.keys().next()?;
    let latest_seq = *group.entries.keys().next_back()?;
    let highest = group.entries.values().map(|entry| entry.kind).min()?;
    Some(ProjectedBoardAttention {
        root_event_id: root.to_owned(),
        highest,
        first_seq,
        latest_seq,
        entries: group.entries.values().cloned().collect(),
    })
}

fn sort_members(members: &mut [BoardMemberRecord]) {
    members.sort_by(|a, b| {
        (a.origin, a.joined_at_seq, &a.member_id).cmp(&(b.origin, b.joined_at_seq, &b.member_id))
    });
}

fn sort_attention(groups: &mut [ProjectedBoardAttention]) {
    groups.sort_by(|a, b| {
        (a.highest, a.first_seq, &a.root_event_id).cmp(&(b.highest, b.first_seq, &b.root_event_id))
    });
}

fn changed_after<'a, T: Clone + 'a>(
    rows: impl Iterator<Item = &'a Tracked<T>>,
    from: u64,
) -> Vec<T> {
    rows.filter(|row| row.rev > from)
        .map(|row| row.value.clone())
        .collect()
}

impl ScopeState {
    /// The patch for a UI at `from_revision`; acknowledges it (see [super::BoardProjector::drain]).
    pub(super) fn drain(&mut self, from_revision: u64) -> Option<super::BoardPatch> {
        if from_revision == self.revision {
            return None;
        }
        let full =
            from_revision == 0 || from_revision < self.floor || from_revision > self.revision;
        let patch = if full {
            self.full_patch()
        } else {
            self.patch_after(from_revision)
        };
        self.acknowledge(if full { self.revision } else { from_revision });
        Some(patch)
    }

    /// Drops removal entries the UI has applied; an incremental patch from before them is no longer possible.
    fn acknowledge(&mut self, upto: u64) {
        let before = self.removals.len();
        self.removals.retain(|removal| removal.rev > upto);
        if self.removals.len() != before {
            self.floor = self.floor.max(upto);
        }
    }

    pub(super) fn full_patch(&self) -> BoardPatch {
        let mut members: Vec<BoardMemberRecord> =
            self.members.values().map(|m| m.value.clone()).collect();
        sort_members(&mut members);
        let mut attention: Vec<ProjectedBoardAttention> = self
            .attention
            .iter()
            .filter_map(|(root, group)| project_group(root, &group.value))
            .collect();
        sort_attention(&mut attention);
        BoardPatch {
            scope: self.key.clone(),
            from_revision: 0,
            revision: self.revision,
            full: true,
            summary: self.summary(),
            outcomes: self.outcomes.iter().map(|o| o.value.clone()).collect(),
            removed_outcome_ids: Vec::new(),
            attention,
            removed_attention_root_ids: Vec::new(),
            events: self.events.values().map(|e| e.value.clone()).collect(),
            removed_event_ids: Vec::new(),
            receipts: self.receipts.values().map(|r| r.value.clone()).collect(),
            members,
            removed_member_ids: Vec::new(),
        }
    }

    fn patch_after(&self, from: u64) -> BoardPatch {
        let mut members = changed_after(self.members.values(), from);
        sort_members(&mut members);
        let mut attention: Vec<ProjectedBoardAttention> = self
            .attention
            .iter()
            .filter(|(_, group)| group.rev > from)
            .filter_map(|(root, group)| project_group(root, &group.value))
            .collect();
        sort_attention(&mut attention);
        BoardPatch {
            scope: self.key.clone(),
            from_revision: from,
            revision: self.revision,
            full: false,
            summary: self.summary(),
            outcomes: changed_after(self.outcomes.iter(), from),
            removed_outcome_ids: self.removed_after(from, RemovalKind::Outcome),
            attention,
            removed_attention_root_ids: self.removed_after(from, RemovalKind::Attention),
            events: changed_after(self.events.values(), from),
            removed_event_ids: self.removed_after(from, RemovalKind::Event),
            receipts: changed_after(self.receipts.values(), from),
            members,
            removed_member_ids: self.removed_after(from, RemovalKind::Member),
        }
    }

    /// Ids of one kind removed after `from` and not back since (a row back in the scope goes out as an upsert).
    fn removed_after(&self, from: u64, kind: RemovalKind) -> Vec<String> {
        let mut seen = BTreeSet::new();
        self.removals
            .iter()
            .filter(|removal| removal.rev > from && removal.kind == kind)
            .filter(|removal| !self.holds_row(kind, &removal.id))
            .filter(|removal| seen.insert(removal.id.as_str()))
            .map(|removal| removal.id.clone())
            .collect()
    }

    fn holds_row(&self, kind: RemovalKind, id: &str) -> bool {
        match kind {
            RemovalKind::Event => self.seq_by_event.contains_key(id),
            RemovalKind::Outcome => self.outcomes.iter().any(|o| o.value.id == id),
            RemovalKind::Attention => self.attention.contains_key(id),
            RemovalKind::Member => self.members.values().any(|m| m.value.member_id == id),
        }
    }

    pub(super) fn summary(&self) -> ProjectedBoardSummary {
        let unread_count = self
            .events
            .range((Bound::Excluded(self.last_read_seq), Bound::Unbounded))
            .count() as u64;
        let counted = self.members.values().filter(|m| m.value.active).count() as u32;
        let active_count = match self.summary_active_count {
            Some(reported) if !self.members_known => reported,
            _ => counted,
        };
        let plan_revision = match (self.plan_revision, self.summary_plan_revision) {
            (Some(held), Some(reported)) => Some(held.max(reported)),
            (held, reported) => held.or(reported),
        };
        ProjectedBoardSummary {
            revision: self.revision,
            board_id: self.key.board_id.clone(),
            epoch: self.key.epoch.clone(),
            owner_thread_id: self.owner_thread_id.clone(),
            high_water_seq: self.high_water_seq,
            known_high_water_seq: self.known_high_water_seq,
            retained_from_seq: self.retained_from_seq,
            frozen_new_after_seq: self.frozen_new_after_seq,
            last_read_seq: self.last_read_seq,
            unread_count,
            read_only: self.read_only,
            tombstoned: self.tombstoned,
            viewer_member_id: self.viewer_member_id.clone(),
            joined_at_seq: self.joined_at_seq,
            membership_generation: self.membership_generation,
            active_count,
            plan_revision,
            goal: self.goal.clone(),
            last_event_at: self.last_event_at.clone(),
            held_event_count: self.events.len() as u32,
            attention_count: self
                .attention
                .values()
                .map(|group| group.value.entries.len())
                .sum::<usize>() as u32,
        }
    }

    pub(super) fn stats(&self) -> BoardScopeStats {
        BoardScopeStats {
            revision: self.revision,
            events: self.events.len(),
            receipts: self.receipts.len(),
            members: self.members.len(),
            outcomes: self.outcomes.len(),
            attention_groups: self.attention.len(),
            removal_log: self.removals.len(),
        }
    }
}
