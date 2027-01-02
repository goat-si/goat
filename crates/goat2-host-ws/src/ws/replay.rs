//! Thread replay: the local page, native agents, the fresh tail scan and the replay itself.

use super::*;

pub(super) struct Replay {
    pub(super) epoch: Epoch,
    /// Replayed lines, oldest first, carrying each line's raw JSONL byte size.
    pub(super) lines: Vec<(LogLine, usize)>,
    pub(super) last: u64,
    pub(super) reset: Option<ResetReason>,
    pub(super) native: NativeAgents,
    /// Card & fold as of `last`, populated when a compact fresh replay truncated before any
    /// `Checkpoint` or `ThreadCreated` line so the client keeps full metadata, active run state,
    /// and older pending requests.
    pub(super) snapshot_card: Option<Box<goat2_contracts::ThreadCard>>,
    pub(super) snapshot_fold: Option<Box<goat2_contracts::Fold>>,
    /// Settled turns a fresh replay folded ([TailBudget::fold_settled]); empty otherwise.
    pub(super) folded: Vec<goat2_contracts::FoldedTurnDigest>,
    /// True when a branched fresh replay exceeded `budget.max_bytes` and returned a sparse view.
    /// Live `branch.switched` events reset sparse subscribers so every client gets the new branch.
    pub(super) sparse_branch: bool,
    /// Structured gap descriptor when an over-budget replay delivered the latest window first.
    pub(super) replay_gap: Option<goat2_contracts::ReplayGap>,
}

pub(super) fn local_page(
    store: &dyn ThreadStore,
    id: &ThreadId,
    before: u64,
    limit: u32,
    max_bytes: Option<u32>,
    include_inherited: Option<bool>,
    inherited_cursor: Option<goat2_contracts::InheritedHistoryCursor>,
) -> Result<
    (
        Vec<LogLine>,
        bool,
        Option<goat2_contracts::InheritedHistory>,
    ),
    String,
> {
    let page_bytes = max_bytes.map(page_budget::page_bytes);
    let (lines, mut more) = if inherited_cursor.is_some() {
        (vec![], false)
    } else if let Some(page_bytes) = page_bytes {
        page_budget::own_lines(store, id, before, limit, page_bytes)?
    } else {
        // Skip all-unknown pages transparently so desktop `read_page` (without `maxBytes`)
        // never returns `lines: [], hasMore: true` and stalls clients on `childStuck`.
        let mut cursor = before;
        let (mut lines, mut more) = loop {
            let (page_lines, page_more, first) = store
                .read_page_cursor(id, cursor, limit as usize)
                .map_err(|e| e.to_string())?;
            if !page_lines.is_empty() || !page_more {
                break (page_lines, page_more);
            }
            match first {
                Some(first) if first < cursor => cursor = first,
                _ => break (page_lines, false),
            }
        };
        goat2_host_kit::genui_sanitize::sanitize_log_lines(&mut lines);
        more = more && lines.first().is_none_or(|l| l.seq > 1);
        (lines, more)
    };
    let mut inherited = if include_inherited == Some(true) {
        let used = serde_json::to_vec(&lines).map_err(|e| e.to_string())?.len();
        let budget = page_bytes
            .unwrap_or(limits::REPLAY_MAX_BYTES)
            .saturating_sub(used + 2048);
        let fork = store.card(id).is_some_and(|c| c.forked_from.is_some());
        if fork && (more || (!lines.is_empty() && budget < 4096)) {
            more = true;
            Some(crate::core::fork::history::pending_history())
        } else {
            let single_line_budget = if lines.is_empty() {
                limits::HOST_FRAME_MAX_BYTES.saturating_sub(used + 2048)
            } else {
                budget
            };
            let budget = if page_bytes.is_some() && lines.is_empty() {
                page_budget::inherited_budget(
                    store,
                    id,
                    inherited_cursor.as_ref(),
                    budget,
                    single_line_budget,
                )
            } else {
                budget
            };
            match crate::core::fork::history::inherited_page(
                store,
                id,
                inherited_cursor.as_ref(),
                budget,
                single_line_budget,
                limit as usize,
            ) {
                Err("inherited history line exceeds frame limit") if !lines.is_empty() => {
                    more = true;
                    Some(crate::core::fork::history::pending_history())
                }
                Ok(Some(history))
                    if !lines.is_empty()
                        && (page_bytes.is_some() || budget < 256 * 1024)
                        && page_budget::is_incomplete(&history) =>
                {
                    more = true;
                    Some(crate::core::fork::history::pending_history())
                }
                Ok(history) => history,
                Err(e) => return Err(e.to_owned()),
            }
        }
    } else {
        None
    };
    if let Some(ref mut history) = inherited {
        goat2_host_kit::genui_sanitize::sanitize_inherited_history(history);
    }
    Ok((lines, more, inherited))
}

