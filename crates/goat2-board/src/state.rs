//! Incremental indexes over a board's committed records.

use crate::store::records::ChannelDelta;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use goat2_contracts::{
    BoardChannel, BoardDeliveryReceipt, BoardDeliveryState, BoardEvent, BoardEventId,
    BoardEventKind, BoardMemberId, BoardMembership, BoardMembershipOrigin, BoardPrincipal,
    BoardSystemChange, BoardWaiterId, BoardWaiterView, ThreadId,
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
    /// Delivery priority only. Never escalates an event to the owner or overrides a mute.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_owner_update: bool,
    pub receipts: HashMap<BoardMemberId, BoardDeliveryReceipt>,
    /// The person resolved this event (shown to clients as the owner membership's resolved receipt).
    /// Never part of [Self::receipts]: deliveries, pending work and wait graphs ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_resolved: Option<BoardDeliveryReceipt>,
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
    #[serde(default)]
    pub channels: BTreeMap<String, BoardChannel>,
    #[serde(default)]
    pub channels_revision: u64,
    #[serde(default)]
    pub aliases: HashMap<String, BoardMemberId>,
    #[serde(default)]
    pub muted_members: HashSet<BoardMemberId>,
    #[serde(default)]
    pub done_members: HashSet<BoardMemberId>,
    #[serde(default)]
    pub last_post_seq_by_member: HashMap<BoardMemberId, u64>,
    #[serde(default)]
    pub read_cursors: HashMap<BoardMemberId, u64>,
    #[serde(default)]
    pub released_aliases: HashMap<String, u64>,
}

impl BoardState {
    pub(crate) fn apply_channel(&mut self, delta: &ChannelDelta, at_ms: u64) {
        match delta {
            ChannelDelta::Create { channel } => {
                self.channels.insert(channel.name.clone(), channel.clone());
            }
            ChannelDelta::Archive { name } => {
                if let Some(ch) = self.channels.get_mut(name) {
                    ch.archived = true;
                    for id in &ch.subscribers {
                        if let Some(m) = self.members.get_mut(id) {
                            m.channels.retain(|s| s != name);
                        }
                    }
                }
            }
            ChannelDelta::Subscribe { name, member_id } => {
                if let (Some(ch), Some(m)) =
                    (self.channels.get_mut(name), self.members.get_mut(member_id))
                {
                    ch.subscribers.push(member_id.clone());
                    m.channels.push(name.clone());
                    m.channels.sort();
                }
            }
            ChannelDelta::Unsubscribe { name, member_id } => {
                if let (Some(ch), Some(m)) =
                    (self.channels.get_mut(name), self.members.get_mut(member_id))
                {
                    ch.subscribers.retain(|id| id != member_id);
                    m.channels.retain(|s| s != name);
                }
            }
            ChannelDelta::SetAlias { member_id, alias } => {
                if let Some(m) = self.members.get_mut(member_id) {
                    if let Some(old) = std::mem::replace(&mut m.alias, alias.clone()) {
                        self.aliases.remove(&old);
                        self.released_aliases.insert(old, at_ms);
                    }
                    if let Some(alias) = alias {
                        self.released_aliases.remove(alias);
                        self.aliases.insert(alias.clone(), member_id.clone());
                    }
                }
            }
            ChannelDelta::SetMuted { member_id, muted } => {
                if *muted {
                    self.muted_members.insert(member_id.clone());
                } else {
                    self.revive(member_id);
                }
            }
            ChannelDelta::SetHostName {
                member_id,
                host_name,
            } => {
                if let Some(m) = self.members.get_mut(member_id) {
                    m.host_name.clone_from(host_name);
                }
            }
        }
        self.channels_revision += 1;
    }

    pub(crate) fn revive(&mut self, member: &BoardMemberId) {
        self.muted_members.remove(member);
        self.done_members.remove(member);
    }

    /// Backfill `last_post_seq_by_member` from retained `recent_events` (max seq per member author)
    /// so boards persisted before `last_post_seq_by_member` existed load with accurate post watermarks.
    /// Returns true if any entry was inserted or advanced.
    pub fn backfill_last_post_seq_from_recent(&mut self) -> bool {
        let mut changed = false;
        for event in &self.recent_events {
            if let BoardPrincipal::Member { member_id } = &event.author {
                match self.last_post_seq_by_member.entry(member_id.clone()) {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(event.seq);
                        changed = true;
                    }
                    std::collections::hash_map::Entry::Occupied(mut o) => {
                        if event.seq > *o.get() {
                            *o.get_mut() = event.seq;
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    /// Apply a committed event and its membership change.
    pub fn apply_event(&mut self, event: BoardEvent) {
        self.high_water = event.seq;
        if let BoardPrincipal::Member { member_id } = &event.author {
            let entry = self
                .last_post_seq_by_member
                .entry(member_id.clone())
                .or_insert(0);
            *entry = (*entry).max(event.seq);
        }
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
                        self.muted_members.remove(member_id);
                        self.done_members.remove(member_id);
                        member.channels.clear();
                        let mut changed = false;
                        for ch in self.channels.values_mut() {
                            let before = ch.subscribers.len();
                            ch.subscribers.retain(|id| id != member_id);
                            changed |= before != ch.subscribers.len();
                        }
                        if let Some(alias) = member.alias.take() {
                            self.aliases.remove(&alias);
                            let released = chrono::DateTime::parse_from_rfc3339(&event.created_at)
                                .map(|at| at.timestamp_millis() as u64)
                                .unwrap_or(u64::MAX);
                            self.released_aliases.insert(alias, released);
                            changed = true;
                        }
                        if changed {
                            self.channels_revision += 1;
                        }
                        self.active_members.remove(member_id);
                        if self.thread_members.get(&member.thread_key) == Some(member_id) {
                            self.thread_members.remove(&member.thread_key);
                        }
                    }
                }
                BoardSystemChange::Tombstoned => self.tombstoned = true,
            }
        }
        // Freeze the authenticated sender at commit time. The outbox and recovery can run
        // long after the event text has left the recent cache.
        let direct_owner_update = !event.broadcast
            && !event.to.is_empty()
            && matches!(
                event.kind,
                BoardEventKind::Instruction | BoardEventKind::Answer
            )
            && matches!(&event.author, BoardPrincipal::Member { member_id }
                if self.members.get(member_id).is_some_and(|m| m.origin == BoardMembershipOrigin::Owner));
        self.events
            .entry(event.event_id.clone())
            .or_insert_with(|| EventIndex {
                seq: event.seq,
                urgent: event.urgent,
                fast_path: crate::wake::fast_path(&event),
                direct_owner_update,
                receipts: HashMap::new(),
                person_resolved: None,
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

    /// Record the person's resolution of an event; the first one stands.
    pub fn apply_person_resolution(&mut self, receipt: BoardDeliveryReceipt) {
        if let Some(event) = self.events.get_mut(&receipt.event_id)
            && event.person_resolved.is_none()
        {
            event.person_resolved = Some(receipt);
        }
    }

    /// The resolved receipts of one event: its members' and the person's.
    pub fn resolved_receipts(&self, event_id: &BoardEventId) -> Vec<BoardDeliveryReceipt> {
        let Some(event) = self.events.get(event_id) else {
            return Vec::new();
        };
        let mut out: Vec<BoardDeliveryReceipt> = (event.receipts.values())
            .filter(|receipt| receipt.state == BoardDeliveryState::Resolved)
            .chain(event.person_resolved.iter())
            .cloned()
            .collect();
        out.sort_by(|a, b| a.member_id.cmp(&b.member_id));
        out.dedup_by(|a, b| a.member_id == b.member_id);
        out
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
