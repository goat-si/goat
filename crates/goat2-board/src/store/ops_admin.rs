//! Membership, deliveries, the plan, tombstones and compaction.

use std::sync::atomic::Ordering;

use goat2_contracts::{
    BoardAckInput, BoardAckResult, BoardDeliveryReceipt, BoardEvent, BoardEventId, BoardEventKind,
    BoardJoinResult, BoardLeaveResult, BoardMemberId, BoardMembersInput, BoardMembersResult,
    BoardMembership, BoardMembershipOrigin, BoardPlanReadResult, BoardPlanUpdateInput,
    BoardPlanUpdateResult, BoardPrincipal, BoardProvenance, BoardSystemChange, BoardTrustPartition,
    BoardWaiterId, ThreadId,
};

use crate::delivery::{DeliveryStep, ackable, advance};
use crate::error::{BoardError, BoardResult};
use crate::plan::apply_update;
use crate::principal::AuthenticatedPrincipal;
use crate::trust::check_join_partition;

use super::handle::BoardHandle;
use super::records::{ChannelDelta, RecordBody};
use super::{StatsCounters, TombstoneOutcome};
use crate::validate::{alias_name, channel_name};
use goat2_contracts::{
    BOARD_DEFAULT_CHANNEL, BOARD_MAX_CHANNELS, BoardChannel, BoardChannelInput, BoardChannelOp,
    BoardChannelResult, BoardJoinInput, BoardMemberStatus, BoardRosterEntry,
};

impl BoardHandle {
    /// Append a host-written system event.
    pub(super) fn commit_system(
        &mut self,
        change: BoardSystemChange,
        text: &str,
        now_ms: u64,
        created_at: String,
    ) -> BoardResult<BoardEvent> {
        let seq = self.state.high_water + 1;
        let event_id = BoardEventId::new(format!("bev_{}", uuid::Uuid::new_v4().simple()));
        let event = BoardEvent {
            channel: None,
            outcome_id: None,
            board_id: self.board_id.clone(),
            epoch: self.header.epoch.clone(),
            seq,
            root_event_id: event_id.clone(),
            event_id,
            author: BoardPrincipal::System,
            kind: BoardEventKind::System,
            text: text.to_owned(),
            to: Vec::new(),
            broadcast: false,
            reply_to: None,
            hop: 0,
            membership_generation: 0,
            urgent: false,
            attachment_ids: Vec::new(),
            provenance: BoardProvenance::Trusted,
            created_at,
            client_request_id: None,
            system: Some(change),
        };
        self.commit(RecordBody::Event {
            seq,
            at_ms: now_ms,
            principal_key: "system".into(),
            client_request_id: None,
            payload_hash: None,
            auto_mute: false,
            event: Box::new(event.clone()),
        })?;
        Ok(event)
    }

    /// Add a membership for thread_key (or return its active one).
    pub(super) fn add_member(
        &mut self,
        thread_key: &ThreadId,
        origin: BoardMembershipOrigin,
        partition: BoardTrustPartition,
        now_ms: u64,
        created_at: String,
    ) -> BoardResult<BoardMembership> {
        self.ensure_writable()?;
        if let Some(member) = self
            .state
            .thread_members
            .get(thread_key)
            .and_then(|id| self.state.members.get(id))
            .filter(|member| member.active)
        {
            return Ok(member.clone());
        }
        // A thread that was a member and left joins again only explicitly (`board.join`, from the
        // next seq): an implicit child enrolment never brings it back.
        if origin == BoardMembershipOrigin::ImplicitChild
            && self.thread_generations.contains_key(thread_key)
        {
            return Err(BoardError::Forbidden(
                "this thread left the board; it can only come back with board.join".into(),
            ));
        }
        if origin != BoardMembershipOrigin::Owner {
            check_join_partition(self.partition(), partition)?;
        }
        let joined_at_seq = match origin {
            BoardMembershipOrigin::ExplicitJoin => self.state.high_water + 1,
            BoardMembershipOrigin::Owner | BoardMembershipOrigin::ImplicitChild => 1,
        };
        let membership = BoardMembership {
            alias: None,
            host_name: None,
            channels: vec![],
            muted: false,
            status: None,
            last_post_seq: None,
            member_id: BoardMemberId::new(format!("bmb_{}", uuid::Uuid::new_v4().simple())),
            thread_key: thread_key.clone(),
            origin,
            membership_generation: self
                .thread_generations
                .get(thread_key)
                .copied()
                .unwrap_or(0)
                + 1,
            joined_at_seq,
            active: true,
            last_read_seq: joined_at_seq.saturating_sub(1),
            trust_partition: partition,
        };
        self.commit_system(
            BoardSystemChange::MemberJoined {
                membership: membership.clone(),
            },
            "A member joined.",
            now_ms,
            created_at,
        )?;
        Ok(membership)
    }