/// Maximum fork ancestry depth scanned by [local_find_in_thread].
const FIND_MAX_FORK_DEPTH: usize = 16;

/// Result of [local_find_in_thread].
pub(super) struct LocalFindResult {
    pub(super) matches: Vec<goat2_contracts::ThreadFindMatchCoord>,
    pub(super) total: u32,
    pub(super) truncated: bool,
    pub(super) incomplete: bool,
    pub(super) scanned_through_seq: u64,
}

/// Scans a thread's persisted log (and, when `include_inherited == Some(true)`, its fork ancestry
/// bounded by each fork cursor) for `find_in_thread` (`Cmd+F`), respecting `cancelled` and a 256 KiB
/// serialized coordinate byte budget.
pub(super) fn local_find_in_thread(
    store: &dyn ThreadStore,
    id: &ThreadId,
    query: &str,
    include_inherited: Option<bool>,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<LocalFindResult, String> {
    let mut ancestors: Vec<(ThreadId, u64)> = Vec::new();
    let mut incomplete = false;
    if include_inherited == Some(true) {
        let mut seen = std::collections::HashSet::new();
        seen.insert(id.clone());
        let mut current = id.clone();
        while let Some(card) = store.card(&current) {
            let Some(fork) = card.forked_from else {
                break;
            };
            if ancestors.len() >= FIND_MAX_FORK_DEPTH || !seen.insert(fork.thread_id.clone()) {
                incomplete = true;
                break;
            }
            let Some(parent_card) = store.card(&fork.thread_id) else {
                incomplete = true;
                break;
            };
            if fork.epoch.as_ref() != Some(&parent_card.epoch) {
                incomplete = true;
                break;
            }
            ancestors.push((fork.thread_id.clone(), fork.seq));
            current = fork.thread_id;
        }
        ancestors.reverse();
    }

    let max_bytes = goat2_thread_store::FIND_MATCHES_MAX_BYTES;
    let mut matches: Vec<goat2_contracts::ThreadFindMatchCoord> = Vec::new();
    let mut bytes_used = 0usize;
    let mut total = 0u32;
    let mut truncated = false;

    for (ancestor_id, fork_seq) in ancestors {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let remaining = if truncated {
            0
        } else {
            max_bytes.saturating_sub(bytes_used)
        };
        match store.find_in_thread(
            &ancestor_id,
            query,
            Some(fork_seq),
            Some(&ancestor_id),
            remaining,
            cancelled,
        ) {
            Ok(scan) => {
                total = total.saturating_add(scan.total);
                if scan.truncated {
                    truncated = true;
                }
                for coord in scan.matches {
                    bytes_used = bytes_used
                        .saturating_add(serde_json::to_vec(&coord).map_or(0, |v| v.len() + 1));
                    matches.push(coord);
                }
            }
            Err(_) => {
                incomplete = true;
            }
        }
    }

    let remaining = if truncated {
        0
    } else {
        max_bytes.saturating_sub(bytes_used)
    };
    let own = store
        .find_in_thread(id, query, None, None, remaining, cancelled)
        .map_err(|e| e.to_string())?;
    total = total.saturating_add(own.total);
    if own.truncated {
        truncated = true;
    }
    matches.extend(own.matches);

    Ok(LocalFindResult {
        matches,
        total,
        truncated,
        incomplete,
        scanned_through_seq: own.scanned_through_seq,
    })
}

/// A thread's native agent history (lane A's fold, lane C C5-8) as of a replay's last line:
/// what `thread_caught_up` carries.
#[derive(Default)]
pub(super) struct NativeAgents {
    pub(super) agents: Vec<goat2_contracts::NativeAgentSummary>,
    pub(super) truncated: u32,
    pub(super) from: Option<u64>,
    /// The same fold's newest finished turn.
    pub(super) last_settled: Option<goat2_contracts::RunId>,
}

impl NativeAgents {
    pub(super) fn of(fold: &goat2_contracts::Fold) -> Self {
        Self {
            agents: fold.native_agents.clone(),
            truncated: fold.native_agents_truncated,
            from: fold.native_agents_from,
            last_settled: fold.last_settled_turn_id.clone(),
        }
    }
}

/// The native agents of the fold the snapshot stands for: the fold of the thread's latest
/// checkpoint (or of its first line) with every later line up to `upto` applied, so the
/// history matches the replay's cursor, never a newer state. `from_checkpoint` starts at that
/// checkpoint line (or at seq 1). A tail that starts with neither gives no history (from is
/// absent: the UI reads it as partial); only a log cut outside the store can start that way.
pub(super) fn native_agents_at(
    id: &ThreadId,
    epoch: &Epoch,
    from_checkpoint: &[LogLine],
    upto: u64,
) -> NativeAgents {
    let mut lines = from_checkpoint.iter().filter(|line| line.seq <= upto);
    let Some(first) = lines.next() else {
        return NativeAgents::default();
    };
    let (mut card, mut fold) = match &first.event {
        goat2_contracts::LogEvent::Checkpoint(checkpoint) => {
            (checkpoint.card.clone(), checkpoint.fold.clone())
        }
        goat2_contracts::LogEvent::ThreadCreated(created) => {
            goat2_thread_store::fold::initial(id, created, epoch, first.seq, &first.at)
        }
        _ => return NativeAgents::default(),
    };
    for line in lines {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    NativeAgents::of(&fold)
}

/// Fold native agent history directly from an already-loaded replayed tail, starting at its newest
/// `Checkpoint` at or before `upto` (or `ThreadCreated` at index 0). Returns `None` when the tail
/// contains neither, so the caller can fall back to [native_agents_at_seq].
pub(super) fn native_agents_from_tail(
    id: &ThreadId,
    epoch: &Epoch,
    lines: &[(LogLine, usize)],
    upto: u64,
) -> Option<NativeAgents> {
    let start = lines
        .iter()
        .rposition(|(line, _)| {
            line.seq <= upto && matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_))
        })
        .or_else(|| {
            lines
                .first()
                .filter(|(line, _)| {
                    line.seq <= upto
                        && matches!(line.event, goat2_contracts::LogEvent::ThreadCreated(_))
                })
                .map(|_| 0)
        })?;
    let mut iter = lines[start..]
        .iter()
        .map(|(line, _)| line)
        .filter(|line| line.seq <= upto);
    let first = iter.next()?;
    let (mut card, mut fold) = match &first.event {
        goat2_contracts::LogEvent::Checkpoint(checkpoint) => {
            (checkpoint.card.clone(), checkpoint.fold.clone())
        }
        goat2_contracts::LogEvent::ThreadCreated(created) => {
            goat2_thread_store::fold::initial(id, created, epoch, first.seq, &first.at)
        }
        _ => return None,
    };
    for line in iter {
        goat2_thread_store::fold::apply(&mut card, &mut fold, line);
    }
    Some(NativeAgents::of(&fold))
}

