//! Over-budget replay latest-first windowing (`replayGap`) and bounded `history_backfill` slicing.

use super::*;

pub(super) const BACKFILL_MAX_LIMIT: u32 = 500;
const BACKFILL_MIN_BYTES: usize = 256;

/// Fresh replay tail window policy derived from `ClientFrame::SubscribeThread`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TailBudget {
    pub(super) compact: bool,
    pub(super) max_turns: usize,
    pub(super) max_bytes: usize,
    /// `subscribe_thread.foldSettledTurns`: a fresh or reset replay folds the settled turns before
    /// the latest ([fold_settled_turns]). A cursor resume never folds.
    pub(super) fold_settled: bool,
    /// `subscribe_thread.allowReplayGap`: over-budget cursor resume delivers latest window + `replayGap`.
    pub(super) allow_replay_gap: bool,
}

impl Default for TailBudget {
    fn default() -> Self {
        Self {
            compact: false,
            max_turns: FRESH_TURNS,
            max_bytes: FRESH_MAX_BYTES,
            fold_settled: false,
            allow_replay_gap: false,
        }
    }
}

impl TailBudget {
    pub(super) fn from_subscribe(
        compact_window: Option<bool>,
        max_turns: Option<u32>,
        max_bytes: Option<u32>,
    ) -> Self {
        let compact = compact_window == Some(true);
        let default_turns = if compact {
            COMPACT_FRESH_TURNS
        } else {
            FRESH_TURNS
        };
        let default_bytes = if compact {
            COMPACT_FRESH_MAX_BYTES
        } else {
            FRESH_MAX_BYTES
        };
        Self {
            compact,
            max_turns: max_turns
                .map(|v| (v as usize).clamp(1, MAX_REQUESTED_TURNS))
                .unwrap_or(default_turns),
            max_bytes: max_bytes
                .map(|v| (v as usize).clamp(MIN_REQUESTED_BYTES, limits::REPLAY_MAX_BYTES))
                .unwrap_or(default_bytes),
            fold_settled: false,
            allow_replay_gap: false,
        }
    }

    /// Turns settled-turn folding and gap-preserving cursor resume on when requested (`Some(true)`).
    pub(super) fn with_replay_flags(
        self,
        fold_settled_turns: Option<bool>,
        allow_replay_gap: Option<bool>,
    ) -> Self {
        Self {
            fold_settled: fold_settled_turns == Some(true),
            allow_replay_gap: allow_replay_gap == Some(true),
            ..self
        }
    }

    #[cfg(test)]
    pub(super) fn with_fold_settled(self, fold_settled_turns: Option<bool>) -> Self {
        self.with_replay_flags(fold_settled_turns, None)
    }
}

/// Result of a bounded backward latest-window scan for an over-budget cursor resume.
pub(super) struct LatestWindowScan {
    /// Delivered lines, oldest first (ascending `seq`), strictly bounded unless a single newest
    /// line exceeds `max_bytes` (always admits at least one line so cursors never deadlock).
    pub(super) lines: Vec<(LogLine, usize)>,
    /// Omitted sequence range `(after_seq + 1)..=(first_delivered - 1)`, present iff at least one
    /// sequence position was omitted between `after_seq` and `lines[0].seq`.
    pub(super) replay_gap: Option<goat2_contracts::ReplayGap>,
    /// True if any scanned line in the delivered window was `BranchSwitched`.
    pub(super) saw_branch_switch: bool,
}

/// Builds an O(1) `ReplayGap` descriptor when `lines` starts strictly after `floor_seq`.
/// Returns `None` when `lines` is empty, `floor_seq == 0`, or `lines[0].seq <= floor_seq`
/// (including single-oversized-line resumes where nothing was omitted).
pub(super) fn gap_before_window(
    epoch: &Epoch,
    floor_seq: u64,
    lines: &[(LogLine, usize)],
) -> Option<goat2_contracts::ReplayGap> {
    let first_seq = lines.first().map(|(line, _)| line.seq)?;
    if floor_seq < 1 || first_seq <= floor_seq {
        return None;
    }
    let to_seq = first_seq.saturating_sub(1);
    let omitted_count = to_seq.saturating_sub(floor_seq).saturating_add(1);
    Some(goat2_contracts::ReplayGap {
        from_seq: floor_seq,
        to_seq,
        omitted_count,
        cursor: ThreadCursor {
            epoch: epoch.clone(),
            seq: to_seq,
        },
    })
}

