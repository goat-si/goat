//! Read, wait, deadlock-edge recovery and waiter expiry for [BoardHandle].

use goat2_contracts::{
    BOARD_DEFAULT_CHANNEL, BOARD_READ_COMPACT_MAX_BYTES, BOARD_READ_MAX_LIMIT,
    BOARD_WAIT_MAX_TIMEOUT_MS, BoardEvent, BoardEventId, BoardEventKind, BoardMemberId,
    BoardPrincipal, BoardReadInput, BoardReadResult, BoardWaitInput, BoardWaitResult,
    BoardWaitScope, BoardWaiterId, BoardWaiterView, ThreadId,
};

use crate::deadlock::WaitGraph;
use crate::error::{BoardError, BoardResult};
use crate::principal::AuthenticatedPrincipal;
use crate::validate::channel_name;
use crate::wake::matches_waiter;

use super::StatsCounters;
use super::handle::BoardHandle;
use super::ops::{Caller, DEFAULT_WAIT_TIMEOUT_MS, new_id};
use super::records::RecordBody;

impl BoardHandle {
    pub(super) fn read(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardReadInput,
        stats: &StatsCounters,
    ) -> BoardResult<BoardReadResult> {
        let caller = self.resolve(principal)?;
        let mut result = self.read_unbatched(&caller, input, stats)?;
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

    /// Shell-budgeted mailbox read returning explicit overflow metadata and continuation hint
    /// within the 24,000 UTF-8 byte ceiling, leaving overflow events unread.
    pub(super) fn read_mail_batch(
        &mut self,
        principal: &AuthenticatedPrincipal,
        input: &BoardReadInput,
        stats: &StatsCounters,
    ) -> BoardResult<crate::mail_batch::BoardMailBatchResult> {
        let caller = self.resolve(principal)?;
        let mut raw_input = input.clone();
        raw_input.compact = false;
        let result = self.read_unbatched(&caller, &raw_input, stats)?;
        let after = raw_input
            .after_seq
            .unwrap_or_else(|| result.events.first().map_or(0, |e| e.seq.saturating_sub(1)));
        let mut batch = crate::mail_batch::pack_mail_batch(
            result,
            caller.member_id(),
            after,
            crate::mail_batch::MAIL_BATCH_MAX_UTF8_BYTES,
        )?;
        // Attach receipts only for delivered events (never leaking receipts of unread overflow
        // events), keeping total serialized size within the 24,000 UTF-8 byte budget.
        if caller.author == BoardPrincipal::Person {
            let hint_bytes = batch.continuation_hint.as_deref().map_or(0, str::len);
            let mut receipts = Vec::new();
            for event in &batch.read.events {
                for receipt in self.state.resolved_receipts(&event.event_id) {
                    receipts.push(receipt);
                    batch.read.resolved_receipts.clone_from(&receipts);
                    let next_bytes = encoded_len(&batch.read)? + hint_bytes;
                    if next_bytes > crate::mail_batch::MAIL_BATCH_MAX_UTF8_BYTES {
                        receipts.pop();
                        batch.read.resolved_receipts.clone_from(&receipts);
                        break;
                    }
                    batch.delivered_utf8_bytes = next_bytes;
                }
            }
        }
        if let Some(id) = caller.member_id()
            && batch.contiguous_read_seq > after
        {
            self.mark_read(id, batch.contiguous_read_seq);
        }
        Ok(batch)
    }

    fn read_unbatched(
        &mut self,
        caller: &Caller,
        input: &BoardReadInput,
        stats: &StatsCounters,
    ) -> BoardResult<BoardReadResult> {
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