/// Find the latest `Checkpoint` at or before `upto` (or the start of the log) in one backward scan
/// and fold native agent history up to `upto`. Never reads past `upto`, so a run finishing
/// concurrently cannot move the checkpoint past the replay cursor.
pub(super) fn native_agents_at_seq(
    store: &dyn ThreadStore,
    id: &ThreadId,
    epoch: &Epoch,
    upto: u64,
) -> Result<NativeAgents, StoreError> {
    const NATIVE_PAGE: usize = 512;
    if upto == 0 {
        return Ok(NativeAgents::default());
    }
    let mut before = upto.saturating_add(1);
    let mut rev_lines: Vec<LogLine> = Vec::new();
    loop {
        let (lines, more, first) = store.read_page_cursor(id, before, NATIVE_PAGE)?;
        for line in lines.into_iter().rev() {
            if line.seq > upto {
                continue;
            }
            let is_checkpoint = matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_));
            rev_lines.push(line);
            if is_checkpoint {
                rev_lines.reverse();
                return Ok(native_agents_at(id, epoch, &rev_lines, upto));
            }
        }
        match first {
            Some(first) if more && first < before => before = first,
            _ => break,
        }
    }
    rev_lines.reverse();
    Ok(native_agents_at(id, epoch, &rev_lines, upto))
}

/// The rule that picks a fresh replay's start, sent on every `thread_caught_up` so a client drops
/// lines it kept under another rule (owner 2026-12-01, G28: cached threads opened blank). Bump it
/// whenever the start rule changes. 1: the latest turns ([scan_fresh_tail]); 3: branch-aware fresh
/// tail so switching back to an older sibling never omits active-branch ancestors; 4: a folded fresh
/// tail charges its byte budget only for the lines it sends, so it may start at an older turn; 5:
/// bot-chat fresh tail skips counting hidden internal-only runs toward `max_turns` and folds a
/// settled hidden latest bot turn so recent visible bot conversation stays in the initial window.
pub(super) const REPLAY_RULE: u32 = 5;

