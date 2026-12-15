//! Branch-aware fresh replay scan with bounded ancestor backfill (A-Gate P1 #7, C-Gate P1-7).
//!
//! When a branched thread's full log fits within `budget.max_bytes`, returns the contiguous suffix
//! directly (identical cost to a normal scan). When inactive sibling turns push the active branch
//! outside `budget.max_bytes`, reconstructs `BranchTree` and packs essential topology plus the
//! active branch's own recent payloads within `budget.max_bytes` so switching to an older sibling
//! never opens blank at either desktop (1 MiB) or compact (128 KiB) budgets.

use std::collections::HashSet;

use goat2_contracts::{LogEvent, LogLine, RunId, ThreadId};
use goat2_host_ports::core::branch::BranchTree;
use goat2_host_store::{StoreError, ThreadStore};

use super::replay::{TURN_SCAN_MAX_LINES, TailBudget};

/// Upper bound on log lines scanned when reconstructing branch topology past a byte-capped tail.
const BRANCH_REPLAY_SCAN_MAX_LINES: u64 = 65_536;
/// Keep compact (mobile) branched replays under mobile's 600-line in-memory eviction cap, and
/// desktop branched replays under web's 1500-line `MAX_LIVE_THREAD_LINES` eviction cap so clients
/// never trim away the active branch right after a fresh/reset replay.
const COMPACT_BRANCH_MAX_LINES: usize = 500;
const DESKTOP_BRANCH_MAX_LINES: usize = 1_200;

pub(super) fn scan_branched_fresh_tail(
    store: &dyn ThreadStore,
    id: &ThreadId,
    last: u64,
    budget: TailBudget,
) -> Result<(Vec<(LogLine, usize)>, bool), StoreError> {
    if last == 0 {
        return Ok((Vec::new(), false));
    }
    let page_size = if budget.compact { 64 } else { 256 };
    let max_lines = if budget.compact {
        COMPACT_BRANCH_MAX_LINES
    } else {
        DESKTOP_BRANCH_MAX_LINES
    };
    let mut before = last.saturating_add(1);
    let mut rev_lines: Vec<(LogLine, usize)> = Vec::new();
    let mut total_bytes = 0usize;
    let mut truncated = false;
    loop {
        let (lines, more, first) = store.read_page_sized(id, before, page_size)?;
        for (line, line_bytes) in lines.into_iter().rev() {
            if line.seq > last {
                continue;
            }
            if !rev_lines.is_empty()
                && (total_bytes + line_bytes > budget.max_bytes || rev_lines.len() >= max_lines)
            {
                truncated = true;
                break;
            }
            total_bytes += line_bytes;
            rev_lines.push((line, line_bytes));
        }
        if truncated {
            break;
        }
        match first {
            Some(first) if more && first < before => {
                if last.saturating_sub(first) > TURN_SCAN_MAX_LINES {
                    truncated = true;
                    break;
                }
                before = first;
            }
            _ => break,
        }
    }
    if !truncated {
        rev_lines.reverse();
        return Ok((rev_lines, false));
    }

    // Slow path: the contiguous suffix hit the byte or line cap. Scan up to
    // BRANCH_REPLAY_SCAN_MAX_LINES and pack active-branch lines + branch topology within budget.
    let all_sized = read_bounded_history(store, id, last)?;
    if all_sized.is_empty() {
        return Ok((Vec::new(), false));
    }
    Ok((
        pack_branched_replay(&all_sized, last, budget.max_bytes, max_lines),
        true,
    ))
}

fn read_bounded_history(
    store: &dyn ThreadStore,
    id: &ThreadId,
    last: u64,
) -> Result<Vec<(LogLine, usize)>, StoreError> {
    let mut before = last.saturating_add(1);
    let mut rev_lines: Vec<(LogLine, usize)> = Vec::new();
    loop {
        let (lines, more, first) = store.read_page_sized(id, before, 512)?;
        for (line, bytes) in lines.into_iter().rev() {
            if line.seq <= last {
                rev_lines.push((line, bytes));
            }
        }
        match first {
            Some(first)
                if more
                    && first < before
                    && last.saturating_sub(first) <= BRANCH_REPLAY_SCAN_MAX_LINES =>
            {
                before = first;
            }
            _ => break,
        }
    }
    rev_lines.reverse();
    Ok(rev_lines)
}

