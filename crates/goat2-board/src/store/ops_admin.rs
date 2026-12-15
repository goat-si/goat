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
use super::records::RecordBody;
use super::{StatsCounters, TombstoneOutcome};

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
        let membership = self.add_member(
            thread_key,
            BoardMembershipOrigin::ExplicitJoin,
            *partition,
            now_ms,
            created_at,
        )?;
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
        Ok(BoardMembersResult {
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
    ) -> BoardResult<BoardAckResult> {
        self.ensure_writable()?;
        let caller = self.resolve(principal)?;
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
        let cancelled_deliveries = self
            .state
            .pending_by_member
            .values()
            .map(|ids| ids.len())
            .sum();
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