/// How far back [scan_fresh_tail] reads for the latest turn, in log seqs (unknown event types count
/// too): a latest turn longer than this (items, inputs and requests, not text deltas) opens at its
/// run-end checkpoint as before in desktop mode. Far above a cursor replay's bound
/// ([limits::REPLAY_MAX_EVENTS]), since a fresh replay already sends a running turn whole.
pub(super) const TURN_SCAN_MAX_LINES: u64 = 8192;
/// Turns a fresh replay opens with, and the encoded size the turns before the latest may add
/// (v1 apps/server/src/orchestration-v2/threadHistoryPaging.ts:16-21 @ 916b5ccc1b2: 10 user turns,
/// 1 MiB; the latest turn is always whole, as a running one is).
pub(super) const FRESH_TURNS: usize = 10;
pub(super) const FRESH_MAX_BYTES: usize = limits::REPLAY_MAX_BYTES;
/// A folded desktop fresh replay reads at most this many times its byte budget of older lines
/// (kept and left out together), so turns made mostly of tool output cannot make an open read
/// without bound.
pub(super) const FOLD_SCAN_FACTOR: usize = 4;
/// Extended raw-scan multiplier for bot threads that have not yet found a single visible turn,
/// still bounded so giant hidden logs cannot scan without bound.
const BOT_EMPTY_SCAN_FACTOR: usize = 16;
/// Keep bot fresh replays below Web's 1500-line (`MAX_LIVE_THREAD_LINES`) and Mobile's 600-line
/// (`DEFAULT_LINE_WINDOW`) in-memory eviction caps so clients never trim away the visible bot turn
/// just delivered (mirroring `replay_branch.rs`).
const DESKTOP_BOT_MAX_KEPT_LINES: usize = 1_200;
const COMPACT_BOT_MAX_KEPT_LINES: usize = 500;
pub(super) const COMPACT_FRESH_TURNS: usize = limits::COMPACT_REPLAY_MAX_TURNS;
pub(super) const COMPACT_FRESH_MAX_BYTES: usize = limits::COMPACT_REPLAY_MAX_BYTES;
pub(super) const MAX_REQUESTED_TURNS: usize = 50;
pub(super) const MIN_REQUESTED_BYTES: usize = 4096;

pub(super) use super::replay_gap::TailBudget;

