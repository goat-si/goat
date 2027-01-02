//! One board scope: what it holds and the rules that change it (see [super] for the contract).

use super::{
    BOARD_MAX_HELD_EVENTS, BOARD_MAX_OUTCOMES, BOARD_MAX_REMOVAL_LOG, BOARD_MAX_SETTLED_MARKERS,
    BoardApplyOutcome, BoardAttentionKind, BoardAuthor, BoardChannelRecord, BoardDeliveryState,
    BoardEventKind, BoardEventRecord, BoardGoalRecord, BoardIgnoreReason, BoardMemberRecord,
    BoardMemberStatus, BoardOutcomeStatus, BoardPlanRecord, BoardReceiptRecord, BoardRejection,
    BoardScopeKey, BoardSnapshot, BoardSummaryRecord, BoardSystemNote, BoardUpdateInput,
    ProjectedBoardAttentionEntry, ProjectedBoardOutcome,
};
use std::collections::{BTreeMap, BTreeSet};

/// A row and the revision it last changed at.
#[derive(Clone, Debug)]
pub(super) struct Tracked<T> {
    pub(super) value: T,
    pub(super) rev: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemovalKind {
    Channel,
    Event,
    Outcome,
    Attention,
    Member,
}

/// A row that left the scope at `rev`, kept until a drain acknowledges it.
#[derive(Clone, Debug)]
pub(super) struct Removal {
    pub(super) rev: u64,
    pub(super) kind: RemovalKind,
    pub(super) id: String,
}

/// The unresolved attention entries of one root event, keyed by sequence.
#[derive(Clone, Debug, Default)]
pub(super) struct AttentionGroup {
    pub(super) entries: BTreeMap<u64, ProjectedBoardAttentionEntry>,
}

/// What a membership upsert did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberChange {
    Changed,
    Unchanged,
    Stale,
}

#[derive(Clone, Debug)]
pub(super) struct ScopeState {
    pub(super) channels: BTreeMap<String, Tracked<BoardChannelRecord>>,
    pub(super) channels_revision: u64,
    pub(super) reported_channels_revision: u64,
    pub(super) key: BoardScopeKey,
    pub(super) revision: u64,
    /// The oldest `from_revision` an incremental patch can continue from.
    pub(super) floor: u64,
    pub(super) high_water_seq: u64,
    pub(super) known_high_water_seq: u64,
    pub(super) retained_from_seq: u64,
    pub(super) frozen_new_after_seq: Option<u64>,
    pub(super) last_read_seq: u64,
    pub(super) read_only: bool,
    pub(super) tombstoned: bool,
    pub(super) viewer_member_id: Option<String>,
    pub(super) viewer_thread: Option<String>,
    pub(super) joined_at_seq: Option<u64>,
    pub(super) membership_generation: u64,
    pub(super) owner_thread_id: Option<String>,
    pub(super) summary_active_count: Option<u32>,
    pub(super) members_known: bool,
    pub(super) last_event_at: Option<String>,
    pub(super) plan_revision: Option<u64>,
    pub(super) summary_plan_revision: Option<u64>,
    pub(super) goal: Option<BoardGoalRecord>,
    pub(super) outcomes: Vec<Tracked<ProjectedBoardOutcome>>,
    pub(super) events: BTreeMap<u64, Tracked<BoardEventRecord>>,
    pub(super) seq_by_event: BTreeMap<String, u64>,
    /// Keyed by (event id, member id).
    pub(super) receipts: BTreeMap<(String, String), Tracked<BoardReceiptRecord>>,
    /// Events an `answer` replied to or a receipt resolved, to the sequence that settled them (the answer's, or the
    /// resolved event's). Kept when the event leaves the scope, so it is still settled if it loads again.
    pub(super) settled: BTreeMap<String, u64>,
    /// Keyed by thread: the membership at the highest generation.
    pub(super) members: BTreeMap<String, Tracked<BoardMemberRecord>>,
    /// Every member id seen in this scope, to its thread.
    pub(super) thread_by_member: BTreeMap<String, String>,
    /// Keyed by root event id.
    pub(super) attention: BTreeMap<String, Tracked<AttentionGroup>>,
    pub(super) removals: Vec<Removal>,
}