/// Scans backwards from `last` down to `after_seq + 1` in bounded pages, returning the newest
/// contiguous suffix that fits within `max_events` and `max_bytes` (always admitting at least the
/// single newest line when any exists after `after_seq`).
pub(super) fn scan_latest_after_bounded(
    store: &dyn ThreadStore,
    id: &ThreadId,
    epoch: &Epoch,
    after_seq: u64,
    last: u64,
    max_events: usize,
    max_bytes: usize,
) -> Result<LatestWindowScan, StoreError> {
    if last <= after_seq {
        return Ok(LatestWindowScan {
            lines: Vec::new(),
            replay_gap: None,
            saw_branch_switch: false,
        });
    }
    let page_size = max_events.clamp(1, 256);
    let mut before = last.saturating_add(1);
    let mut rev_lines: Vec<(LogLine, usize)> = Vec::new();
    let mut total_bytes = 0usize;
    let mut saw_branch_switch = false;
    let mut stopped = false;

    loop {
        let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
        for (line, line_bytes) in lines.into_iter().rev() {
            if line.seq > last {
                continue;
            }
            if line.seq <= after_seq {
                stopped = true;
                break;
            }
            if !rev_lines.is_empty()
                && (rev_lines.len() >= max_events
                    || total_bytes.saturating_add(line_bytes) > max_bytes)
            {
                stopped = true;
                break;
            }
            if matches!(line.event, goat2_contracts::LogEvent::BranchSwitched(_)) {
                saw_branch_switch = true;
            }
            total_bytes = total_bytes.saturating_add(line_bytes);
            rev_lines.push((line, line_bytes));
        }
        if stopped {
            break;
        }
        match first {
            Some(first) if more && first < before && first > after_seq.saturating_add(1) => {
                before = first;
            }
            _ => break,
        }
    }

    rev_lines.reverse();
    let replay_gap = gap_before_window(epoch, after_seq.saturating_add(1), &rev_lines);
    Ok(LatestWindowScan {
        lines: rev_lines,
        replay_gap,
        saw_branch_switch,
    })
}

/// Executes a gap-preserving latest-first cursor resume when missed events exceed the wire/byte
/// budget. Returns `Ok(None)` if a `BranchSwitched` event was encountered in the scanned window
/// (caller falls back to a branched `TooFarBehind` reset).
pub(super) fn resume_latest_with_gap(
    store: &dyn ThreadStore,
    id: &ThreadId,
    epoch: &Epoch,
    after_seq: u64,
    last: u64,
    card_fold: Option<&(goat2_contracts::ThreadCard, goat2_contracts::Fold)>,
    budget: TailBudget,
) -> Result<Option<Replay>, StoreError> {
    let scan = scan_latest_after_bounded(
        store,
        id,
        epoch,
        after_seq,
        last,
        limits::REPLAY_MAX_EVENTS,
        budget.max_bytes,
    )?;
    if scan.saw_branch_switch {
        return Ok(None);
    }
    let upto = scan.lines.last().map_or(last, |(l, _)| l.seq.max(last));
    let has_base_line = scan.lines.iter().any(|(line, _)| {
        matches!(
            line.event,
            goat2_contracts::LogEvent::Checkpoint(_) | goat2_contracts::LogEvent::ThreadCreated(_)
        )
    });
    let (snapshot_card, snapshot_fold, native) = if !has_base_line {
        if let Some((card, fold)) = card_fold {
            let native = NativeAgents {
                agents: fold.native_agents.clone(),
                truncated: fold.native_agents_truncated,
                from: fold.native_agents_from,
            };
            (
                Some(Box::new(card.clone())),
                Some(Box::new(fold.clone())),
                native,
            )
        } else {
            let native = match native_agents_from_tail(id, epoch, &scan.lines, upto) {
                Some(native) => native,
                None => native_agents_at_seq(store, id, epoch, upto)?,
            };
            (None, None, native)
        }
    } else {
        let native = match native_agents_from_tail(id, epoch, &scan.lines, upto) {
            Some(native) => native,
            None => native_agents_at_seq(store, id, epoch, upto)?,
        };
        (None, None, native)
    };
    Ok(Some(Replay {
        epoch: epoch.clone(),
        lines: scan.lines,
        last,
        reset: None,
        native,
        snapshot_card,
        snapshot_fold,
        folded: Vec::new(),
        sparse_branch: false,
        replay_gap: scan.replay_gap,
    }))
}