    pub(super) fn join(
        &mut self,
        input: &BoardJoinInput,
        principal: &AuthenticatedPrincipal,
        now_ms: u64,
        created_at: String,
    ) -> BoardResult<BoardJoinResult> {
        let AuthenticatedPrincipal::Thread {
            thread_key,
            partition,
        } = principal
        else {
            return Err(BoardError::Forbidden(
                "only a thread can join a board".into(),
            ));
        };
        self.ensure_writable()?;
        let existing = self.state.thread_members.get(thread_key);
        if existing.is_some() {
            self.resolve(principal)?;
        }
        let alias = input.alias.as_deref().map(alias_name).transpose()?;
        if let Some(name) = &alias {
            if *partition == BoardTrustPartition::External {
                return Err(BoardError::Forbidden(
                    "external aliases are disabled".into(),
                ));
            }
            self.check_alias(existing, name, now_ms)?;
        }
        let mut names = std::collections::BTreeSet::new();
        for raw in &input.channels {
            let name = channel_name(raw)?;
            if self.state.channels.get(&name).is_some_and(|ch| ch.archived) {
                return Err(BoardError::InvalidInput("archived channel".into()));
            }
            if name != BOARD_DEFAULT_CHANNEL {
                names.insert(name);
            }
        }
        self.check_capacity(
            names
                .iter()
                .filter(|n| !self.state.channels.contains_key(*n))
                .count(),
        )?;
        let membership = self.add_member(
            thread_key,
            BoardMembershipOrigin::ExplicitJoin,
            *partition,
            now_ms,
            created_at.clone(),
        )?;
        let id = membership.member_id;
        if alias.is_some() {
            self.set_alias(&id, alias, now_ms)?;
        }
        for name in names {
            self.subscribe(name, id.clone(), None, created_at.clone())?;
        }
        let mut membership = self.state.members[&id].clone();
        self.enrich(&mut membership);
        Ok(BoardJoinResult {
            membership,
            epoch: self.header.epoch.clone(),
        })
    }

    /// End the caller's membership; returns its cancelled waiters (their sync edges go with them).
    pub(super) fn leave(
        &mut self,
        principal: &AuthenticatedPrincipal,
        now_ms: u64,
        created_at: String,
    ) -> BoardResult<(BoardLeaveResult, Vec<BoardWaiterId>)> {
        self.ensure_writable()?;
        let caller = self.resolve(principal)?;
        let Some(member) = caller.member else {
            return Err(BoardError::Forbidden(
                "only a member thread can leave".into(),
            ));
        };
        if caller.is_owner {
            return Err(BoardError::Forbidden(
                "the owner cannot leave its own board".into(),
            ));
        }
        let waiters: Vec<BoardWaiterId> = self
            .state
            .waiters_by_member
            .get(&member.member_id)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default();
        for waiter_id in &waiters {
            self.commit(RecordBody::WaiterClosed {
                waiter_id: waiter_id.clone(),
                reason: "left".into(),
            })?;
        }
        self.commit_system(
            BoardSystemChange::MemberLeft {
                member_id: member.member_id.clone(),
                membership_generation: member.membership_generation,
            },
            "A member left.",
            now_ms,
            created_at,
        )?;
        Ok((
            BoardLeaveResult {
                member_id: member.member_id,
                cancelled_waiters: u32::try_from(waiters.len()).unwrap_or(u32::MAX),
            },
            waiters,
        ))
    }