/// Single bounded backward scan for a fresh replay (G28 + compact mobile tail).
///
/// Reads backwards from `last` via [ThreadStore::read_page_sized] in one pass with zero extra JSON
/// re-serialization:
/// - In desktop mode (`!budget.compact`), preserves exact G28 semantics: opens with up to
///   `budget.max_turns` turns (default 10), keeping the latest turn whole (up to
///   [TURN_SCAN_MAX_LINES] seqs) and adding older turns while they fit `budget.max_bytes` (1 MiB).
/// - In compact mobile mode (`budget.compact`), enforces BOTH `budget.max_turns` (default 3) AND
///   `budget.max_bytes` (default 128 KiB) across all lines including the latest turn, always
///   admitting at least one line so cursors never deadlock.
pub(super) fn scan_fresh_tail_for(
    store: &dyn ThreadStore,
    id: &ThreadId,
    last: u64,
    budget: TailBudget,
    is_bot: bool,
) -> Result<Vec<(LogLine, usize)>, StoreError> {
    const DESKTOP_PAGE: usize = 256;
    const COMPACT_PAGE: usize = 64;
    if last == 0 {
        return Ok(Vec::new());
    }
    let page_size = if budget.compact {
        COMPACT_PAGE
    } else {
        DESKTOP_PAGE
    };
    let mut before = last.saturating_add(1);
    let mut rev_lines: Vec<(LogLine, usize)> = Vec::new();
    let mut runs = 0usize;
    let mut visible_turns = 0usize;
    let mut current_turn_visible = false;
    // Inputs of the runs met so far whose input.accepted is not met yet.
    let mut waiting: HashSet<goat2_contracts::InputId> = HashSet::new();
    // Length of `rev_lines` at the newest complete-turn checkpoint boundary.
    let mut best_len: Option<usize> = None;

    if budget.compact {
        let mut total_bytes = 0usize;
        let mut stopped_by_budget = false;
        loop {
            let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
            for (line, line_bytes) in lines.into_iter().rev() {
                if line.seq > last {
                    continue;
                }
                if !rev_lines.is_empty()
                    && (total_bytes + line_bytes > budget.max_bytes
                        || (is_bot && rev_lines.len() >= COMPACT_BOT_MAX_KEPT_LINES))
                {
                    stopped_by_budget = true;
                    break;
                }
                if is_bot && super::replay_fold::is_bot_visible_line(&line) {
                    current_turn_visible = true;
                }
                let is_checkpoint = match &line.event {
                    goat2_contracts::LogEvent::RunStarted(started) => {
                        runs += 1;
                        waiting.extend(started.input_ids.iter().cloned());
                        false
                    }
                    goat2_contracts::LogEvent::InputAccepted(accepted) => {
                        waiting.remove(&accepted.input_id);
                        false
                    }
                    goat2_contracts::LogEvent::Checkpoint(_) => true,
                    _ => false,
                };
                total_bytes += line_bytes;
                rev_lines.push((line, line_bytes));
                if is_checkpoint && runs > 0 && waiting.is_empty() {
                    if current_turn_visible {
                        visible_turns += 1;
                        current_turn_visible = false;
                    }
                    best_len = Some(rev_lines.len());
                    let reached_turn_cap = if is_bot {
                        visible_turns >= budget.max_turns
                            || runs >= super::replay_fold::MAX_FOLDED_TURNS
                    } else {
                        runs >= budget.max_turns
                    };
                    if reached_turn_cap {
                        stopped_by_budget = true;
                        break;
                    }
                }
            }
            if stopped_by_budget {
                break;
            }
            match first {
                Some(first) if more && first < before => {
                    if best_len.is_none() && last.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                        stopped_by_budget = true;
                        break;
                    }
                    before = first;
                }
                _ => break,
            }
        }
        if stopped_by_budget && let Some(len) = best_len {
            rev_lines.truncate(len);
        }
        rev_lines.reverse();
        return Ok(rev_lines);
    }

    let mut older_bytes = 0usize;
    let mut latest_checkpoint_len: Option<usize> = None;
    let mut latest_turn_finished = false;
    let mut kept_lines_est = 0usize;
    let mut stopped_by_budget = false;
    let mut hit_scan_limit = false;
    // With folding on, the older turns' tool work is left out of the replay, so it does not use
    // the byte budget ([super::replay_fold::FoldCharge]); `scanned_older` still bounds how far
    // past the budget the scan may read for lines it then leaves out.
    let mut fold_charge: Option<super::replay_fold::FoldCharge> = None;
    let mut scanned_older = 0usize;
    let base_scan_cap = budget.max_bytes.saturating_mul(FOLD_SCAN_FACTOR);
    let bot_empty_scan_cap = budget.max_bytes.saturating_mul(BOT_EMPTY_SCAN_FACTOR);
    loop {
        let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
        for (line, line_bytes) in lines.into_iter().rev() {
            if line.seq > last {
                continue;
            }
            if best_len.is_some() {
                let charged = match fold_charge.as_mut() {
                    Some(charge) => charge.charge(&line, line_bytes),
                    None => line_bytes,
                };
                older_bytes += charged;
                scanned_older += line_bytes;
                if charged > 0 {
                    kept_lines_est += 1;
                }
                let scan_cap = if is_bot && visible_turns == 0 {
                    bot_empty_scan_cap
                } else {
                    base_scan_cap
                };
                if older_bytes > budget.max_bytes
                    || scanned_older > scan_cap
                    || (is_bot && kept_lines_est > DESKTOP_BOT_MAX_KEPT_LINES)
                {
                    stopped_by_budget = true;
                    break;
                }
            }
            if is_bot && super::replay_fold::is_bot_visible_line(&line) {
                current_turn_visible = true;
            }
            let is_checkpoint = match &line.event {
                goat2_contracts::LogEvent::RunStarted(started) => {
                    runs += 1;
                    waiting.extend(started.input_ids.iter().cloned());
                    false
                }
                goat2_contracts::LogEvent::RunFinished(_) => {
                    if best_len.is_none() && latest_checkpoint_len.is_some() {
                        latest_turn_finished = true;
                    }
                    false
                }
                goat2_contracts::LogEvent::InputAccepted(accepted) => {
                    waiting.remove(&accepted.input_id);
                    false
                }
                goat2_contracts::LogEvent::Checkpoint(_) => true,
                _ => false,
            };
            rev_lines.push((line, line_bytes));
            if is_checkpoint {
                if latest_checkpoint_len.is_none() {
                    latest_checkpoint_len = Some(rev_lines.len());
                }
                if runs > 0 && waiting.is_empty() {
                    let turn_was_visible = current_turn_visible;
                    if best_len.is_none() {
                        // The lines from here to the head count against the budget for the
                        // turns before (the latest turn itself is always sent whole, except a
                        // settled hidden bot turn when folding is enabled).
                        older_bytes = 0;
                        fold_charge = budget
                            .fold_settled
                            .then(|| super::replay_fold::FoldCharge::after_checkpoint_for(is_bot));
                        kept_lines_est = if is_bot
                            && budget.fold_settled
                            && latest_turn_finished
                            && !turn_was_visible
                        {
                            rev_lines
                                .iter()
                                .filter(|(l, _)| {
                                    !matches!(
                                        &l.event,
                                        goat2_contracts::LogEvent::ItemCompleted(c)
                                            if super::replay_fold::is_intermediate(&c.item.body)
                                    )
                                })
                                .count()
                        } else {
                            rev_lines.len()
                        };
                    } else if fold_charge.as_ref().is_some_and(|charge| {
                        older_bytes + charge.pending_bytes() > budget.max_bytes
                    }) {
                        // Ending here would send this window's uncharged lines whole (their
                        // turn start is older): over budget, so the previous boundary stands.
                        stopped_by_budget = true;
                        break;
                    }
                    if turn_was_visible {
                        visible_turns += 1;
                    }
                    current_turn_visible = false;
                    best_len = Some(rev_lines.len());
                    let reached_turn_cap = if is_bot {
                        visible_turns >= budget.max_turns
                            || runs >= super::replay_fold::MAX_FOLDED_TURNS
                    } else {
                        runs >= budget.max_turns
                    };
                    if reached_turn_cap {
                        stopped_by_budget = true;
                        break;
                    }
                }
            }
        }
        if stopped_by_budget {
            break;
        }
        match first {
            Some(first) if more && first < before => {
                if best_len.is_none() && last.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                    hit_scan_limit = true;
                    break;
                }
                before = first;
            }
            // The start of the log; the whole log is within budget (or holds the latest turn).
            _ => break,
        }
    }
    // The whole scan goes out: lines older than every turn start still owe their bytes.
    if !stopped_by_budget
        && !hit_scan_limit
        && fold_charge
            .as_ref()
            .is_some_and(|charge| older_bytes + charge.pending_bytes() > budget.max_bytes)
    {
        stopped_by_budget = true;
    }
    if stopped_by_budget {
        if let Some(len) = best_len {
            rev_lines.truncate(len);
        }
    } else if hit_scan_limit {
        if let Some(len) = latest_checkpoint_len {
            rev_lines.truncate(len);
        } else {
            // Continue strictly backwards from `before <= last` so a run finishing concurrently
            // past `last` cannot race this fallback, and without re-reading pages already scanned.
            let mut rest_before = before;
            let mut found_checkpoint = false;
            loop {
                let (page_lines, more, first) =
                    store.read_page_sized(id, rest_before, page_size)?;
                for (line, line_bytes) in page_lines.into_iter().rev() {
                    if line.seq > last {
                        continue;
                    }
                    let is_checkpoint =
                        matches!(line.event, goat2_contracts::LogEvent::Checkpoint(_));
                    rev_lines.push((line, line_bytes));
                    if is_checkpoint {
                        found_checkpoint = true;
                        break;
                    }
                }
                if found_checkpoint {
                    break;
                }
                match first {
                    Some(first) if more && first < rest_before => rest_before = first,
                    _ => break,
                }
            }
        }
    }
    rev_lines.reverse();
    Ok(rev_lines)
}