/// Trims an ascending line window from the front so its total raw byte size does not exceed
/// `max_bytes`, always keeping at least the newest single line when non-empty.
pub(super) fn trim_to_latest_budget(
    mut lines: Vec<(LogLine, usize)>,
    max_bytes: usize,
) -> Vec<(LogLine, usize)> {
    let total: usize = lines.iter().map(|(_, b)| *b).sum();
    if total <= max_bytes || lines.len() <= 1 {
        return lines;
    }
    let mut kept_bytes = 0usize;
    let mut keep_from = lines.len();
    for (idx, (_, line_bytes)) in lines.iter().enumerate().rev() {
        if keep_from < lines.len() && kept_bytes.saturating_add(*line_bytes) > max_bytes {
            break;
        }
        kept_bytes = kept_bytes.saturating_add(*line_bytes);
        keep_from = idx;
    }
    lines.split_off(keep_from)
}

/// Serves a bounded `history_backfill` slice strictly within `[from_seq, before_seq)`, newest-first
/// under `limit` and `max_bytes`, returned oldest-first (ascending `seq`). Always admits at least
/// one line if any exists in range so backfill makes forward progress even for oversized lines.
///
/// Lines leave sanitized as in [local_page]. The byte budget counts each line at its stored size, or
/// at its delivered size when the sanitizer made it longer, so a slice stays within `max_bytes` both
/// as read and as sent.
pub(super) fn local_history_backfill(
    store: &dyn ThreadStore,
    id: &ThreadId,
    from_seq: u64,
    before_seq: u64,
    limit: u32,
    max_bytes: Option<u32>,
) -> Result<(Vec<LogLine>, bool, Option<u64>), String> {
    if from_seq < 1 || before_seq <= from_seq {
        return Err("fromSeq must be >= 1 and < beforeSeq".to_owned());
    }
    if limit == 0 || limit > BACKFILL_MAX_LIMIT {
        return Err(format!("limit must be between 1 and {BACKFILL_MAX_LIMIT}"));
    }
    let limit = limit as usize;
    let effective_max_bytes = max_bytes
        .map(|b| (b as usize).clamp(BACKFILL_MIN_BYTES, limits::REPLAY_MAX_BYTES))
        .unwrap_or(limits::REPLAY_MAX_BYTES);
    let page_size = limit.saturating_add(1).clamp(2, 256);

    let mut cursor = before_seq;
    let mut rev_lines: Vec<LogLine> = Vec::new();
    let mut total_bytes = 0usize;
    let mut more_in_range = false;
    let mut reached_floor = false;

    loop {
        let (lines, more, first) = store
            .read_page_sized(id, cursor, page_size)
            .map_err(|e| e.to_string())?;
        for (mut line, stored_bytes) in lines.into_iter().rev() {
            if line.seq >= before_seq {
                continue;
            }
            if line.seq < from_seq {
                reached_floor = true;
                break;
            }
            if rev_lines.len() >= limit {
                more_in_range = true;
                break;
            }
            let line_bytes = if goat2_host_kit::genui_sanitize::sanitize_log_line(&mut line) {
                let sent = serde_json::to_vec(&line).map_err(|e| e.to_string())?;
                stored_bytes.max(sent.len() + 1)
            } else {
                stored_bytes
            };
            if !rev_lines.is_empty() && total_bytes.saturating_add(line_bytes) > effective_max_bytes
            {
                more_in_range = true;
                break;
            }
            total_bytes = total_bytes.saturating_add(line_bytes);
            rev_lines.push(line);
        }
        if more_in_range || reached_floor {
            break;
        }
        match first {
            Some(first) if more && first < cursor && first > from_seq => {
                cursor = first;
            }
            _ => break,
        }
    }

    rev_lines.reverse();
    let next_before_seq = if more_in_range {
        rev_lines.first().map(|l| l.seq).filter(|s| *s > from_seq)
    } else {
        None
    };
    let has_more = next_before_seq.is_some();
    Ok((rev_lines, has_more, next_before_seq))
}
