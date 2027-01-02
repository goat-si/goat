//! Shell-budgeted board/mailbox read batching (24,000 UTF-8 bytes max per single read).
//!
//! Prioritizes urgent and wake events before routine mail, enforces a strict 24,000 UTF-8 byte
//! ceiling (including JSON framing, escapes, and the continuation hint), and computes a strict
//! contiguous read cursor so any overflow events remain unread with a deterministic continuation
//! hint.

use std::collections::HashSet;

use goat2_contracts::{BoardEvent, BoardEventKind, BoardMemberId, BoardReadResult};

use crate::error::{BoardError, BoardResult};

/// Hard shell-budgeted UTF-8 byte ceiling for a single board/mailbox read.
pub const MAIL_BATCH_MAX_UTF8_BYTES: usize = 24_000;

/// Result of packing a board read into the shell UTF-8 byte budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardMailBatchResult {
    pub read: BoardReadResult,
    /// Total UTF-8 bytes of the serialized `read` payload plus any continuation hint.
    pub delivered_utf8_bytes: usize,
    /// Number of visible candidate events deferred due to the byte budget (left unread).
    pub overflow_count: usize,
    /// Sequence numbers of omitted overflow events (ascending).
    pub overflow_seqs: Vec<u64>,
    /// Highest contiguous `seq` with zero omitted events at or below it; safe for `mark_read`.
    pub contiguous_read_seq: u64,
    /// Sequence numbers of urgent/wake events prioritized into this batch.
    pub prioritized_urgent_seqs: Vec<u64>,
    /// Privacy-safe continuation hint when `overflow_count > 0` (never quotes omitted text).
    pub continuation_hint: Option<String>,
}

/// Returns `true` when `event` carries urgent or wake priority for `caller`.
pub fn is_urgent_or_wake(event: &BoardEvent, caller: Option<&BoardMemberId>) -> bool {
    if event.urgent
        || matches!(
            event.kind,
            BoardEventKind::Emergency | BoardEventKind::Blocked
        )
        || event.text.starts_with(crate::wake::BOARD_WAKE_TEXT_PREFIX)
    {
        return true;
    }
    caller.is_some_and(|member_id| {
        event.to.contains(member_id)
            && matches!(
                event.kind,
                BoardEventKind::Ask | BoardEventKind::Instruction | BoardEventKind::Done
            )
    })
}

fn encoded_len(value: &impl serde::Serialize) -> BoardResult<usize> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|e| BoardError::Io(e.to_string()))
}

fn format_continuation_hint(overflow_count: usize, next_after_seq: u64, budget: usize) -> String {
    format!(
        "{overflow_count} unread board event(s) left unread ({budget}-byte shell budget); call board.read with afterSeq={next_after_seq} to continue."
    )
}