fn pack_branched_replay(
    all_sized: &[(LogLine, usize)],
    last: u64,
    max_bytes: usize,
    max_lines: usize,
) -> Vec<(LogLine, usize)> {
    let all_lines: Vec<LogLine> = all_sized.iter().map(|(l, _)| l.clone()).collect();
    let tree = BranchTree::from_lines(&all_lines, Some(last));
    let active_runs = tree.ancestor_set(tree.active_head.as_ref());
    let active_seqs: HashSet<u64> = tree
        .active_lines(&all_lines, None, Some(last))
        .into_iter()
        .map(|l| l.seq)
        .collect();
    let pending_input_seqs = tree.pending_active_input_seqs(&all_lines, Some(last));

    let mut active_parents: HashSet<Option<RunId>> = HashSet::new();
    active_parents.insert(None);
    for rid in &active_runs {
        active_parents.insert(Some(rid.clone()));
        if let Some(node) = tree.nodes.get(rid) {
            active_parents.insert(node.parent_run_id.clone());
        }
    }
    let mut essential_runs: HashSet<RunId> = active_runs.clone();
    for parent in &active_parents {
        if let Some(kids) = tree.children.get(parent) {
            for kid in kids {
                essential_runs.insert(kid.clone());
            }
        }
    }

    let mut picked_seqs: HashSet<u64> = HashSet::new();
    let mut selected: Vec<(LogLine, usize)> = Vec::new();
    let mut used_bytes = 0usize;

    fn try_pick(
        picked_seqs: &mut HashSet<u64>,
        selected: &mut Vec<(LogLine, usize)>,
        used_bytes: &mut usize,
        line: &LogLine,
        bytes: usize,
        cap: usize,
        max_lines: usize,
    ) -> bool {
        if !picked_seqs.insert(line.seq) {
            return true;
        }
        if !selected.is_empty() && (*used_bytes + bytes > cap || selected.len() >= max_lines) {
            picked_seqs.remove(&line.seq);
            return false;
        }
        *used_bytes += bytes;
        selected.push((line.clone(), bytes));
        true
    }

    // Tier 1a: Always include the latest BranchSwitched first so the active head is known,
    // followed immediately by any unassigned pending/starting inputs after that switch (e.g.
    // atomic edit-and-resend `InputAccepted` whose `run.started` permit is still withheld).
    if let Some((line, bytes)) = all_sized
        .iter()
        .rev()
        .find(|(l, _)| matches!(l.event, LogEvent::BranchSwitched(_)))
    {
        let _ = try_pick(
            &mut picked_seqs,
            &mut selected,
            &mut used_bytes,
            line,
            *bytes,
            max_bytes,
            max_lines,
        );
    }
    if !pending_input_seqs.is_empty() {
        for (line, bytes) in all_sized.iter().rev() {
            if pending_input_seqs.contains(&line.seq) {
                let _ = try_pick(
                    &mut picked_seqs,
                    &mut selected,
                    &mut used_bytes,
                    line,
                    *bytes,
                    max_bytes,
                    max_lines,
                );
            }
        }
    }

    // Tier 1b: Essential topology (BranchSwitched, SessionCleared, ThreadCreated, and
    // RunStarted/RunFinished for active runs and their direct siblings), capped at half the budget
    // so structural metadata never starves active-branch conversation payloads.
    let topo_cap = (max_bytes / 2).max(used_bytes);
    let topo_lines = (max_lines / 2).max(selected.len());
    for (line, bytes) in all_sized.iter().rev() {
        let is_essential_topo = match &line.event {
            LogEvent::BranchSwitched(_)
            | LogEvent::SessionCleared(_)
            | LogEvent::ThreadCreated(_) => true,
            LogEvent::RunStarted(s) => essential_runs.contains(&s.run_id),
            LogEvent::RunFinished(f) => essential_runs.contains(&f.run_id),
            _ => false,
        };
        if is_essential_topo {
            let _ = try_pick(
                &mut picked_seqs,
                &mut selected,
                &mut used_bytes,
                line,
                *bytes,
                topo_cap,
                topo_lines,
            );
        }
    }

    // Tier 2: Active-branch conversation payloads (newest first) filling all remaining budget.
    for (line, bytes) in all_sized.iter().rev() {
        if active_seqs.contains(&line.seq)
            && !try_pick(
                &mut picked_seqs,
                &mut selected,
                &mut used_bytes,
                line,
                *bytes,
                max_bytes,
                max_lines,
            )
            && (used_bytes >= max_bytes || selected.len() >= max_lines)
        {
            break;
        }
    }

    // Tier 3: Remaining dormant structural markers (RunStarted/RunFinished) while budget allows.
    for (line, bytes) in all_sized.iter().rev() {
        if matches!(
            line.event,
            LogEvent::RunStarted(_) | LogEvent::RunFinished(_)
        ) && !try_pick(
            &mut picked_seqs,
            &mut selected,
            &mut used_bytes,
            line,
            *bytes,
            max_bytes,
            max_lines,
        ) {
            break;
        }
    }

    selected.sort_by_key(|(line, _)| line.seq);
    selected
}
