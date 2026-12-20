//! Post, read and wait. Each runs under the board's mutex, so sequence numbers are gapless and the
//! high-water check in [BoardHandle::wait] cannot miss an event posted between a read and a wait.

use std::sync::atomic::Ordering;

use goat2_contracts::{
    BOARD_BROADCAST_MAX_MEMBERS, BOARD_DEFAULT_CHANNEL, BOARD_READ_COMPACT_MAX_BYTES,
    BOARD_READ_MAX_LIMIT, BOARD_WAIT_MAX_TIMEOUT_MS, BoardEvent, BoardEventId, BoardEventKind,
    BoardMemberId, BoardMembership, BoardPostInput, BoardPostResult, BoardPrincipal,
    BoardReadInput, BoardReadResult, BoardWaitInput, BoardWaitResult, BoardWaitScope,
    BoardWaiterId, BoardWaiterView, ThreadId,
};
use sha2::{Digest, Sha256};

use crate::deadlock::WaitGraph;
use crate::delivery::DeliveryIntent;
use crate::error::{BoardError, BoardResult};
use crate::loop_guard::{HopCheck, ReplyParent};
use crate::principal::AuthenticatedPrincipal;
use crate::trust::provenance_for;
use crate::validate::{AttachmentAdmission, channel_name, validate_post};
use crate::wake::matches_waiter;

use super::handle::BoardHandle;
use super::records::RecordBody;
use super::{PostOutcome, StatsCounters};

/// Default park time of a board.wait without a timeout.
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5 * 60 * 1000;

/// The caller as this board sees it.
pub(super) struct Caller {
    pub author: BoardPrincipal,
    pub member: Option<BoardMembership>,
    pub is_owner: bool,
}

impl Caller {
    /// First sequence the caller may see.
    pub fn visible_from(&self) -> u64 {
        self.member
            .as_ref()
            .map(|member| member.joined_at_seq.max(1))
            .unwrap_or(1)
    }

    pub fn thread_key(&self) -> Option<&ThreadId> {
        self.member.as_ref().map(|member| &member.thread_key)
    }

    pub fn member_id(&self) -> Option<&BoardMemberId> {
        self.member.as_ref().map(|member| &member.member_id)
    }
}