    pub(super) fn members(
        &self,
        principal: &AuthenticatedPrincipal,
        input: &BoardMembersInput,
        stats: &StatsCounters,
    ) -> BoardResult<BoardMembersResult> {
        self.resolve(principal)?;
        let mut members: Vec<BoardMembership> = if input.include_inactive {
            self.state.members.values().cloned().collect()
        } else {
            self.state
                .active_members
                .iter()
                .filter_map(|id| self.state.members.get(id).cloned())
                .collect()
        };
        stats
            .members_visited
            .fetch_add(members.len() as u64, Ordering::Relaxed);
        members.sort_by(|a, b| a.member_id.cmp(&b.member_id));
        let roster = members
            .iter_mut()
            .map(|m| {
                self.enrich(m);
                BoardRosterEntry {
                    member_id: m.member_id.clone(),
                    thread_key: m.thread_key.clone(),
                    alias: m.alias.clone(),
                    host_name: m.host_name.clone(),
                    status: m.status.unwrap_or(BoardMemberStatus::Done),
                    muted: m.muted,
                    channels: m.channels.clone(),
                    last_read_seq: m.last_read_seq,
                    last_post_seq: m.last_post_seq,
                    active: m.active,
                }
            })
            .collect();
        Ok(BoardMembersResult {
            channels: self.channels(false),
            roster,
            board_id: self.board_id.clone(),
            members,
        })
    }

    fn advance_receipt(
        &mut self,
        event_id: &BoardEventId,
        member_id: &BoardMemberId,
        requested: goat2_contracts::BoardDeliveryState,
        updated_at: String,
    ) -> BoardResult<BoardDeliveryReceipt> {
        let current = self
            .state
            .events
            .get(event_id)
            .and_then(|index| index.receipts.get(member_id))
            .cloned()
            .ok_or_else(|| BoardError::InvalidInput("not a recipient of that event".into()))?;
        match advance(current.state, requested) {
            DeliveryStep::Unchanged(_) => Ok(current),
            DeliveryStep::Advanced(state) => {
                let receipt = BoardDeliveryReceipt {
                    event_id: event_id.clone(),
                    member_id: member_id.clone(),
                    state,
                    updated_at,
                };
                self.commit(RecordBody::Receipt {
                    receipt: receipt.clone(),
                })?;
                Ok(receipt)
            }
        }
    }

    /// The host handed the event to the recipient's mailbox.
    pub(super) fn mark_accepted(
        &mut self,
        event_id: &BoardEventId,
        member_id: &BoardMemberId,
        updated_at: String,
    ) -> BoardResult<BoardDeliveryReceipt> {
        self.ensure_writable()?;
        self.advance_receipt(
            event_id,
            member_id,
            goat2_contracts::BoardDeliveryState::Accepted,
            updated_at,
        )
    }

    pub(super) fn ack(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardAckInput,
        updated_at: String,
        stats: &StatsCounters,
    ) -> BoardResult<BoardAckResult> {
        self.ensure_writable()?;
        let caller = self.resolve(principal)?;
        if caller.author == BoardPrincipal::Person {
            return self.person_resolve(input, updated_at, stats);
        }
        let Some(member_id) = caller.member_id().cloned() else {
            return Err(BoardError::Forbidden(
                "only a member thread acknowledges".into(),
            ));
        };
        if !ackable(input.state) {
            return Err(BoardError::InvalidInput(
                "only read or resolved can be acknowledged".into(),
            ));
        }
        let receipt = self.advance_receipt(&input.event_id, &member_id, input.state, updated_at)?;
        Ok(BoardAckResult { receipt })
    }

