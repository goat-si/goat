//! Deliveries and parked-waiter wakes: who an event reaches, which waiters it satisfies, the
//! wakes and deliveries the host still owes, and closing a waiter (moved out of `ops.rs`).

use std::sync::atomic::Ordering;

use goat2_contracts::{
    BoardEvent, BoardEventId, BoardMemberId, BoardMembership, BoardWaiterId, BoardWaiterView,
    ThreadId,
};

use crate::delivery::DeliveryIntent;
use crate::error::{BoardError, BoardResult};
use crate::wake::matches_waiter;

use super::StatsCounters;
use super::handle::BoardHandle;
use super::records::RecordBody;

impl BoardHandle {
    // Only already queued deliveries reach here. Keep this separate from the emergency
    // fast path used to decide who wakes, especially for board_only owners.
    pub(super) fn delivery_priority(
        &self,
        index: &crate::state::EventIndex,
        recipient: &BoardMemberId,
    ) -> bool {
        index.fast_path
            || (index.direct_owner_update && Some(recipient) != self.owner_member.as_ref())
    }

    /// The deliveries an event made (its queued recipients, plus the owner when the wake policy wakes
    /// it); a receipt only posted to the board wakes nobody.
    pub(super) fn deliveries_for(
        &self,
        event: &BoardEvent,
        stats: &StatsCounters,
    ) -> Vec<DeliveryIntent> {
        if event.broadcast {
            stats
                .members_visited
                .fetch_add(self.state.active_members.len() as u64, Ordering::Relaxed);
        }
        let Some(index) = self.state.events.get(&event.event_id) else {
            return Vec::new();
        };
        let mut deliveries: Vec<DeliveryIntent> = index
            .receipts
            .iter()
            .filter(|(_, receipt)| receipt.state == goat2_contracts::BoardDeliveryState::Queued)
            .filter_map(|(member_id, _)| {
                let member = self.state.members.get(member_id)?;
                Some(DeliveryIntent {
                    event_id: event.event_id.clone(),
                    member_id: member_id.clone(),
                    thread_key: member.thread_key.clone(),
                    urgent: self.delivery_priority(index, member_id),
                })
            })
            .collect();
        deliveries.sort_by(|a, b| a.member_id.cmp(&b.member_id));
        deliveries
    }

    /// Parked waiters this event satisfies. They stay parked (and listed by [Self::pending_wakes])
    /// until the host confirms the wake with [Self::close_waiter], so a crash cannot lose a wake.
    pub(super) fn ready_waiters(
        &self,
        event: &BoardEvent,
        now_ms: u64,
    ) -> Vec<(BoardWaiterView, ThreadId)> {
        self.state
            .waiters
            .values()
            .filter_map(|waiter| {
                let member = self.state.members.get(&waiter.member_id)?;
                (now_ms < waiter.expires_at_ms
                    && member.active
                    && member.membership_generation == waiter.membership_generation
                    && event.seq >= member.joined_at_seq
                    && matches_waiter(waiter, event, &waiter.member_id, self.owner_member.as_ref()))
                .then(|| (waiter.clone(), member.thread_key.clone()))
            })
            .collect()
    }

    /// Every parked waiter that already has a matching event: wakes the host still owes. On a tombstoned
    /// board every parked waiter is owed (its wait was cancelled).
    pub(super) fn pending_wakes(
        &self,
        stats: &StatsCounters,
    ) -> BoardResult<Vec<(BoardWaiterView, ThreadId)>> {
        let found = self.pending_wake_events(stats)?;
        Ok((found.into_iter())
            .map(|(waiter, thread, _)| (waiter, thread))
            .collect())
    }