pub(super) fn payload_hash(input: &BoardPostInput) -> BoardResult<String> {
    let mut value = serde_json::to_value(input).map_err(|e| BoardError::Io(e.to_string()))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("clientRequestId");
    }
    let bytes =
        super::snapshot::canonical_bytes(&value).map_err(|e| BoardError::Io(e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

impl BoardHandle {
    pub(super) fn resolve(&self, principal: &AuthenticatedPrincipal) -> BoardResult<Caller> {
        match principal {
            AuthenticatedPrincipal::Person => Ok(Caller {
                author: BoardPrincipal::Person,
                member: None,
                is_owner: false,
            }),
            AuthenticatedPrincipal::System => Ok(Caller {
                author: BoardPrincipal::System,
                member: None,
                is_owner: false,
            }),
            AuthenticatedPrincipal::Thread {
                thread_key,
                partition,
            } => {
                let member_id = self
                    .state
                    .thread_members
                    .get(thread_key)
                    .ok_or(BoardError::NotMember)?;
                let member = self
                    .state
                    .members
                    .get(member_id)
                    .filter(|member| member.active)
                    .ok_or(BoardError::NotMember)?;
                if member.trust_partition != *partition {
                    return Err(BoardError::Forbidden(
                        "the caller's trust partition does not match its membership".into(),
                    ));
                }
                Ok(Caller {
                    author: BoardPrincipal::Member {
                        member_id: member.member_id.clone(),
                    },
                    is_owner: Some(&member.member_id) == self.owner_member.as_ref(),
                    member: Some(member.clone()),
                })
            }
        }
    }

    fn check_cursor(
        &self,
        epoch: Option<&goat2_contracts::BoardEpoch>,
        after: u64,
    ) -> BoardResult<()> {
        if let Some(epoch) = epoch
            && *epoch != self.header.epoch
        {
            return Err(BoardError::EpochMismatch {
                current_epoch: self.header.epoch.clone(),
                high_water: self.state.high_water,
            });
        }
        let retained = self.header.retained_from_seq;
        if after.saturating_add(1) < retained {
            return Err(BoardError::CursorExpired {
                retained_from_seq: retained,
                high_water: self.state.high_water,
            });
        }
        if after > self.state.high_water {
            return Err(BoardError::CursorAhead {
                high_water: self.state.high_water,
            });
        }
        Ok(())
    }

    fn resolve_post(
        &self,
        raw: &BoardPostInput,
        admission: &dyn AttachmentAdmission,
    ) -> BoardResult<BoardPostInput> {
        let mut input = raw.clone();
        input.to.clear();
        let mut channel = raw
            .channel
            .as_deref()
            .map(channel_name)
            .transpose()?
            .filter(|s| s != BOARD_DEFAULT_CHANNEL);
        for target in &raw.to {
            let name = target.as_str();
            if name.starts_with('#') || name.starts_with("@#") {
                let slug = channel_name(name)?;
                if slug == BOARD_DEFAULT_CHANNEL {
                    return Err(BoardError::InvalidInput(
                        "use broadcast: true instead of #main".into(),
                    ));
                }
                if channel.as_ref().is_some_and(|ch| ch != &slug) {
                    return Err(BoardError::InvalidInput("conflicting channels".into()));
                }
                channel = Some(slug);
            } else {
                let id = self.recipient(name)?;
                if !input.to.contains(&id) {
                    input.to.push(id);
                }
                if input.to.len() > BOARD_BROADCAST_MAX_MEMBERS {
                    return Err(BoardError::InvalidInput("too many recipients".into()));
                }
            }
        }
        input.channel = channel;
        validate_post(&input, admission)?;
        Ok(input)
    }

    pub(super) fn post(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardPostInput,
        admission: &dyn AttachmentAdmission,
        now_ms: u64,
        created_at: String,
        stats: &StatsCounters,
    ) -> BoardResult<PostOutcome> {
        self.ensure_writable()?;
        let caller = self.resolve(principal)?;
        if caller.author == BoardPrincipal::System {
            return Err(BoardError::Forbidden(
                "the host writes system events itself".into(),
            ));
        }
        let principal_key = principal.idempotency_key();
        let hash = payload_hash(input)?;
        let key = (principal_key.clone(), input.client_request_id.clone());
        if let Some(entry) = self.idempotency.get(&key).cloned()
            && now_ms.saturating_sub(entry.at_ms) < crate::limits::IDEMPOTENCY_WINDOW_MS
        {
            if entry.payload_hash != hash {
                return Err(BoardError::IdempotencyConflict {
                    event_id: entry.event_id,
                });
            }
            // The request key survives a leave. Check this membership's history before
            // fetching the event or revealing its id in a compaction error.
            if entry.seq < caller.visible_from() {
                return Err(BoardError::HistoryBlocked);
            }
            if entry.seq < self.header.retained_from_seq {
                return Err(BoardError::EventCompacted {
                    event_id: entry.event_id,
                    seq: entry.seq,
                });
            }
            let event = self
                .event_at(entry.seq, stats)?
                .ok_or(BoardError::EventCompacted {
                    event_id: entry.event_id.clone(),
                    seq: entry.seq,
                })?;
            return Ok(PostOutcome {
                result: BoardPostResult {
                    event,
                    replayed: true,
                    unwoken: entry.unwoken,
                },
                deliveries: Vec::new(),
                woken: Vec::new(),
                wake_owner: false,
            });
        }
        let input = self.resolve_post(input, admission)?;
        if input.board_id != self.board_id {
            return Err(BoardError::InvalidInput("board id does not match".into()));
        }
        let parent = match &input.reply_to {
            Some(reply_to) => {
                let seq = self
                    .state
                    .events
                    .get(reply_to)
                    .map(|index| index.seq)
                    .ok_or_else(|| BoardError::InvalidInput("unknown reply target".into()))?;
                if seq < caller.visible_from() {
                    return Err(BoardError::HistoryBlocked);
                }
                Some(
                    self.event_at(seq, stats)?
                        .ok_or(BoardError::HistoryBlocked)?,
                )
            }
            None => None,
        };
        let channel = if let Some(name) = &input.channel {
            Some(
                self.state
                    .channels
                    .get(name)
                    .filter(|ch| !ch.archived)
                    .ok_or_else(|| {
                        BoardError::InvalidInput("unknown or archived channel".into())
                    })?,
            )
        } else {
            None
        };
        if input.broadcast || (channel.is_some() && input.to.is_empty()) {
            let eligible = if let Some(ch) = channel {
                ch.subscribers
                    .iter()
                    .filter(|id| {
                        Some(*id) != caller.member_id()
                            && self.state.active_members.contains(*id)
                            && !self.state.muted_members.contains(*id)
                    })
                    .take(BOARD_BROADCAST_MAX_MEMBERS + 1)
                    .count()
            } else {
                self.state.active_members.len()
                    - self.state.muted_members.len()
                    - usize::from(
                        caller
                            .member_id()
                            .is_some_and(|m| !self.state.muted_members.contains(m)),
                    )
            };
            if input.broadcast {
                self.broadcast
                    .check(&caller.author, caller.is_owner, eligible, now_ms)?;
            } else if eligible > BOARD_BROADCAST_MAX_MEMBERS {
                return Err(BoardError::BroadcastDenied {
                    reason: "too many channel recipients".into(),
                    retry_after_ms: None,
                });
            }
        }
        let event_id = BoardEventId::new(new_id("bev_"));
        let root_event_id = parent
            .as_ref()
            .map(|parent| parent.root_event_id.clone())
            .unwrap_or_else(|| event_id.clone());
        self.loop_guard.prune(now_ms);
        let check = HopCheck {
            author: &caller.author,
            author_is_owner: caller.is_owner,
            to: &input.to,
            root_event_id: &root_event_id,
            reply_to: parent.as_ref().map(|parent| ReplyParent {
                hop: parent.hop,
                kind: &parent.kind,
                author: &parent.author,
            }),
            now_ms,
        };
        let hop = match self.loop_guard.check(&check) {
            Ok(hop) => hop,
            Err(error @ BoardError::RateLimited { .. }) => {
                self.loop_guard.note_rate_trip(&caller.author, now_ms);
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let seq = self.state.high_water + 1;
        let event = BoardEvent {
            board_id: self.board_id.clone(),
            epoch: self.header.epoch.clone(),
            seq,
            event_id,
            author: caller.author.clone(),
            kind: input.kind.clone(),
            text: input.text.clone(),
            to: input.to,
            channel: input.channel,
            outcome_id: input.outcome_id,
            broadcast: input.broadcast,
            reply_to: input.reply_to.clone(),
            root_event_id,
            hop,
            membership_generation: caller
                .member
                .as_ref()
                .map(|member| member.membership_generation)
                .unwrap_or(0),
            urgent: input.urgent,
            attachment_ids: input.attachment_ids.clone(),
            provenance: provenance_for(principal),
            created_at,
            client_request_id: Some(input.client_request_id.clone()),
            system: None,
        };
        let auto_mute = event.kind == BoardEventKind::Done && !caller.is_owner;
        let closed = if auto_mute {
            caller
                .member_id()
                .and_then(|id| self.state.waiters_by_member.get(id))
                .cloned()
                .unwrap_or_default()
        } else {
            Default::default()
        };
        self.commit(RecordBody::Event {
            seq,
            at_ms: now_ms,
            principal_key,
            client_request_id: Some(input.client_request_id.clone()),
            payload_hash: Some(hash),
            auto_mute,
            event: Box::new(event.clone()),
        })?;
        for waiter_id in closed {
            self.commit(RecordBody::WaiterClosed {
                waiter_id,
                reason: "done".into(),
            })?;
        }
        let deliveries = self.deliveries_for(&event, stats);
        let mut woken = self.ready_waiters(&event, now_ms);
        // A parked wait is woken once, by the first post that matches it (the event a restart lists
        // it for): a later post before its wake is confirmed adds no second wake.
        woken.retain(|(waiter, _)| self.woken_waiters.insert(waiter.waiter_id.clone()));
        let wake_owner = match &self.owner_member {
            Some(owner) if !caller.is_owner => self.wakes_owner(&event, owner),
            _ => false,
        };
        Ok(PostOutcome {
            result: BoardPostResult {
                event,
                replayed: false,
                unwoken: self.idempotency[&key].unwoken.clone(),
            },
            deliveries,
            woken,
            wake_owner,
        })
    }

    // Only already queued deliveries reach here. Keep this separate from the emergency
    // fast path used to decide who wakes, especially for board_only owners.
    fn delivery_priority(
        &self,
        index: &crate::state::EventIndex,
        recipient: &BoardMemberId,
    ) -> bool {
        index.fast_path
            || (index.direct_owner_update && Some(recipient) != self.owner_member.as_ref())
    }

    /// The deliveries an event made (its queued recipients, plus the owner when the wake policy wakes
    /// it); a receipt only posted to the board wakes nobody.
    fn deliveries_for(&self, event: &BoardEvent, stats: &StatsCounters) -> Vec<DeliveryIntent> {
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
    fn ready_waiters(&self, event: &BoardEvent, now_ms: u64) -> Vec<(BoardWaiterView, ThreadId)> {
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

    pub(super) fn read(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardReadInput,
        stats: &StatsCounters,
    ) -> BoardResult<BoardReadResult> {
        let caller = self.resolve(principal)?;
        if input.after_seq.is_some() && input.epoch.is_none() {
            return Err(BoardError::InvalidInput(
                "afterSeq needs the epoch it belongs to".into(),
            ));
        }
        if (input.after_seq.is_some() && input.tail.is_some())
            || (!input.seqs.is_empty() && (input.tail.is_some() || input.after_seq.is_some()))
        {
            return Err(BoardError::InvalidInput(
                "choose only one of afterSeq, tail and seqs".into(),
            ));
        }
        if input.seqs.len() > BOARD_READ_MAX_LIMIT as usize
            || input
                .seqs
                .iter()
                .any(|seq| *seq > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
        {
            return Err(BoardError::InvalidInput("invalid sequence list".into()));
        }
        let high_water = self.state.high_water;
        self.check_cursor(input.epoch.as_ref(), input.after_seq.unwrap_or(high_water))?;
        let limit = input
            .tail
            .or(input.limit)
            .unwrap_or(BOARD_READ_MAX_LIMIT)
            .clamp(1, BOARD_READ_MAX_LIMIT) as usize;
        let floor = caller.visible_from().max(self.header.retained_from_seq);
        let query = input
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);
        let channel = input
            .channel
            .as_deref()
            .filter(|ch| *ch != "*")
            .map(channel_name)
            .transpose()?;
        let keep = |event: &BoardEvent| {
            channel
                .as_deref()
                .is_none_or(|ch| ch == event.channel.as_deref().unwrap_or(BOARD_DEFAULT_CHANNEL))
                && query
                    .as_ref()
                    .is_none_or(|q| event.text.to_lowercase().contains(q))
        };
        let mut result = BoardReadResult {
            board_id: self.board_id.clone(),
            epoch: self.header.epoch.clone(),
            events: Vec::new(),
            high_water,
            retained_from_seq: self.header.retained_from_seq,
            next_after_seq: high_water,
            more: false,
            unavailable_seqs: Vec::new(),
            resolved_receipts: Vec::new(),
        };
        if !input.seqs.is_empty() {
            let mut seqs = input.seqs.clone();
            seqs.sort_unstable();
            seqs.dedup();
            for seq in seqs {
                if (floor..=high_water).contains(&seq)
                    && let Some(event) = self.event_at(seq, stats)?.filter(keep)
                {
                    result.events.push(event);
                } else {
                    result.unavailable_seqs.push(seq);
                }
            }
            result.next_after_seq = result.events.last().map_or(0, |e| e.seq);
        } else if let Some(after) = input.after_seq {
            result.events =
                self.events_between((after + 1).max(floor), high_water, limit, stats, keep)?;
            if result.events.len() == limit
                && let Some(last) = result.events.last()
            {
                result.next_after_seq = last.seq;
                result.more = last.seq < high_water;
            }
        } else {
            // Search backwards in bounded pages so a selective tail never holds the whole journal.
            let mut end = high_water;
            while end >= floor && result.events.len() < limit {
                let width = if channel.is_none() && query.is_none() {
                    limit
                } else {
                    BOARD_READ_MAX_LIMIT as usize
                };
                let start = end.saturating_sub(width as u64 - 1).max(floor);
                let page = self.events_between(start, end, width, stats, keep)?;
                result
                    .events
                    .extend(page.into_iter().rev().take(limit - result.events.len()));
                end = start - 1;
            }
            result.events.reverse();
        }
        if input.compact {
            compact_read(&mut result)?;
        } else if caller.author == BoardPrincipal::Person {
            result.resolved_receipts = (result.events.iter())
                .flat_map(|event| self.state.resolved_receipts(&event.event_id))
                .collect();
        }
        if let (Some(id), Some(last)) = (caller.member_id(), result.events.last()) {
            self.mark_read(id, last.seq);
        }
        Ok(result)
    }

    pub(super) fn wait(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardWaitInput,
        graph: &std::sync::Mutex<WaitGraph>,
        now_ms: u64,
        stats: &StatsCounters,
    ) -> BoardResult<BoardWaitResult> {
        if self.state.tombstoned {
            return Ok(BoardWaitResult::Cancelled {
                reason: "tombstoned".into(),
            });
        }
        let caller = self.resolve(principal)?;
        let (Some(member), Some(thread_key)) =
            (caller.member.clone(), caller.thread_key().cloned())
        else {
            return Err(BoardError::Forbidden(
                "only a member thread can wait".into(),
            ));
        };
        self.check_cursor(Some(&input.epoch), input.after_seq)?;
        let mut filter = input.filter.clone();
        filter.scope = Some(if self.state.muted_members.contains(&member.member_id) {
            BoardWaitScope::Authority
        } else if filter.mentions_only == Some(true) || filter.addressed_to_me {
            BoardWaitScope::Mentions
        } else if filter.mentions_only == Some(false) {
            BoardWaitScope::All
        } else {
            filter.scope.unwrap_or(BoardWaitScope::Doorbell)
        });
        filter.channels = match filter.channel.as_deref() {
            Some("*") => vec!["*".into()],
            Some(raw) => vec![channel_name(raw)?],
            None if !filter.channels.is_empty() => {
                let mut channels = std::collections::BTreeSet::new();
                for raw in &filter.channels {
                    let name = if raw == "*" {
                        raw.clone()
                    } else {
                        channel_name(raw)?
                    };
                    channels.insert(name);
                    if channels.len() > goat2_contracts::BOARD_MAX_CHANNELS + 1 {
                        return Err(BoardError::InvalidInput("too many wait channels".into()));
                    }
                }
                channels.into_iter().collect()
            }
            None => self.member_channels(&member),
        };
        let probe = BoardWaiterView {
            waiter_id: BoardWaiterId::new(new_id("bwt_")),
            member_id: member.member_id.clone(),
            after_seq: input.after_seq,
            filter,
            membership_generation: member.membership_generation,
            expires_at_ms: now_ms.saturating_add(
                input
                    .timeout_ms
                    .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
                    .min(BOARD_WAIT_MAX_TIMEOUT_MS),
            ),
            until_answer_to: input.until_answer_to.clone(),
        };
        let from = (input.after_seq + 1)
            .max(caller.visible_from())
            .max(self.header.retained_from_seq);
        let ready = self.events_between(
            from,
            self.state.high_water,
            BOARD_READ_MAX_LIMIT as usize,
            stats,
            |event| matches_waiter(&probe, event, &member.member_id, self.owner_member.as_ref()),
        )?;
        if let Some(last) = ready.last() {
            self.mark_read(&member.member_id, last.seq);
            return Ok(BoardWaitResult::Ready {
                events: ready,
                high_water: self.state.high_water,
            });
        }
        self.ensure_writable()?;
        // One parked waiter per member: a new wait replaces the member's earlier ones.
        let superseded: Vec<BoardWaiterId> = self
            .state
            .waiters_by_member
            .get(&member.member_id)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default();
        let mut had_sync = false;
        for waiter_id in superseded {
            had_sync |= self.sync_waiters.contains_key(&waiter_id);
            self.commit(RecordBody::WaiterClosed {
                waiter_id: waiter_id.clone(),
                reason: "superseded".into(),
            })?;
        }
        // A thread's synchronous edges all sit on one board (nested waits are refused), so they were here.
        if had_sync && let Ok(mut graph) = graph.lock() {
            graph.remove_on_board(&thread_key, &self.board_id);
        }
        let mut added_edges = false;
        if let Some(ask_id) = &input.until_answer_to {
            let targets = self.ask_targets(ask_id, &caller, stats)?;
            graph
                .lock()
                .map_err(|_| BoardError::Io("wait graph lock poisoned".into()))?
                .try_add(&thread_key, &targets, ask_id, &self.board_id)?;
            added_edges = true;
        }
        if let Err(error) = self.commit(RecordBody::WaiterParked {
            waiter: probe.clone(),
        }) {
            if added_edges && let Ok(mut graph) = graph.lock() {
                graph.remove_on_board(&thread_key, &self.board_id);
            }
            return Err(error);
        }
        if added_edges {
            self.sync_waiters
                .insert(probe.waiter_id.clone(), thread_key);
        }
        Ok(BoardWaitResult::Parked { waiter: probe })
    }

    /// Rebuild only live blocking edges. A departed target or compacted ask can no
    /// longer block another thread, but the waiter still gets its answer or timeout.
    pub(super) fn restore_wait_edges(
        &mut self,
        graph: &mut WaitGraph,
        now_ms: u64,
        stats: &StatsCounters,
    ) -> BoardResult<()> {
        if self.state.tombstoned {
            return Ok(());
        }
        for waiter in self.state.waiters.values() {
            if waiter.expires_at_ms <= now_ms {
                continue;
            }
            let Some(ask) = &waiter.until_answer_to else {
                continue;
            };
            let Some(member) = self.state.members.get(&waiter.member_id) else {
                continue;
            };
            let thread = &member.thread_key;
            let principal = AuthenticatedPrincipal::thread(thread.clone(), member.trust_partition);
            let caller = self.resolve(&principal)?;
            let targets = match self.ask_targets(ask, &caller, stats) {
                Ok(targets) => targets,
                Err(BoardError::InvalidInput(_) | BoardError::HistoryBlocked) => continue,
                Err(error) => return Err(error),
            };
            graph.restore(thread, &targets, ask, &self.board_id);
            self.sync_waiters
                .insert(waiter.waiter_id.clone(), thread.clone());
        }
        Ok(())
    }

    /// The threads an ask waits on: its original recipients, or the
    /// owner when it named nobody.
    fn ask_targets(
        &self,
        ask_id: &BoardEventId,
        caller: &Caller,
        stats: &StatsCounters,
    ) -> BoardResult<Vec<ThreadId>> {
        let index = self
            .state
            .events
            .get(ask_id)
            .ok_or_else(|| BoardError::InvalidInput("unknown ask".into()))?;
        let seq = index.seq;
        if seq < caller.visible_from() {
            return Err(BoardError::HistoryBlocked);
        }
        let ask = self
            .event_at(seq, stats)?
            .ok_or(BoardError::HistoryBlocked)?;
        if ask.kind != BoardEventKind::Ask {
            return Err(BoardError::InvalidInput(
                "untilAnswerTo must name an ask".into(),
            ));
        }
        let members: Vec<&BoardMemberId> =
            if ask.broadcast || (ask.to.is_empty() && ask.channel.is_some()) {
                // Including later joins can invent a crossed wait on recovery.
                index.receipts.keys().collect()
            } else if ask.to.is_empty() {
                self.owner_member.iter().collect()
            } else {
                ask.to.iter().collect()
            };
        let own = caller.thread_key();
        let targets: Vec<ThreadId> = members
            .into_iter()
            .filter_map(|member| self.state.members.get(member))
            .filter(|member| {
                member.active
                    && !self.state.muted_members.contains(&member.member_id)
                    && Some(&member.thread_key) != own
            })
            .map(|member| member.thread_key.clone())
            .collect();
        if targets.is_empty() {
            return Err(BoardError::InvalidInput(
                "nobody else can answer this ask".into(),
            ));
        }
        Ok(targets)
    }

    /// Close waiters past their deadline.
    pub(super) fn expire_waiters(&mut self, now_ms: u64) -> BoardResult<Vec<BoardWaiterView>> {
        let expired: Vec<BoardWaiterView> = self
            .state
            .waiters
            .values()
            .filter(|waiter| waiter.expires_at_ms <= now_ms)
            .cloned()
            .collect();
        if self.read_only.is_some() {
            return Ok(Vec::new());
        }
        for waiter in &expired {
            self.commit(RecordBody::WaiterClosed {
                waiter_id: waiter.waiter_id.clone(),
                reason: "expired".into(),
            })?;
        }
        Ok(expired)
    }
}

fn encoded_len(value: &impl serde::Serialize) -> BoardResult<usize> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|e| BoardError::Io(e.to_string()))
}

/// Count the JSON envelope and escaped text, including the continuation cursor.
fn compact_read(result: &mut BoardReadResult) -> BoardResult<()> {
    let events = std::mem::take(&mut result.events);
    let mut used = encoded_len(result)? + usize::from(result.more);
    let total = events.len();
    for mut event in events {
        used += usize::from(!result.events.is_empty());
        let room = BOARD_READ_COMPACT_MAX_BYTES.saturating_sub(used);
        let mut size = encoded_len(&event)?;
        if size > room {
            let original = std::mem::take(&mut event.text);
            let base = encoded_len(&event)?;
            let mut low = 0;
            let mut high = original.len().min(room);
            while low < high {
                let mid = (low + high).div_ceil(2);
                let n = original.floor_char_boundary(mid);
                let clipped = format!("{}… [clipped {} bytes]", &original[..n], original.len() - n);
                if base + encoded_len(&clipped)? - 2 <= room {
                    event.text = clipped;
                    low = mid;
                } else {
                    high = mid - 1;
                }
            }
            if event.text.is_empty() {
                if result.events.is_empty() {
                    return Err(BoardError::PayloadTooLarge {
                        actual: used + size,
                        max: BOARD_READ_COMPACT_MAX_BYTES,
                    });
                }
                break;
            }
            size = encoded_len(&event)?;
        }
        used += size;
        result.events.push(event);
    }
    if result.events.len() < total
        && let Some(last) = result.events.last()
    {
        result.more = true;
        result.next_after_seq = last.seq;
    }
    Ok(())
}