    /// The person clears an item that asks for them. Recorded once per event as the person's
    /// resolution, shown as the owner membership's resolved receipt: the owner thread's person speaks
    /// for it on its own board. It never touches a member's delivery.
    fn person_resolve(
        &mut self,
        input: &BoardAckInput,
        updated_at: String,
        stats: &StatsCounters,
    ) -> BoardResult<BoardAckResult> {
        if input.state != goat2_contracts::BoardDeliveryState::Resolved {
            return Err(BoardError::InvalidInput(
                "the person can only resolve an item".into(),
            ));
        }
        let Some(owner) = self.owner_member.clone() else {
            return Err(BoardError::InvalidInput(
                "this board has no owner to resolve for".into(),
            ));
        };
        let not_found = || BoardError::InvalidInput("no such item on this board".into());
        let index = self
            .state
            .events
            .get(&input.event_id)
            .ok_or_else(not_found)?;
        if let Some(done) = &index.person_resolved {
            return Ok(BoardAckResult {
                receipt: done.clone(),
            });
        }
        let event = self.event_at(index.seq, stats)?.ok_or_else(not_found)?;
        let asks = matches!(
            event.kind,
            BoardEventKind::Ask | BoardEventKind::Blocked | BoardEventKind::Emergency
        ) || event.urgent;
        if !asks || event.author == BoardPrincipal::Person {
            return Err(BoardError::InvalidInput(
                "only an item that needs you can be resolved".into(),
            ));
        }
        let receipt = BoardDeliveryReceipt {
            event_id: input.event_id.clone(),
            member_id: owner,
            state: goat2_contracts::BoardDeliveryState::Resolved,
            updated_at,
        };
        self.commit(RecordBody::PersonResolved {
            receipt: receipt.clone(),
        })?;
        Ok(BoardAckResult { receipt })
    }

    pub(super) fn plan_read(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> BoardResult<BoardPlanReadResult> {
        self.resolve(principal)?;
        Ok(BoardPlanReadResult {
            plan: self.plan.clone(),
        })
    }

    pub(super) fn plan_update(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardPlanUpdateInput,
        updated_at: String,
    ) -> BoardResult<BoardPlanUpdateResult> {
        self.ensure_writable()?;
        let caller = self.resolve(principal)?;
        if !(caller.author == BoardPrincipal::Person || caller.is_owner) {
            return Err(BoardError::Forbidden(
                "only the person or the owner edits the plan".into(),
            ));
        }
        let plan = apply_update(&self.plan, input, updated_at)?;
        self.commit(RecordBody::Plan { plan: plan.clone() })?;
        self.write_plan_file()?;
        Ok(BoardPlanUpdateResult { plan })
    }

    /// Delete the board. Later writes, joins and acks are refused; waiters and pending deliveries end.
    pub(super) fn tombstone(
        &mut self,
        principal: &AuthenticatedPrincipal,
        now_ms: u64,
        created_at: String,
    ) -> BoardResult<TombstoneOutcome> {
        if let Some(reason) = &self.read_only {
            return Err(BoardError::ReadOnly(reason.clone()));
        }
        if self.state.tombstoned {
            return Ok(TombstoneOutcome {
                cancelled_waiters: Vec::new(),
                cancelled_deliveries: 0,
            });
        }
        let caller = self.resolve(principal)?;
        if !(matches!(
            caller.author,
            BoardPrincipal::Person | BoardPrincipal::System
        ) || caller.is_owner)
        {
            return Err(BoardError::Forbidden(
                "only the person or the owner deletes a board".into(),
            ));
        }
        let cancelled_waiters: Vec<BoardWaiterId> = self.state.waiters.keys().cloned().collect();
        let cancelled_deliveries = self.pending_deliveries().len();
        self.commit_system(
            BoardSystemChange::Tombstoned,
            "The board was deleted.",
            now_ms,
            created_at,
        )?;
        // Committed above; the snapshot is derived and a failed write is retried later.
        if self.write_snapshot().is_err() {
            self.snapshot_failures += 1;
        }
        Ok(TombstoneOutcome {
            cancelled_waiters,
            cancelled_deliveries,
        })
    }
}

impl BoardHandle {
    pub(super) fn recipient(&self, raw: &str) -> BoardResult<BoardMemberId> {
        let id = if raw.starts_with("bmb_") {
            Some(BoardMemberId::new(raw))
        } else if raw.eq_ignore_ascii_case("@owner") {
            self.owner_member.clone()
        } else if raw.starts_with('@') {
            self.state.aliases.get(&alias_name(raw)?).cloned()
        } else {
            None
        };
        id.filter(|id| self.state.active_members.contains(id))
            .ok_or_else(|| BoardError::InvalidInput("unknown or inactive recipient".into()))
    }