pub(super) fn replay(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    event_log_id: Option<&str>,
    forced: Option<ResetReason>,
    budget: TailBudget,
) -> Result<Replay, StoreError> {
    // A thread deleted and recreated under the same id between the reads below would mix the
    // old thread's checkpoint with the new one's lines: read again when the epoch moved (once;
    // a second move answers what the second read saw, and the next resume resets on the epoch).
    let first = replay_once(store, id, after.clone(), event_log_id, forced, budget)?;
    if store.thread_epoch(id).as_ref() == Some(&first.epoch) {
        return Ok(first);
    }
    replay_once(store, id, after, event_log_id, forced, budget)
}

pub(super) fn replay_once(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    event_log_id: Option<&str>,
    forced: Option<ResetReason>,
    budget: TailBudget,
) -> Result<Replay, StoreError> {
    // Read `(card, fold)` atomically when available so `epoch`, `last`, and any compact fallback
    // snapshot all describe the exact same log position under a single slot lock.
    let (epoch, last, card_fold) = match store.card_and_fold(id) {
        Some((card, fold)) => (card.epoch.clone(), card.applied_seq, Some((card, fold))),
        None => {
            let epoch = store
                .thread_epoch(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            let last = store
                .last_seq(id)
                .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
            (epoch, last, None)
        }
    };
    let mut reset = forced;
    let start = match after {
        Some(cursor) if reset.is_none() && cursor.epoch != epoch => {
            reset = Some(ResetReason::EpochChanged);
            None
        }
        Some(cursor) if reset.is_none() && cursor.seq > last => {
            reset = Some(ResetReason::InvalidCursor);
            None
        }
        Some(cursor)
            if reset.is_none() && !store.holds_thread_cursor(id, cursor.seq, event_log_id) =>
        {
            reset = Some(ResetReason::EpochChanged);
            None
        }
        Some(cursor) if reset.is_none() => Some(cursor.seq),
        _ => None,
    };
    let mut is_branched = card_fold
        .as_ref()
        .is_some_and(|(_, fold)| fold.branch_state.is_some());
    if let Some(seq) = start {
        // The store's cursor contract (subscribe.rs ResetReason::TooFarBehind): more than the replay
        // bound behind answers a fresh tail and a reset instead. `read_after_bounded_sized` stops
        // immediately on exceeding the bound before reading older pages or sealed segments.
        match store.read_after_bounded_sized(
            id,
            seq,
            limits::REPLAY_MAX_EVENTS,
            budget.max_bytes,
        )? {
            None if budget.allow_replay_gap && !is_branched => {
                if let Some(gap_replay) = super::replay_gap::resume_latest_with_gap(
                    store,
                    id,
                    &epoch,
                    seq,
                    last,
                    card_fold.as_ref(),
                    budget,
                )? {
                    return Ok(gap_replay);
                }
                is_branched = true;
                reset = Some(ResetReason::TooFarBehind);
            }
            None => {
                reset = Some(ResetReason::TooFarBehind);
            }
            Some(lines)
                if lines.iter().any(|(l, _)| {
                    matches!(l.event, goat2_contracts::LogEvent::BranchSwitched(_))
                }) =>
            {
                // A missed branch switch during cursor resume may point at an older branch outside
                // the client's cached tail: rebuild cleanly from the active branch tail instead of
                // replaying the switch as a raw delta.
                is_branched = true;
                reset = Some(ResetReason::TooFarBehind);
            }
            Some(lines) => {
                let upto = lines.last().map_or(last, |(line, _)| line.seq.max(last));
                let native = if upto == last
                    && let Some((_, fold)) = card_fold.as_ref()
                {
                    NativeAgents::of(fold)
                } else {
                    match native_agents_from_tail(id, &epoch, &lines, upto) {
                        Some(native) => native,
                        None => native_agents_at_seq(store, id, &epoch, upto)?,
                    }
                };
                return Ok(Replay {
                    epoch,
                    lines,
                    last,
                    reset,
                    native,
                    snapshot_card: None,
                    snapshot_fold: None,
                    folded: Vec::new(),
                    // Cursor resumes cannot prove the client holds the full un-compacted prefix;
                    // mark branched resumes sparse so subsequent live switches reset cleanly.
                    sparse_branch: is_branched,
                    replay_gap: None,
                });
            }
        }
    }
    let is_bot = card_fold
        .as_ref()
        .is_some_and(|(card, _)| card.kind == goat2_contracts::ThreadKind::Bot);
    let (mut lines, sparse_branch) = if is_branched {
        super::replay_branch::scan_branched_fresh_tail(store, id, last, budget)?
    } else {
        (scan_fresh_tail_for(store, id, last, budget, is_bot)?, false)
    };
    let replay_gap = if !is_branched && !sparse_branch && reset == Some(ResetReason::TooFarBehind) {
        lines = super::replay_gap::trim_to_latest_budget(lines, budget.max_bytes);
        super::replay_gap::gap_before_window(&epoch, 1, &lines)
    } else {
        None
    };
    let upto = lines.last().map_or(last, |(line, _)| line.seq.max(last));
    let has_base_line = lines.iter().any(|(line, _)| {
        matches!(
            line.event,
            goat2_contracts::LogEvent::Checkpoint(_) | goat2_contracts::LogEvent::ThreadCreated(_)
        )
    });
    // A sparse branched tail leaves lines out, runs included: folding it would name an older state.
    let native_at_cursor = || {
        let tail = if sparse_branch {
            None
        } else {
            native_agents_from_tail(id, &epoch, &lines, upto)
        };
        tail.map_or_else(|| native_agents_at_seq(store, id, &epoch, upto), Ok)
    };
    let (snapshot_card, snapshot_fold, native) =
        if (budget.compact || replay_gap.is_some()) && !has_base_line {
            if let Some((card, fold)) = card_fold {
                let native = if upto == last {
                    NativeAgents::of(&fold)
                } else {
                    native_at_cursor()?
                };
                (Some(Box::new(card)), Some(Box::new(fold)), native)
            } else {
                (None, None, native_at_cursor()?)
            }
        } else if upto == last
            && let Some((_, fold)) = card_fold.as_ref()
        {
            (None, None, NativeAgents::of(fold))
        } else {
            (None, None, native_at_cursor()?)
        };
    // Folding runs after the native agents and the base line were read from the whole tail.
    // Disabled on branched threads so active-branch ancestors and branch points stay intact.
    let (lines, folded) = if budget.fold_settled && !is_branched {
        super::replay_fold::fold_settled_turns_for(lines, is_bot)
    } else {
        (lines, Vec::new())
    };
    Ok(Replay {
        epoch,
        lines,
        last,
        reset,
        native,
        snapshot_card,
        snapshot_fold,
        folded,
        sparse_branch,
        replay_gap,
    })
}
// discipline-allow: suppression-reason moved unchanged from ws/mod.rs (PART_HOT W3 slice 4); the arguments are the feed inputs.
#[allow(clippy::too_many_arguments)]
pub(super) async fn do_replay(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    event_log_id: Option<String>,
    forced: Option<ResetReason>,
    budget: TailBudget,
    accept_batches: bool,
    include_inherited: bool,
) -> Option<(ThreadCursor, bool)> {
    let store = host.store();
    let read_id = id.clone();
    let fresh = after.is_none();
    let client_event_log_id = event_log_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let replay = replay(
            store.as_ref(),
            &read_id,
            after,
            event_log_id.as_deref(),
            forced,
            budget,
        )?;
        let inherited = if include_inherited && (fresh || replay.reset.is_some()) {
            if !replay.sparse_branch && replay.lines.first().is_some_and(|(line, _)| line.seq == 1)
            {
                crate::core::fork::history::inherited_page(
                    store.as_ref(),
                    &read_id,
                    None,
                    256 * 1024 - 64,
                    limits::HOST_FRAME_MAX_BYTES.saturating_sub(8192),
                    500,
                )
            } else {
                Ok(store.card(&read_id).and_then(|c| {
                    c.forked_from
                        .map(|_| crate::core::fork::history::pending_history())
                }))
            }
        } else {
            Ok(None)
        };
        Ok::<_, StoreError>((replay, inherited))
    })
    .await;
    let (replay, inherited_result) = match result {
        Ok(Ok(r)) => r,
        Ok(Err(StoreError::ThreadMissing(_))) => {
            send(
                tx,
                HostFrame::ThreadReset {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    reason: ResetReason::ThreadMissing,
                    epoch: Epoch::new(""),
                },
            );
            return None;
        }
        Ok(Err(e)) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
        Err(e) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
    };
    let mut inherited_history = match inherited_result {
        Ok(history) => history,
        Err(e) => {
            let code = if e == "inherited history line exceeds frame limit" {
                "payload_too_large"
            } else {
                "store_error"
            };
            error(tx, Some(sub.into()), None, code, e);
            return None;
        }
    };
    if let Some(ref mut history) = inherited_history {
        goat2_host_kit::genui_sanitize::sanitize_inherited_history(history);
    }
    let mut replay = replay;
    for (line, _) in &mut replay.lines {
        goat2_host_kit::genui_sanitize::sanitize_log_line(line);
    }
    let had_reset = replay.reset.is_some();
    let reset_on_branch_switch = replay.sparse_branch
        || !replay.folded.is_empty()
        || (!fresh && !had_reset)
        || replay.lines.first().is_some_and(|(line, _)| line.seq > 1);
    if let Some(reason) = replay.reset {
        send(
            tx,
            HostFrame::ThreadReset {
                machine: None,
                sub_id: sub.into(),
                thread_id: id.clone(),
                reason,
                epoch: replay.epoch.clone(),
            },
        );
    }
    let mut last = replay.last;
    if accept_batches {
        last = replay
            .lines
            .iter()
            .map(|(line, _)| line.seq)
            .fold(last, u64::max);
        replay_batch::send_batches(tx, sub, id, replay.lines);
    } else {
        for (line, _) in replay.lines {
            last = last.max(line.seq);
            send(
                tx,
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    line: Box::new(line),
                },
            );
        }
    }
    let cursor = ThreadCursor {
        epoch: replay.epoch,
        seq: last,
    };
    let card = match replay.snapshot_card {
        Some(card) => Some(Box::new(host.serve_card(*card))),
        None => host
            .store()
            .card(id)
            .map(|raw| host.serve_card(raw))
            .filter(|served| {
                (!fresh && !had_reset) || served.start_hold.is_some() || served.run_stop.is_some()
            })
            .map(Box::new),
    };
    let active_event_log_id = host.store().event_log_id();
    let wire_event_log_id = if !fresh
        && !had_reset
        && active_event_log_id.is_some()
        && client_event_log_id.as_deref() == active_event_log_id.as_deref()
    {
        None
    } else {
        active_event_log_id
    };
    send(
        tx,
        HostFrame::ThreadCaughtUp {
            machine: None,
            sub_id: sub.into(),
            thread_id: id.clone(),
            cursor: cursor.clone(),
            inherited_history,
            native_agents: replay.native.agents,
            native_agents_truncated: replay.native.truncated,
            native_agents_from: replay.native.from,
            last_settled_turn_id: replay.native.last_settled,
            replay_rule: REPLAY_RULE,
            card,
            fold: replay.snapshot_fold,
            folded_turns: replay.folded,
            replay_gap: replay.replay_gap,
            event_log_id: wire_event_log_id,
        },
    );
    Some((cursor, reset_on_branch_switch))
}