    /// [Self::pending_wakes] with the first event that satisfies each waiter (none on a tombstoned
    /// board): the event its wake is for.
    pub(super) fn pending_wake_events(
        &self,
        stats: &StatsCounters,
    ) -> BoardResult<Vec<(BoardWaiterView, ThreadId, Option<BoardEventId>)>> {
        let mut out = Vec::new();
        for waiter in self.state.waiters.values() {
            let Some(member) = self.state.members.get(&waiter.member_id) else {
                continue;
            };
            if self.state.tombstoned {
                out.push((waiter.clone(), member.thread_key.clone(), None));
                continue;
            }
            if !member.active || member.membership_generation != waiter.membership_generation {
                continue;
            }
            if let Some(event) = self.waiter_match(waiter, member, stats)? {
                out.push((waiter.clone(), member.thread_key.clone(), Some(event)));
            }
        }
        out.sort_by(|a, b| a.0.waiter_id.cmp(&b.0.waiter_id));
        Ok(out)
    }

    /// The first event that satisfies `waiter`: the event its wake is for. Replay uses the original
    /// event time. A late event cannot beat the timer and a timely answer stays a match even when
    /// its confirmation crosses the deadline.
    pub(super) fn waiter_match(
        &self,
        waiter: &BoardWaiterView,
        member: &BoardMembership,
        stats: &StatsCounters,
    ) -> BoardResult<Option<BoardEventId>> {
        let from = (waiter.after_seq + 1)
            .max(member.joined_at_seq)
            .max(self.header.retained_from_seq);
        let found = self.events_between(from, self.state.high_water, 1, stats, |event| {
            matches_waiter(waiter, event, &waiter.member_id, self.owner_member.as_ref())
                && chrono::DateTime::parse_from_rfc3339(&event.created_at)
                    .is_ok_and(|at| at.timestamp_millis() < waiter.expires_at_ms as i64)
        })?;
        Ok(found.into_iter().next().map(|event| event.event_id))
    }

    /// Deliveries not yet handed to their recipient (state queued).
    pub(super) fn pending_deliveries(&self) -> Vec<DeliveryIntent> {
        let mut out = Vec::new();
        for (member_id, event_ids) in &self.state.pending_by_member {
            let Some(member) = self.state.members.get(member_id) else {
                continue;
            };
            for event_id in event_ids {
                let Some(index) = self.state.events.get(event_id) else {
                    continue;
                };
                if index.receipts.get(member_id).is_some_and(|receipt| {
                    receipt.state == goat2_contracts::BoardDeliveryState::Queued
                }) {
                    out.push(DeliveryIntent {
                        event_id: event_id.clone(),
                        member_id: member_id.clone(),
                        thread_key: member.thread_key.clone(),
                        urgent: self.delivery_priority(index, member_id),
                    });
                }
            }
        }
        out.sort_by(|a, b| (&a.member_id, &a.event_id).cmp(&(&b.member_id, &b.event_id)));
        out
    }

    /// The lowest seq that unconfirmed work still needs: queued deliveries and open waiters. Compaction
    /// keeps everything from here on.
    pub(super) fn oldest_needed_seq(&self) -> Option<u64> {
        let deliveries = self
            .state
            .pending_by_member
            .iter()
            .flat_map(|(member_id, ids)| {
                ids.iter().filter_map(move |id| {
                    let index = self.state.events.get(id)?;
                    index
                        .receipts
                        .get(member_id)
                        .filter(|receipt| {
                            receipt.state == goat2_contracts::BoardDeliveryState::Queued
                        })
                        .map(|_| index.seq)
                })
            });
        let waiters = self
            .state
            .waiters
            .values()
            .map(|waiter| waiter.after_seq + 1);
        deliveries.chain(waiters).min()
    }

    /// End a parked waiter (the host delivered its wake, or it is no longer wanted).
    pub(super) fn close_waiter(
        &mut self,
        waiter_id: &BoardWaiterId,
        reason: &str,
    ) -> BoardResult<Option<BoardWaiterView>> {
        let Some(waiter) = self.state.waiters.get(waiter_id).cloned() else {
            return Ok(None);
        };
        if self.read_only.is_some() {
            return Err(BoardError::ReadOnly(
                self.read_only
                    .clone()
                    .unwrap_or(crate::error::ReadOnlyReason::SnapshotCorrupt),
            ));
        }
        self.commit(RecordBody::WaiterClosed {
            waiter_id: waiter_id.clone(),
            reason: reason.into(),
        })?;
        Ok(Some(waiter))
    }
}