    fn check_alias(&self, id: Option<&BoardMemberId>, alias: &str, now: u64) -> BoardResult<()> {
        if self
            .state
            .aliases
            .get(alias)
            .is_some_and(|taken| Some(taken) != id)
            || self
                .state
                .released_aliases
                .get(alias)
                .is_some_and(|at| now.saturating_sub(*at) < crate::limits::IDEMPOTENCY_WINDOW_MS)
        {
            return Err(BoardError::InvalidInput("alias unavailable".into()));
        }
        Ok(())
    }

    pub(super) fn set_alias(
        &mut self,
        id: &BoardMemberId,
        alias: Option<String>,
        now: u64,
    ) -> BoardResult<()> {
        self.ensure_writable()?;
        let member = self
            .state
            .members
            .get(id)
            .filter(|m| m.active)
            .ok_or(BoardError::NotMember)?;
        let alias = alias.as_deref().map(alias_name).transpose()?;
        if let Some(name) = &alias {
            if member.trust_partition == BoardTrustPartition::External {
                return Err(BoardError::Forbidden(
                    "external aliases are disabled".into(),
                ));
            }
            self.check_alias(Some(id), name, now)?;
        }
        if member.alias != alias {
            self.commit_at(
                RecordBody::Channel {
                    delta: ChannelDelta::SetAlias {
                        member_id: id.clone(),
                        alias,
                    },
                },
                Some(now),
            )?;
        }
        Ok(())
    }

    fn check_capacity(&self, additional: usize) -> BoardResult<()> {
        if self.state.channels.len() + additional > BOARD_MAX_CHANNELS {
            return Err(BoardError::InvalidInput("channel limit reached".into()));
        }
        Ok(())
    }

    fn create_channel(
        &mut self,
        name: String,
        topic: Option<String>,
        created_at: String,
    ) -> BoardResult<()> {
        if topic
            .as_deref()
            .is_some_and(|t| t.chars().count() > 256 || t.chars().any(char::is_control))
        {
            return Err(BoardError::InvalidInput("invalid channel topic".into()));
        }
        self.check_capacity(1)?;
        self.commit(RecordBody::Channel {
            delta: ChannelDelta::Create {
                channel: BoardChannel {
                    name,
                    topic,
                    archived: false,
                    subscribers: Vec::new(),
                    created_at,
                },
            },
        })?;
        Ok(())
    }

    fn subscribe(
        &mut self,
        name: String,
        member_id: BoardMemberId,
        topic: Option<String>,
        created_at: String,
    ) -> BoardResult<()> {
        if !self.state.channels.contains_key(&name) {
            self.create_channel(name.clone(), topic, created_at)?;
        }
        if !self.state.channels[&name].subscribers.contains(&member_id) {
            self.commit(RecordBody::Channel {
                delta: ChannelDelta::Subscribe { name, member_id },
            })?;
        }
        Ok(())
    }

    fn channels(&self, include_archived: bool) -> Vec<BoardChannel> {
        self.state
            .channels
            .values()
            .filter(|ch| include_archived || !ch.archived)
            .cloned()
            .collect()
    }