fn check_board(key: &BoardScopeKey, board_id: &str) -> Result<(), BoardRejection> {
    if key.board_id == board_id {
        Ok(())
    } else {
        Err(BoardRejection::BoardMismatch {
            expected: key.board_id.clone(),
            got: board_id.to_owned(),
        })
    }
}

fn check_epoch(key: &BoardScopeKey, epoch: &str) -> Result<(), BoardRejection> {
    if key.epoch == epoch {
        Ok(())
    } else {
        Err(BoardRejection::EpochMismatch {
            expected: key.epoch.clone(),
            got: epoch.to_owned(),
        })
    }
}

/// Why an event needs the person, before resolution is considered. The person's own posts never ask
/// for the person (the web board's `attentionItems` rule).
pub(super) fn attention_kind(event: &BoardEventRecord) -> Option<BoardAttentionKind> {
    if event.author == BoardAuthor::Person {
        return None;
    }
    match event.kind {
        BoardEventKind::Emergency => Some(BoardAttentionKind::Emergency),
        BoardEventKind::Blocked => Some(BoardAttentionKind::Blocked),
        BoardEventKind::System => None,
        _ if event.urgent => Some(BoardAttentionKind::Urgent),
        BoardEventKind::Ask => Some(BoardAttentionKind::Ask),
        _ => None,
    }
}

fn replace<T: PartialEq>(slot: &mut T, value: T) -> bool {
    if *slot == value {
        false
    } else {
        *slot = value;
        true
    }
}

impl ScopeState {
    fn empty(key: BoardScopeKey, revision: u64) -> Self {
        Self {
            key,
            revision,
            channels: BTreeMap::new(),
            channels_revision: 0,
            reported_channels_revision: 0,
            floor: revision,
            high_water_seq: 0,
            known_high_water_seq: 0,
            retained_from_seq: 0,
            frozen_new_after_seq: None,
            last_read_seq: 0,
            read_only: false,
            tombstoned: false,
            viewer_member_id: None,
            viewer_thread: None,
            joined_at_seq: None,
            membership_generation: 0,
            owner_thread_id: None,
            summary_active_count: None,
            members_known: false,
            last_event_at: None,
            plan_revision: None,
            summary_plan_revision: None,
            goal: None,
            outcomes: Vec::new(),
            events: BTreeMap::new(),
            seq_by_event: BTreeMap::new(),
            receipts: BTreeMap::new(),
            settled: BTreeMap::new(),
            members: BTreeMap::new(),
            thread_by_member: BTreeMap::new(),
            attention: BTreeMap::new(),
            removals: Vec::new(),
        }
    }