fn clip_event_to_room(mut event: BoardEvent, room: usize) -> BoardResult<Option<BoardEvent>> {
    let original = std::mem::take(&mut event.text);
    let base = encoded_len(&event)?;
    if base > room {
        return Ok(None);
    }
    let mut low = 0usize;
    let mut high = original.len().min(room);
    let mut best = String::new();
    while low < high {
        let mid = (low + high).div_ceil(2);
        let boundary = original.floor_char_boundary(mid);
        let omitted = original.len().saturating_sub(boundary);
        let clipped = format!("{}… [clipped {} bytes]", &original[..boundary], omitted);
        let candidate_size = base + encoded_len(&clipped)?.saturating_sub(2);
        if candidate_size <= room {
            best = clipped;
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if best.is_empty() {
        return Ok(None);
    }
    event.text = best;
    Ok(Some(event))
}

/// Packs `result.events` into at most `budget_bytes` UTF-8 bytes (default
/// [MAIL_BATCH_MAX_UTF8_BYTES]), prioritizing urgent/wake events while preserving contiguous
/// unread cursor semantics for overflow events.
pub fn pack_mail_batch(
    mut result: BoardReadResult,
    caller: Option<&BoardMemberId>,
    after_seq: u64,
    budget_bytes: usize,
) -> BoardResult<BoardMailBatchResult> {
    let candidates = std::mem::take(&mut result.events);
    if candidates.is_empty() {
        let delivered_utf8_bytes = encoded_len(&result)?;
        return Ok(BoardMailBatchResult {
            contiguous_read_seq: after_seq,
            read: result,
            delivered_utf8_bytes,
            overflow_count: 0,
            overflow_seqs: Vec::new(),
            prioritized_urgent_seqs: Vec::new(),
            continuation_hint: None,
        });
    }

    let all_seqs: Vec<u64> = candidates.iter().map(|e| e.seq).collect();
    let prioritized_all: Vec<u64> = candidates
        .iter()
        .filter(|e| is_urgent_or_wake(e, caller))
        .map(|e| e.seq)
        .collect();

    // Fast path: full candidate batch fits untouched within the UTF-8 byte budget.
    result.events = candidates;
    let full_bytes = encoded_len(&result)?;
    if full_bytes <= budget_bytes {
        let contiguous = result.events.last().map_or(after_seq, |e| e.seq);
        return Ok(BoardMailBatchResult {
            read: result,
            delivered_utf8_bytes: full_bytes,
            overflow_count: 0,
            overflow_seqs: Vec::new(),
            contiguous_read_seq: contiguous,
            prioritized_urgent_seqs: prioritized_all,
            continuation_hint: None,
        });
    }

    // Overflow path: pre-reserve continuation hint bytes so final total never exceeds budget.
    let had_more = result.more;
    let candidates = std::mem::take(&mut result.events);
    let max_seq = all_seqs.last().copied().unwrap_or(after_seq);
    let first_seq = all_seqs.first().copied();
    let hint_reserve = format_continuation_hint(candidates.len(), max_seq, budget_bytes).len() + 64;
    result.more = true;
    result.next_after_seq = max_seq;
    let envelope_bytes = encoded_len(&result)?;
    let event_budget = budget_bytes
        .saturating_sub(envelope_bytes)
        .saturating_sub(hint_reserve);

    let (priority_events, routine_events): (Vec<BoardEvent>, Vec<BoardEvent>) = candidates
        .into_iter()
        .partition(|e| is_urgent_or_wake(e, caller));

    // If the head candidate (`first_seq`) is routine and priority events are also present,
    // reserve minimal clipping headroom so an oversized head routine event can always be clipped
    // and delivered, preventing infinite `afterSeq` loops where urgent events starve `first_seq`.
    let head_is_routine =
        first_seq.is_some_and(|first| routine_events.first().is_some_and(|e| e.seq == first));
    const MIN_HEAD_ROUTINE_RESERVE: usize = 2_048;
    let priority_budget = if head_is_routine && !priority_events.is_empty() {
        event_budget.saturating_sub(MIN_HEAD_ROUTINE_RESERVE.min(event_budget / 4))
    } else {
        event_budget
    };

    let mut chosen: Vec<BoardEvent> = Vec::new();
    let mut prioritized_urgent_seqs: Vec<u64> = Vec::new();
    let mut used_events_bytes = 0usize;

    for event in priority_events {
        let sep = usize::from(!chosen.is_empty());
        let size = encoded_len(&event)?;
        if used_events_bytes + sep + size <= priority_budget {
            used_events_bytes += sep + size;
            prioritized_urgent_seqs.push(event.seq);
            chosen.push(event);
        } else if chosen.is_empty() {
            let room = priority_budget;
            if let Some(clipped) = clip_event_to_room(event, room)? {
                let clipped_size = encoded_len(&clipped)?;
                used_events_bytes += clipped_size;
                prioritized_urgent_seqs.push(clipped.seq);
                chosen.push(clipped);
            }
        }
    }

    for event in routine_events {
        let sep = usize::from(!chosen.is_empty());
        let size = encoded_len(&event)?;
        if used_events_bytes + sep + size <= event_budget {
            used_events_bytes += sep + size;
            chosen.push(event);
        } else if chosen.is_empty() || Some(event.seq) == first_seq {
            let room = event_budget.saturating_sub(used_events_bytes + sep);
            if let Some(clipped) = clip_event_to_room(event, room)? {
                chosen.push(clipped);
            }
            break;
        } else {
            break;
        }
    }

    chosen.sort_by_key(|e| e.seq);
    let delivered_seqs: HashSet<u64> = chosen.iter().map(|e| e.seq).collect();
    let overflow_seqs: Vec<u64> = all_seqs
        .iter()
        .copied()
        .filter(|seq| !delivered_seqs.contains(seq))
        .collect();

    // Advance the contiguous read cursor ONLY while every candidate in ascending order was
    // delivered; stop before the first overflow event so skipped routine events stay unread.
    let mut contiguous_read_seq = after_seq;
    for seq in &all_seqs {
        if delivered_seqs.contains(seq) {
            contiguous_read_seq = *seq;
        } else {
            break;
        }
    }

    result.events = chosen;
    result.more = had_more || !overflow_seqs.is_empty();
    result.next_after_seq = contiguous_read_seq;
    let continuation_hint = (!overflow_seqs.is_empty())
        .then(|| format_continuation_hint(overflow_seqs.len(), contiguous_read_seq, budget_bytes));
    let delivered_utf8_bytes =
        encoded_len(&result)? + continuation_hint.as_deref().map_or(0, str::len);

    Ok(BoardMailBatchResult {
        read: result,
        delivered_utf8_bytes,
        overflow_count: overflow_seqs.len(),
        overflow_seqs,
        contiguous_read_seq,
        prioritized_urgent_seqs,
        continuation_hint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{BoardEpoch, BoardEventId, BoardId, BoardPrincipal, BoardProvenance};

    fn make_event(seq: u64, kind: BoardEventKind, urgent: bool, text: String) -> BoardEvent {
        BoardEvent {
            board_id: BoardId::new("brd_thr_1"),
            epoch: BoardEpoch::new("ep_1"),
            seq,
            event_id: BoardEventId::new(format!("bev_{seq}")),
            author: BoardPrincipal::Member {
                member_id: BoardMemberId::new("bmb_sender"),
            },
            kind,
            text,
            to: Vec::new(),
            channel: None,
            outcome_id: None,
            broadcast: false,
            reply_to: None,
            root_event_id: BoardEventId::new(format!("bev_{seq}")),
            hop: 0,
            membership_generation: 1,
            urgent,
            attachment_ids: Vec::new(),
            provenance: BoardProvenance::Trusted,
            created_at: "2027-01-01T00:00:00Z".into(),
            client_request_id: None,
            system: None,
        }
    }

    fn base_read(events: Vec<BoardEvent>) -> BoardReadResult {
        let high_water = events.last().map_or(0, |e| e.seq);
        BoardReadResult {
            board_id: BoardId::new("brd_thr_1"),
            epoch: BoardEpoch::new("ep_1"),
            events,
            high_water,
            retained_from_seq: 1,
            next_after_seq: high_water,
            more: false,
            unavailable_seqs: Vec::new(),
            resolved_receipts: Vec::new(),
        }
    }

    #[test]
    fn budget_24000_prioritizes_urgent_leaves_overflow_unread_with_continuation_hint() {
        let big_routine = "한글 로그 데이터 ".repeat(350);
        let events = vec![
            make_event(1, BoardEventKind::Progress, false, "small-1".into()),
            make_event(2, BoardEventKind::Progress, false, big_routine.clone()),
            make_event(3, BoardEventKind::Progress, false, big_routine.clone()),
            make_event(4, BoardEventKind::Progress, false, big_routine.clone()),
            make_event(5, BoardEventKind::Progress, false, big_routine),
            make_event(6, BoardEventKind::Emergency, true, "URGENT WAKE".into()),
        ];
        let batch = pack_mail_batch(base_read(events), None, 0, MAIL_BATCH_MAX_UTF8_BYTES)
            .expect("pack batch");

        assert!(
            batch.delivered_utf8_bytes <= MAIL_BATCH_MAX_UTF8_BYTES,
            "delivered {} > 24000",
            batch.delivered_utf8_bytes
        );
        // Urgent seq 6 must be delivered even though routine events overflowed.
        assert!(batch.read.events.iter().any(|e| e.seq == 6));
        assert!(batch.prioritized_urgent_seqs.contains(&6));
        assert!(batch.overflow_count > 0);
        assert!(batch.read.more);
        // Contiguous read cursor must stop BEFORE the first overflow event so overflow stays unread.
        let first_overflow = batch.overflow_seqs[0];
        assert!(
            batch.contiguous_read_seq < first_overflow,
            "contiguous_read_seq {} must stay below first overflow {}",
            batch.contiguous_read_seq,
            first_overflow
        );
        assert_eq!(batch.read.next_after_seq, batch.contiguous_read_seq);
        let hint = batch
            .continuation_hint
            .as_deref()
            .expect("continuation hint required on overflow");
        assert!(hint.contains(&format!("afterSeq={}", batch.contiguous_read_seq)));
        assert!(hint.contains(&format!("{} unread", batch.overflow_count)));
    }

    #[test]
    fn single_oversized_multibyte_urgent_event_clips_safely_within_24000_bytes() {
        let huge = "🚀한국어".repeat(4_000);
        let mut read = base_read(vec![make_event(1, BoardEventKind::Ask, true, huge)]);
        read.more = true;
        let batch = pack_mail_batch(read, None, 0, MAIL_BATCH_MAX_UTF8_BYTES)
            .expect("clip oversized urgent event");
        assert!(batch.delivered_utf8_bytes <= MAIL_BATCH_MAX_UTF8_BYTES);
        assert_eq!(batch.read.events.len(), 1);
        assert!(batch.read.events[0].text.contains("[clipped "));
        assert!(batch.read.more, "must preserve underlying read.more flag");
    }

    #[test]
    fn oversized_head_routine_before_urgent_makes_forward_progress_within_budget() {
        let huge_routine = "데이터".repeat(3_500); // > 30 KB UTF-8
        let events = vec![
            make_event(1, BoardEventKind::Progress, false, huge_routine),
            make_event(2, BoardEventKind::Emergency, true, "URGENT_NOW".into()),
        ];
        let batch = pack_mail_batch(base_read(events), None, 0, MAIL_BATCH_MAX_UTF8_BYTES)
            .expect("must not starve seq 1");
        assert!(batch.delivered_utf8_bytes <= MAIL_BATCH_MAX_UTF8_BYTES);
        assert_eq!(batch.contiguous_read_seq, 2);
        assert_eq!(batch.read.events.len(), 2);
        assert!(batch.read.events[0].text.contains("[clipped "));
        assert_eq!(batch.read.events[1].text, "URGENT_NOW");
    }

    #[test]
    fn file_store_read_mail_batch_leaves_overflow_unread_in_cursor() {
        use crate::store::{BoardStore, FileBoardStore};
        use crate::validate::NoAttachments;
        use crate::{AuthenticatedPrincipal, BoardEffectiveWakePolicy, FixedClock};
        use goat2_contracts::{
            BoardMembersInput, BoardPostInput, BoardReadInput, BoardTrustPartition, ThreadId,
        };
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let store = FileBoardStore::open(
            dir.path().to_path_buf(),
            Arc::new(FixedClock::new(1_765_000_000_000)),
        )
        .unwrap();
        let owner = ThreadId::new("thr_owner");
        store
            .create_board(
                &owner,
                BoardTrustPartition::Personal,
                BoardEffectiveWakePolicy::Always,
            )
            .unwrap();
        let board = BoardId::for_owner(&owner);
        let rm = store
            .add_child(
                &board,
                &ThreadId::new("thr_reader"),
                BoardTrustPartition::Personal,
            )
            .unwrap();
        store
            .add_child(
                &board,
                &ThreadId::new("thr_sender"),
                BoardTrustPartition::Personal,
            )
            .unwrap();
        let reader = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_reader"));
        let sender = AuthenticatedPrincipal::personal_thread(ThreadId::new("thr_sender"));
        let payload = "한글로그".repeat(450);
        let post = |kind, text: String, req: String, urgent| BoardPostInput {
            board_id: board.clone(),
            kind,
            text,
            to: Vec::new(),
            broadcast: false,
            reply_to: None,
            client_request_id: req,
            urgent,
            channel: None,
            outcome_id: None,
            attachment_ids: Vec::new(),
        };
        for i in 1..=6 {
            let p = post(
                BoardEventKind::Progress,
                format!("seq-{i} {payload}"),
                format!("p-{i}"),
                false,
            );
            store.post(&sender, &p, &NoAttachments).unwrap();
        }
        let u = store
            .post(
                &sender,
                &post(
                    BoardEventKind::Emergency,
                    "URGENT_SIGNAL".into(),
                    "u-7".into(),
                    true,
                ),
                &NoAttachments,
            )
            .unwrap()
            .result
            .event;
        let batch = store
            .read_mail_batch(
                &reader,
                &BoardReadInput {
                    board_id: board.clone(),
                    after_seq: Some(0),
                    epoch: Some(u.epoch),
                    limit: None,
                    channel: None,
                    query: None,
                    tail: None,
                    seqs: Vec::new(),
                    compact: false,
                },
            )
            .unwrap();
        assert!(batch.delivered_utf8_bytes <= MAIL_BATCH_MAX_UTF8_BYTES);
        assert!(batch.read.events.iter().any(|e| e.seq == u.seq));
        assert!(batch.overflow_count > 0 && batch.continuation_hint.is_some() && batch.read.more);
        let roster = store
            .members(
                &AuthenticatedPrincipal::Person,
                &BoardMembersInput {
                    board_id: board,
                    include_inactive: false,
                },
            )
            .unwrap()
            .roster;
        let cursor = roster
            .into_iter()
            .find(|e| e.member_id == rm.member_id)
            .unwrap()
            .last_read_seq;
        assert!(cursor < batch.overflow_seqs[0]);
        assert_eq!(cursor, batch.contiguous_read_seq);
    }
}