    pub(super) fn channel(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardChannelInput,
        created_at: String,
    ) -> BoardResult<BoardChannelResult> {
        use BoardChannelOp::*;
        let caller = self.resolve(principal)?;
        let admin = caller.is_owner || caller.author == BoardPrincipal::Person;
        if !admin && caller.member.is_none() {
            return Err(BoardError::Forbidden(
                "only a member or person may manage channels".into(),
            ));
        }
        if input.op == List {
            return Ok(BoardChannelResult {
                board_id: self.board_id.clone(),
                channels_revision: self.state.channels_revision,
                channel: None,
                channels: self.channels(input.include_archived),
            });
        }
        self.ensure_writable()?;
        let name = channel_name(input.channel.as_deref().unwrap_or_default())?;
        let current = self.state.channels.get(&name);
        if name == BOARD_DEFAULT_CHANNEL || current.is_some_and(|ch| ch.archived) {
            return Err(BoardError::InvalidInput(
                "implicit or archived channel".into(),
            ));
        }
        match input.op {
            Create => {
                if current.is_some() {
                    return Err(BoardError::InvalidInput("channel already exists".into()));
                }
                self.create_channel(name.clone(), input.topic.clone(), created_at)?;
            }
            Archive => {
                if !admin {
                    return Err(BoardError::Forbidden(
                        "only the owner or person may archive".into(),
                    ));
                }
                if current.is_none() {
                    return Err(BoardError::InvalidInput("unknown channel".into()));
                }
                self.commit(RecordBody::Channel {
                    delta: ChannelDelta::Archive { name: name.clone() },
                })?;
            }
            Subscribe | Unsubscribe => {
                let id = match &input.member_id {
                    Some(raw) => self.recipient(raw)?,
                    None => caller
                        .member_id()
                        .cloned()
                        .ok_or_else(|| BoardError::InvalidInput("memberId required".into()))?,
                };
                if !admin && caller.member_id() != Some(&id) {
                    return Err(BoardError::Forbidden(
                        "cannot change another member's subscriptions".into(),
                    ));
                }
                if input.op == Subscribe {
                    self.subscribe(name.clone(), id, input.topic.clone(), created_at)?;
                } else if current
                    .ok_or_else(|| BoardError::InvalidInput("unknown channel".into()))?
                    .subscribers
                    .contains(&id)
                {
                    self.commit(RecordBody::Channel {
                        delta: ChannelDelta::Unsubscribe {
                            name: name.clone(),
                            member_id: id,
                        },
                    })?;
                }
            }
            List => unreachable!(),
        }
        Ok(BoardChannelResult {
            board_id: self.board_id.clone(),
            channels_revision: self.state.channels_revision,
            channel: self.state.channels.get(&name).cloned(),
            channels: Vec::new(),
        })
    }

    pub(super) fn member_channels(&self, m: &BoardMembership) -> Vec<String> {
        std::iter::once(BOARD_DEFAULT_CHANNEL.to_owned())
            .chain(m.channels.iter().cloned())
            .collect()
    }

    fn enrich(&self, m: &mut BoardMembership) {
        let id = &m.member_id;
        m.channels = self.member_channels(m);
        m.muted = self.state.muted_members.contains(id);
        m.last_read_seq = m
            .last_read_seq
            .max(self.state.read_cursors.get(id).copied().unwrap_or_default());
        m.last_post_seq = self.state.last_post_seq_by_member.get(id).copied();
        m.status = m.active.then(|| {
            if self.state.done_members.contains(id) {
                BoardMemberStatus::Done
            } else if m.muted {
                BoardMemberStatus::Muted
            } else {
                BoardMemberStatus::Waiting
            }
        });
    }

    /// Settled-work quiescence on a `board_only` board: when a non-owner member posts `done` and
    /// every active non-owner member is now in `done_members`, wake the owner once as a follow-up.
    pub(super) fn settled_owner_wake(&self, event: &BoardEvent, owner: &BoardMemberId) -> bool {
        if event.kind != BoardEventKind::Done
            || !matches!(event.author, BoardPrincipal::Member { .. })
        {
            return false;
        }
        let mut has_non_owner = false;
        for id in &self.state.active_members {
            if id == owner {
                continue;
            }
            has_non_owner = true;
            if !self.state.done_members.contains(id) {
                return false;
            }
        }
        has_non_owner
    }