    /// A scope built from `snapshot` at revision `base_revision + 1`. A `previous` attachment of the same key keeps
    /// its "new" divider and its read marker (when further along).
    pub(super) fn from_snapshot(
        key: BoardScopeKey,
        snapshot: BoardSnapshot,
        previous: Option<&ScopeState>,
        base_revision: u64,
    ) -> Result<Self, BoardRejection> {
        check_board(&key, &snapshot.board_id)?;
        check_epoch(&key, &snapshot.epoch)?;
        if let Some(summary) = &snapshot.summary {
            check_board(&key, &summary.board_id)?;
            check_epoch(&key, &summary.epoch)?;
        }
        if let Some(plan) = &snapshot.plan {
            check_board(&key, &plan.board_id)?;
        }
        for event in &snapshot.events {
            check_board(&key, &event.board_id)?;
            check_epoch(&key, &event.epoch)?;
        }

        // A paginated read has applied only up to where it stopped; the rest arrives as gaps to fill.
        let applied = if snapshot.more {
            snapshot.next_after_seq.min(snapshot.high_water)
        } else {
            snapshot.high_water
        };
        if let Some(previous) = previous
            && applied < previous.high_water_seq
        {
            return Err(BoardRejection::StaleSnapshot {
                held: previous.high_water_seq,
                got: applied,
            });
        }

        let rev = base_revision.saturating_add(1);
        let mut state = Self::empty(key, rev);
        state.channels_revision = snapshot.summary.as_ref().map_or(0, |s| s.channels_revision);
        state.set_channels(snapshot.channels, rev);
        state.high_water_seq = applied;
        state.known_high_water_seq = snapshot.high_water.max(applied);
        state.retained_from_seq = snapshot.retained_from_seq;
        state.viewer_member_id = snapshot.viewer_member_id;
        state.last_read_seq = snapshot.last_read_seq;
        if let Some(members) = snapshot.members {
            state.members_known = true;
            for member in members {
                state.upsert_member(member, rev);
            }
        }
        if let Some(member_id) = &state.viewer_member_id
            && state.joined_at_seq.is_none()
        {
            return Err(BoardRejection::ViewerNotMember {
                member_id: member_id.clone(),
            });
        }

        let mut events = snapshot.events;
        events.sort_by_key(|event| event.seq);
        for event in events {
            if let Some(joined_at_seq) = state.joined_at_seq
                && event.seq < joined_at_seq
            {
                return Err(BoardRejection::BeforeJoinedSeq {
                    joined_at_seq,
                    seq: event.seq,
                });
            }
            if !state.holds(&event) {
                state.insert_event(event, rev);
            }
        }
        if let Some(plan) = snapshot.plan {
            state.set_plan(plan, rev);
        }
        if let Some(summary) = snapshot.summary {
            state.merge_summary(summary);
        }
        // Receipts and answers are not in a board read: keep what the client passed and what the scope held.
        for receipt in snapshot.receipts {
            let _ = state.merge_receipt(receipt, rev);
        }
        if let Some(previous) = previous {
            state.known_high_water_seq = state
                .known_high_water_seq
                .max(previous.known_high_water_seq);
            for held in previous.receipts.values() {
                let _ = state.merge_receipt(held.value.clone(), rev);
            }
            for (event_id, order) in &previous.settled {
                state.settle(event_id, *order, rev);
            }
        }
        state.evict(rev);
        state.trim_settled();
        // A full patch carries no removals.
        state.removals.clear();

        match previous {
            Some(previous) => {
                state.frozen_new_after_seq = previous.frozen_new_after_seq;
                state.last_read_seq = state.last_read_seq.max(previous.last_read_seq);
            }
            None => {
                state.frozen_new_after_seq = (state.known_high_water_seq > state.last_read_seq)
                    .then_some(state.last_read_seq);
            }
        }
        state.last_read_seq = state.last_read_seq.min(state.high_water_seq);
        state.refresh_overview(rev);
        Ok(state)
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn commit(&mut self, rev: u64) -> BoardApplyOutcome {
        self.refresh_overview(rev);
        self.revision = rev;
        BoardApplyOutcome::Applied { revision: rev }
    }

    fn ignored(&self, reason: BoardIgnoreReason) -> BoardApplyOutcome {
        BoardApplyOutcome::Ignored {
            revision: self.revision,
            reason,
        }
    }

    fn next_rev(&self) -> u64 {
        self.revision.saturating_add(1)
    }

    pub(super) fn apply(
        &mut self,
        update: BoardUpdateInput,
    ) -> Result<BoardApplyOutcome, BoardRejection> {
        match update {
            BoardUpdateInput::Channels {
                board_id,
                revision,
                channels,
            } => {
                check_board(&self.key, &board_id)?;
                // A members snapshot can omit archived channels. Accept the initial full
                // list at the same revision when it fills those gaps.
                if revision < self.channels_revision
                    || (revision == self.channels_revision
                        && channels.iter().all(|c| self.channels.contains_key(&c.name)))
                {
                    return Ok(self.ignored(BoardIgnoreReason::Unchanged));
                }
                let rev = self.next_rev();
                self.channels_revision = revision;
                self.set_channels(channels, rev);
                Ok(self.commit(rev))
            }
            BoardUpdateInput::Event(event) => self.apply_event(*event),
            BoardUpdateInput::Member(member) => {
                let rev = self.next_rev();
                Ok(match self.upsert_member(member, rev) {
                    MemberChange::Changed => self.commit(rev),
                    MemberChange::Unchanged => self.ignored(BoardIgnoreReason::Unchanged),
                    MemberChange::Stale => self.ignored(BoardIgnoreReason::StaleMembership),
                })
            }
            BoardUpdateInput::Receipt { board_id, receipt } => {
                check_board(&self.key, &board_id)?;
                Ok(self.apply_receipt(receipt))
            }
            BoardUpdateInput::Plan(plan) => {
                check_board(&self.key, &plan.board_id)?;
                if self.plan_revision.is_some_and(|held| plan.revision <= held) {
                    return Ok(self.ignored(BoardIgnoreReason::StalePlan));
                }
                let rev = self.next_rev();
                self.set_plan(plan, rev);
                Ok(self.commit(rev))
            }
            BoardUpdateInput::Summary(summary) => {
                check_board(&self.key, &summary.board_id)?;
                check_epoch(&self.key, &summary.epoch)?;
                Ok(if self.merge_summary(summary) {
                    let rev = self.next_rev();
                    self.commit(rev)
                } else {
                    self.ignored(BoardIgnoreReason::Unchanged)
                })
            }
        }
    }

    fn holds(&self, event: &BoardEventRecord) -> bool {
        self.events.contains_key(&event.seq) || self.seq_by_event.contains_key(&event.event_id)
    }

    fn current_generation_of(&self, member_id: &str) -> Option<u64> {
        let thread = self.thread_by_member.get(member_id)?;
        self.members
            .get(thread)
            .map(|held| held.value.membership_generation)
    }

    fn apply_event(
        &mut self,
        event: BoardEventRecord,
    ) -> Result<BoardApplyOutcome, BoardRejection> {
        check_board(&self.key, &event.board_id)?;
        check_epoch(&self.key, &event.epoch)?;
        if let Some(joined_at_seq) = self.joined_at_seq
            && event.seq < joined_at_seq
        {
            return Err(BoardRejection::BeforeJoinedSeq {
                joined_at_seq,
                seq: event.seq,
            });
        }
        if self.holds(&event) {
            return Ok(self.ignored(BoardIgnoreReason::DuplicateEvent));
        }
        if event.seq > self.high_water_seq {
            let expected = self.high_water_seq.saturating_add(1);
            if event.seq != expected {
                return Err(BoardRejection::RevisionGap {
                    expected,
                    got: event.seq,
                });
            }
            if let BoardAuthor::Member { member_id } = &event.author
                && let Some(current) = self.current_generation_of(member_id)
                && event.membership_generation < current
            {
                return Err(BoardRejection::StaleMembershipGeneration {
                    member_id: member_id.clone(),
                    current,
                    got: event.membership_generation,
                });
            }
        }
        let rev = self.next_rev();
        self.insert_event(event, rev);
        self.evict(rev);
        self.trim_settled();
        Ok(self.commit(rev))
    }

    fn insert_event(&mut self, event: BoardEventRecord, rev: u64) {
        let seq = event.seq;
        self.seq_by_event.insert(event.event_id.clone(), seq);
        self.high_water_seq = self.high_water_seq.max(seq);
        self.known_high_water_seq = self.known_high_water_seq.max(self.high_water_seq);
        if seq == self.high_water_seq {
            self.last_event_at = Some(event.created_at.clone());
        }
        match &event.system {
            // A historical join must not replace a newer roster from the snapshot.
            Some(BoardSystemNote::MemberJoined { member })
                if self
                    .current_generation_of(&member.member_id)
                    .is_none_or(|g| g < member.membership_generation) =>
            {
                self.upsert_member(member.clone(), rev);
            }
            Some(BoardSystemNote::MemberJoined { .. }) => {}
            Some(BoardSystemNote::MemberLeft {
                member_id,
                membership_generation,
            }) => self.mark_left(member_id, *membership_generation, rev),
            Some(BoardSystemNote::Tombstoned) => self.tombstoned = true,
            None => {}
        }
        // Replies that settle what they answer, as on the web board: an answer, a done report or a
        // decision reference.
        let reply_target = match event.kind {
            BoardEventKind::Answer | BoardEventKind::Done | BoardEventKind::DecisionRef => {
                event.reply_to.clone()
            }
            _ => None,
        };
        self.events.insert(seq, Tracked { value: event, rev });
        self.refresh_attention_seq(seq, rev);
        if let Some(target) = reply_target {
            self.settle(&target, seq, rev);
        }
    }

    /// Marks an event settled (answered or resolved) and takes it out of attention when held.
    fn settle(&mut self, event_id: &str, order: u64, rev: u64) {
        if !self.settled.contains_key(event_id) {
            self.settled.insert(event_id.to_owned(), order);
            self.refresh_attention(event_id, rev);
        }
    }

    /// Past an eighth more than [BOARD_MAX_SETTLED_MARKERS], drops the oldest markers of events the scope does not hold.
    fn trim_settled(&mut self) {
        if self.settled.len() <= BOARD_MAX_SETTLED_MARKERS + BOARD_MAX_SETTLED_MARKERS / 8 {
            return;
        }
        let mut unheld: Vec<(u64, String)> = self
            .settled
            .iter()
            .filter(|(event_id, _)| !self.seq_by_event.contains_key(*event_id))
            .map(|(event_id, order)| (*order, event_id.clone()))
            .collect();
        unheld.sort();
        let excess = self.settled.len() - BOARD_MAX_SETTLED_MARKERS;
        for (_, event_id) in unheld.into_iter().take(excess) {
            self.settled.remove(&event_id);
        }
    }

    fn upsert_member(&mut self, mut next: BoardMemberRecord, rev: u64) -> MemberChange {
        if let Some(held) = self.members.get(&next.thread_key) {
            let held = &held.value;
            if next.membership_generation < held.membership_generation {
                return MemberChange::Stale;
            }
            if next.membership_generation == held.membership_generation {
                if next.member_id != held.member_id {
                    return MemberChange::Stale;
                }
                // Same membership: it never turns active again, and its read marker only moves forward.
                next.active = held.active && next.active;
                next.last_read_seq = next.last_read_seq.max(held.last_read_seq);
                next.joined_at_seq = held.joined_at_seq;
                if next == *held {
                    return MemberChange::Unchanged;
                }
            } else if next.member_id != held.member_id {
                let old = held.member_id.clone();
                self.log_removal(RemovalKind::Member, old, rev);
            }
        }
        let thread = next.thread_key.clone();
        self.thread_by_member
            .insert(next.member_id.clone(), thread.clone());
        let is_viewer = self.viewer_member_id.as_deref() == Some(next.member_id.as_str())
            || self.viewer_thread.as_deref() == Some(thread.as_str());
        let mut hide_before = None;
        if is_viewer {
            // A later join sees nothing before its joined sequence: what the scope holds below it goes.
            if self
                .joined_at_seq
                .is_none_or(|joined| next.joined_at_seq > joined)
            {
                hide_before = Some(next.joined_at_seq);
            }
            if self.viewer_thread.as_deref() != Some(thread.as_str()) {
                self.viewer_thread = Some(thread.clone());
            }
            if self.viewer_member_id.as_deref() != Some(next.member_id.as_str()) {
                self.viewer_member_id = Some(next.member_id.clone());
            }
            self.joined_at_seq = Some(next.joined_at_seq);
            self.membership_generation = next.membership_generation;
            let read = next.last_read_seq.min(self.high_water_seq);
            self.last_read_seq = self.last_read_seq.max(read);
        }
        self.members.insert(thread, Tracked { value: next, rev });
        if let Some(joined_at_seq) = hide_before {
            let below: Vec<u64> = self
                .events
                .range(..joined_at_seq)
                .map(|(seq, _)| *seq)
                .collect();
            for seq in below {
                self.remove_event(seq, rev);
            }
        }
        MemberChange::Changed
    }

    fn mark_left(&mut self, member_id: &str, generation: u64, rev: u64) {
        let Some(thread) = self.thread_by_member.get(member_id) else {
            return;
        };
        if let Some(held) = self.members.get_mut(thread)
            && held.value.member_id == member_id
            && generation >= held.value.membership_generation
            && held.value.active
        {
            held.value.active = false;
            held.rev = rev;
        }
    }

    fn is_resolved(&self, event_id: &str) -> bool {
        self.settled.contains_key(event_id)
    }

    fn is_pinned(&self, event: &BoardEventRecord) -> bool {
        attention_kind(event).is_some() && !self.is_resolved(&event.event_id)
    }

    /// Puts a held event into its attention group or takes it out, as its kind and resolution say.
    fn refresh_attention(&mut self, event_id: &str, rev: u64) {
        let Some(&seq) = self.seq_by_event.get(event_id) else {
            return;
        };
        self.refresh_attention_seq(seq, rev);
    }

    fn refresh_attention_seq(&mut self, seq: u64, rev: u64) {
        let Some(held) = self.events.get(&seq) else {
            return;
        };
        let event = &held.value;
        let wanted = attention_kind(event)
            .filter(|_| !self.is_resolved(&event.event_id))
            .map(|kind| ProjectedBoardAttentionEntry {
                event_id: event.event_id.clone(),
                seq,
                kind,
                author: event.author.clone(),
            });
        match wanted {
            Some(entry) => {
                let root = event.root_event_id.clone();
                let group = self.attention.entry(root).or_insert_with(|| Tracked {
                    value: AttentionGroup::default(),
                    rev,
                });
                if group.value.entries.get(&seq) != Some(&entry) {
                    group.value.entries.insert(seq, entry);
                    group.rev = rev;
                }
            }
            None => {
                let emptied = if let Some(group) = self.attention.get_mut(&event.root_event_id)
                    && group.value.entries.remove(&seq).is_some()
                {
                    group.rev = rev;
                    group.value.entries.is_empty()
                } else {
                    false
                };
                if emptied {
                    let root = event.root_event_id.clone();
                    self.attention.remove(&root);
                    self.log_removal(RemovalKind::Attention, root, rev);
                }
            }
        }
    }

    fn apply_receipt(&mut self, receipt: BoardReceiptRecord) -> BoardApplyOutcome {
        let rev = self.next_rev();
        match self.merge_receipt(receipt, rev) {
            Ok(()) => self.commit(rev),
            Err(reason) => self.ignored(reason),
        }
    }

    /// Stores a receipt that moves its delivery forward, stamped `rev`.
    fn merge_receipt(
        &mut self,
        receipt: BoardReceiptRecord,
        rev: u64,
    ) -> Result<(), BoardIgnoreReason> {
        let Some(&event_seq) = self.seq_by_event.get(&receipt.event_id) else {
            return Err(BoardIgnoreReason::UnknownEventReceipt);
        };
        let key = (receipt.event_id.clone(), receipt.member_id.clone());
        if let Some(held) = self.receipts.get(&key) {
            if receipt.state < held.value.state {
                return Err(BoardIgnoreReason::RegressiveReceipt);
            }
            if receipt.state == held.value.state {
                return Err(BoardIgnoreReason::Unchanged);
            }
        }
        let resolved_event_id =
            (receipt.state == BoardDeliveryState::Resolved).then(|| receipt.event_id.clone());
        self.receipts.insert(
            key,
            Tracked {
                value: receipt,
                rev,
            },
        );
        if let Some(event_id) = resolved_event_id {
            self.settle(&event_id, event_seq, rev);
        }
        Ok(())
    }

    fn set_channels(&mut self, channels: Vec<BoardChannelRecord>, rev: u64) {
        let next: BTreeMap<_, _> = channels
            .into_iter()
            .map(|value| (value.name.clone(), Tracked { value, rev }))
            .collect();
        for name in std::mem::replace(&mut self.channels, next).into_keys() {
            if !self.channels.contains_key(&name) {
                self.log_removal(RemovalKind::Channel, name, rev);
            }
        }
    }

    fn refresh_overview(&mut self, rev: u64) {
        if !self.channels.is_empty() {
            let mut counts = BTreeMap::new();
            for row in self.events.values() {
                let e = &row.value;
                let count = counts
                    .entry(e.channel.as_deref().unwrap_or("main"))
                    .or_insert((0, 0, 0));
                count.0 += 1;
                count.1 += u64::from(e.seq > self.last_read_seq);
                count.2 += u64::from(self.is_pinned(e));
            }
            for row in self.channels.values_mut() {
                let c = &mut row.value;
                let next = counts.get(c.name.as_str()).copied().unwrap_or_default();
                if (c.event_count, c.unread_count, c.attention_count) != next {
                    (c.event_count, c.unread_count, c.attention_count) = next;
                    row.rev = rev;
                }
            }
        }
        if self.outcomes.is_empty() {
            return;
        }
        // Index each held event once. Explicit outcome ids never bleed into other
        // outcomes sharing the same channel.
        let mut activity = BTreeMap::new();
        for event in self.events.values().map(|r| &r.value) {
            let key = match event.outcome_id.as_deref() {
                Some(id) => (true, id),
                None if event.system.is_none() => {
                    (false, event.channel.as_deref().unwrap_or("main"))
                }
                None => continue,
            };
            let entry = activity.entry(key).or_insert((event, false));
            entry.0 = event;
            entry.1 |= self.is_pinned(event);
        }
        for row in &mut self.outcomes {
            let o = &mut row.value;
            let mut hosts: BTreeSet<&str> = BTreeSet::new();
            let mut working = false;
            for m in self.members.values().map(|r| &r.value).filter(|m| m.active) {
                if o.members.iter().any(|id| {
                    id == &m.member_id
                        || id == &m.thread_key
                        || m.alias.as_deref() == Some(id.trim_start_matches('@'))
                        || (id == "@owner" && m.origin == super::BoardMembershipOrigin::Owner)
                }) {
                    if let Some(name) = m.host_name.as_deref() {
                        hosts.insert(name);
                    }
                    working |= !m.muted && m.status == Some(BoardMemberStatus::Working);
                }
            }
            let by_id = activity.get(&(true, o.id.as_str()));
            let by_channel = o
                .channel
                .as_deref()
                .and_then(|name| activity.get(&(false, name.trim_start_matches('#'))));
            let linked = [by_id, by_channel];
            let latest = linked
                .into_iter()
                .flatten()
                .map(|(event, _)| *event)
                .max_by_key(|event| event.seq);
            let attention = linked.into_iter().flatten().any(|(_, pending)| *pending);
            let status = if attention {
                BoardOutcomeStatus::NeedsYou
            } else if latest.is_some_and(|e| e.kind == BoardEventKind::Done) {
                BoardOutcomeStatus::Done
            } else if working || latest.is_some_and(|e| e.kind == BoardEventKind::Progress) {
                BoardOutcomeStatus::Working
            } else {
                BoardOutcomeStatus::Waiting
            };
            let hosts_changed = o.host_names.len() != hosts.len()
                || !o
                    .host_names
                    .iter()
                    .map(String::as_str)
                    .eq(hosts.iter().copied());
            if hosts_changed {
                o.host_names = hosts.into_iter().map(str::to_owned).collect();
            }
            if replace(&mut o.status, status)
                | replace(&mut o.latest_seq, latest.map(|e| e.seq))
                | hosts_changed
            {
                row.rev = rev;
            }
        }
    }

    fn set_plan(&mut self, plan: BoardPlanRecord, rev: u64) {
        self.plan_revision = Some(plan.revision);
        self.goal = plan.goal;
        let old_outcomes = std::mem::take(&mut self.outcomes);
        let mut old_slots: Vec<Option<Tracked<ProjectedBoardOutcome>>> =
            old_outcomes.into_iter().map(Some).collect();
        let mut seen = BTreeSet::new();
        let mut next: Vec<Tracked<ProjectedBoardOutcome>> = Vec::new();
        for outcome in plan.outcomes {
            if next.len() == BOARD_MAX_OUTCOMES {
                break;
            }
            if !seen.insert(outcome.id.clone()) {
                continue;
            }
            let idx = next.len();
            let value = ProjectedBoardOutcome {
                channel: outcome.channel,
                members: outcome.members,
                latest_seq: None,
                status: BoardOutcomeStatus::Waiting,
                host_names: Vec::new(),
                id: outcome.id,
                text: outcome.text,
                index: idx as u32,
            };
            let matches_old = old_slots
                .get(idx)
                .and_then(Option::as_ref)
                .is_some_and(|held| {
                    let old = &held.value;
                    old.id == value.id
                        && old.text == value.text
                        && old.channel == value.channel
                        && old.members == value.members
                });
            let kept = if matches_old {
                old_slots[idx].take()
            } else {
                None
            };
            next.push(kept.unwrap_or(Tracked { value, rev }));
        }
        for held in old_slots.into_iter().flatten() {
            if !seen.contains(&held.value.id) {
                self.log_removal(RemovalKind::Outcome, held.value.id, rev);
            }
        }
        self.outcomes = next;
    }

    /// Folds a summary into the header. `true` when anything changed.
    fn merge_summary(&mut self, summary: BoardSummaryRecord) -> bool {
        let mut changed = false;
        changed |= replace(&mut self.owner_thread_id, Some(summary.owner_thread_id));
        let channels = self
            .reported_channels_revision
            .max(summary.channels_revision);
        changed |= replace(&mut self.reported_channels_revision, channels);
        let known = self.known_high_water_seq.max(summary.high_water);
        changed |= replace(&mut self.known_high_water_seq, known);
        let retained = self.retained_from_seq.max(summary.retained_from_seq);
        changed |= replace(&mut self.retained_from_seq, retained);
        changed |= replace(
            &mut self.summary_active_count,
            Some(summary.active_member_count),
        );
        let plan_revision = self
            .summary_plan_revision
            .map_or(summary.plan_revision, |held| {
                held.max(summary.plan_revision)
            });
        changed |= replace(&mut self.summary_plan_revision, Some(plan_revision));
        if summary.last_event_at.is_some() && summary.high_water >= self.high_water_seq {
            changed |= replace(&mut self.last_event_at, summary.last_event_at);
        }
        // A tombstone is final.
        let tombstoned = self.tombstoned || summary.tombstoned;
        changed |= replace(&mut self.tombstoned, tombstoned);
        changed |= replace(&mut self.read_only, summary.read_only);
        changed
    }

    pub(super) fn mark_read_up_to(&mut self, seq: u64) -> bool {
        let target = seq.min(self.high_water_seq);
        if target <= self.last_read_seq {
            return false;
        }
        self.last_read_seq = target;
        self.revision = self.next_rev();
        self.refresh_overview(self.revision);
        true
    }

    /// Drops the oldest settled events once the scope holds an eighth more than [BOARD_MAX_HELD_EVENTS].
    fn evict(&mut self, rev: u64) {
        let limit = BOARD_MAX_HELD_EVENTS + BOARD_MAX_HELD_EVENTS / 8;
        if self.events.len() <= limit {
            return;
        }
        let excess = self.events.len() - BOARD_MAX_HELD_EVENTS;
        let victims: Vec<u64> = self
            .events
            .iter()
            .filter(|(_, held)| !self.is_pinned(&held.value))
            .map(|(seq, _)| *seq)
            .take(excess)
            .collect();
        for seq in victims {
            self.remove_event(seq, rev);
        }
    }

    /// Takes one event out with its receipts and attention entry, and logs it as removed.
    fn remove_event(&mut self, seq: u64, rev: u64) {
        let Some(held) = self.events.remove(&seq) else {
            return;
        };
        let event = held.value;
        self.seq_by_event.remove(&event.event_id);
        let receipt_keys: Vec<(String, String)> = self
            .receipts
            .range((event.event_id.clone(), String::new())..)
            .take_while(|((id, _), _)| *id == event.event_id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in receipt_keys {
            self.receipts.remove(&key);
        }
        let mut emptied = false;
        if let Some(group) = self.attention.get_mut(&event.root_event_id)
            && group.value.entries.remove(&seq).is_some()
        {
            group.rev = rev;
            emptied = group.value.entries.is_empty();
        }
        if emptied {
            self.attention.remove(&event.root_event_id);
            self.log_removal(RemovalKind::Attention, event.root_event_id, rev);
        }
        self.log_removal(RemovalKind::Event, event.event_id, rev);
    }

    pub(super) fn log_removal(&mut self, kind: RemovalKind, id: String, rev: u64) {
        self.removals.push(Removal { rev, kind, id });
        if self.removals.len() > BOARD_MAX_REMOVAL_LOG {
            let cut = self.removals.len() / 2;
            let dropped = self.removals[cut - 1].rev;
            self.removals.drain(..cut);
            self.floor = self.floor.max(dropped);
        }
    }
}
