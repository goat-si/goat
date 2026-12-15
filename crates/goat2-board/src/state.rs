//! Incremental indexes over a board's committed records.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

use goat2_contracts::{
    BoardDeliveryReceipt, BoardDeliveryState, BoardEvent, BoardEventId, BoardMemberId,
    BoardMembership, BoardSystemChange, BoardWaiterId, BoardWaiterView, ThreadId,
};

/// Number of recent events held in memory for reads.
pub const RECENT_EVENTS_CAPACITY: usize = 1024;

/// Event metadata kept after its text leaves the recent event cache.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventIndex {
    pub seq: u64,
    #[serde(default)]
    pub urgent: bool,
    /// The event may steer its recipients ([crate::wake::fast_path]). Absent in a snapshot an older
    /// build wrote: false, so old data never gains a steer.
    #[serde(default)]
    pub fast_path: bool,
    pub receipts: HashMap<BoardMemberId, BoardDeliveryReceipt>,
}

/// Indexes change only after the corresponding journal record has been committed.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardState {
    pub high_water: u64,
    pub active_members: HashSet<BoardMemberId>,
    pub thread_members: HashMap<ThreadId, BoardMemberId>,
    pub members: HashMap<BoardMemberId, BoardMembership>,
    pub events: HashMap<BoardEventId, EventIndex>,
    #[serde(skip)]
    pub recent_events: VecDeque<BoardEvent>,
    pub pending_by_member: HashMap<BoardMemberId, HashSet<BoardEventId>>,
    pub waiters: HashMap<BoardWaiterId, BoardWaiterView>,
    pub waiters_by_member: HashMap<BoardMemberId, HashSet<BoardWaiterId>>,
    pub tombstoned: bool,
}

impl BoardState {
    /// Apply a committed event and its membership change.
    pub fn apply_event(&mut self, event: BoardEvent) {
        self.high_water = event.seq;
        if let Some(change) = &event.system {
            match change {
                BoardSystemChange::MemberJoined { membership } => {
                    self.apply_membership(membership.clone())
                }
                BoardSystemChange::MemberLeft {
                    member_id,
                    membership_generation,
                } => {
                    if let Some(member) = self.members.get_mut(member_id)
                        && member.membership_generation == *membership_generation
                    {
                        member.active = false;
                        self.active_members.remove(member_id);
                        if self.thread_members.get(&member.thread_key) == Some(member_id) {
                            self.thread_members.remove(&member.thread_key);
                        }
                    }
                }
                BoardSystemChange::Tombstoned => self.tombstoned = true,
            }
        }
        self.events
            .entry(event.event_id.clone())
            .or_insert_with(|| EventIndex {
                seq: event.seq,
                urgent: event.urgent,
                fast_path: crate::wake::fast_path(&event),
                receipts: HashMap::new(),
            });
        self.recent_events.push_back(event);
        if self.recent_events.len() > RECENT_EVENTS_CAPACITY {
            self.recent_events.pop_front();
        }
    }

    /// Replace a membership without scanning historical members.
    pub fn apply_membership(&mut self, member: BoardMembership) {
        if let Some(previous) = self.members.get(&member.member_id) {
            self.active_members.remove(&previous.member_id);
            if self.thread_members.get(&previous.thread_key) == Some(&previous.member_id) {
                self.thread_members.remove(&previous.thread_key);
            }
        }
        if member.active {
            if let Some(old_id) = self.thread_members.get(&member.thread_key)
                && old_id != &member.member_id
            {
                self.active_members.remove(old_id);
                if let Some(old_member) = self.members.get_mut(old_id) {
                    old_member.active = false;
                }
            }
            self.active_members.insert(member.member_id.clone());
            self.thread_members
                .insert(member.thread_key.clone(), member.member_id.clone());
        }
        self.members.insert(member.member_id.clone(), member);
    }

    /// Apply a receipt without allowing a replay to move the delivery backwards.
    pub fn apply_receipt(&mut self, receipt: BoardDeliveryReceipt) {
        let Some(event) = self.events.get_mut(&receipt.event_id) else {
            return;
        };
        if event
            .receipts
            .get(&receipt.member_id)
            .is_some_and(|old| old.state >= receipt.state)
        {
            return;
        }
        if receipt.state < BoardDeliveryState::Resolved {
            self.pending_by_member
                .entry(receipt.member_id.clone())
                .or_default()
                .insert(receipt.event_id.clone());
        } else if let Some(pending) = self.pending_by_member.get_mut(&receipt.member_id) {
            pending.remove(&receipt.event_id);
            if pending.is_empty() {
                self.pending_by_member.remove(&receipt.member_id);
            }
        }
        event.receipts.insert(receipt.member_id.clone(), receipt);
    }

    /// Add or replace a durable waiter.
    pub fn park_waiter(&mut self, waiter: BoardWaiterView) {
        self.close_waiter(&waiter.waiter_id);
        self.waiters_by_member
            .entry(waiter.member_id.clone())
            .or_default()
            .insert(waiter.waiter_id.clone());
        self.waiters.insert(waiter.waiter_id.clone(), waiter);
    }

    /// Remove a durable waiter and its reverse index.
    pub fn close_waiter(&mut self, id: &BoardWaiterId) -> Option<BoardWaiterView> {
        let waiter = self.waiters.remove(id)?;
        if let Some(ids) = self.waiters_by_member.get_mut(&waiter.member_id) {
            ids.remove(id);
            if ids.is_empty() {
                self.waiters_by_member.remove(&waiter.member_id);
            }
        }
        Some(waiter)
    }
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