    /// Builds a self-contained snapshot for the 0-token stall monitor and `board status`.
    /// Callers enrich `working` and `held` from live host thread state before calling
    /// [crate::monitor::diagnose_stall].
    pub(super) fn member_threads(&self) -> Vec<(BoardMemberId, ThreadId)> {
        let members = self.state.members.values();
        members
            .map(|m| (m.member_id.clone(), m.thread_key.clone()))
            .collect()
    }

    pub(super) fn stall_snapshot(&self) -> (goat2_contracts::BoardSummary, crate::StallSnapshot) {
        let mut members: Vec<crate::StallMemberInfo> = self
            .state
            .active_members
            .iter()
            .filter_map(|id| self.state.members.get(id))
            .map(|m| {
                let id = &m.member_id;
                let last_read_seq = m
                    .last_read_seq
                    .max(self.state.read_cursors.get(id).copied().unwrap_or_default());
                let has_parked_waiter = self
                    .state
                    .waiters_by_member
                    .get(id)
                    .is_some_and(|w| !w.is_empty());
                crate::StallMemberInfo {
                    member_id: id.clone(),
                    thread_key: m.thread_key.clone(),
                    alias: m.alias.clone(),
                    is_owner: Some(id) == self.owner_member.as_ref(),
                    active: m.active,
                    working: false,
                    queued: false,
                    done: self.state.done_members.contains(id),
                    muted: self.state.muted_members.contains(id),
                    held: false,
                    remote: false,
                    joined_at_seq: m.joined_at_seq,
                    last_read_seq,
                    last_post_seq: self.state.last_post_seq_by_member.get(id).copied(),
                    has_parked_waiter,
                }
            })
            .collect();
        members.sort_by(|a, b| (!a.is_owner, &a.member_id).cmp(&(!b.is_owner, &b.member_id)));
        let mut resolved_by_event = std::collections::HashMap::new();
        for event in &self.state.recent_events {
            let resolved = self.state.resolved_receipts(&event.event_id);
            if !resolved.is_empty() {
                resolved_by_event.insert(
                    event.event_id.clone(),
                    resolved.into_iter().map(|r| r.member_id).collect(),
                );
            }
        }
        let snapshot = crate::StallSnapshot {
            board_id: self.board_id.clone(),
            high_water: self.state.high_water,
            tombstoned: self.state.tombstoned,
            owner_member_id: self.owner_member.clone(),
            members,
            recent_events: self.state.recent_events.iter().cloned().collect(),
            plan_outcome_ids: self.plan.outcomes.iter().map(|o| o.id.clone()).collect(),
            resolved_by_event,
        };
        (self.summary(), snapshot)
    }

    /// Resolves an optional operator wake target (`None` -> owner, or `bmb_*`, `@owner`, `@alias`,
    /// or `thr_*` thread key) to an active `(member_id, thread_key, high_water)`.
    pub(super) fn resolve_wake_target(
        &self,
        member_ref: Option<&str>,
    ) -> BoardResult<(BoardMemberId, ThreadId, u64)> {
        if self.state.tombstoned {
            return Err(BoardError::Tombstoned);
        }
        let member_id = match member_ref.map(str::trim).filter(|s| !s.is_empty()) {
            None => self
                .owner_member
                .clone()
                .filter(|id| self.state.active_members.contains(id))
                .ok_or_else(|| BoardError::InvalidInput("board has no active owner".into()))?,
            Some(raw) => {
                if raw.starts_with("bmb_") || raw.starts_with('@') {
                    self.recipient(raw)?
                } else if let Some(id) = self.state.thread_members.get(&ThreadId::new(raw))
                    && self.state.active_members.contains(id)
                {
                    id.clone()
                } else if let Some(id) = self.state.aliases.get(&raw.to_lowercase())
                    && self.state.active_members.contains(id)
                {
                    id.clone()
                } else {
                    return Err(BoardError::InvalidInput(
                        "unknown or inactive wake target member".into(),
                    ));
                }
            }
        };
        let member = self
            .state
            .members
            .get(&member_id)
            .filter(|m| m.active)
            .ok_or(BoardError::NotMember)?;
        Ok((member_id, member.thread_key.clone(), self.state.high_water))
    }
}
