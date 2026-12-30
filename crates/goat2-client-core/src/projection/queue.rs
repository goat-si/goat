//! The op queue: ops in the order they were made, each built against the rows as left by the ops before it.
//! Consecutive text ops of one row lane fold into one until an op that names the row is queued after them, so a
//! fold never moves text across a structural op of its row. [OpQueue::drain] hands out ops within a byte budget,
//! splitting a large `insert` or `resetWindow` by rows.

use super::row::{
    DrainBoundsError, DrainLimits, FeedRow, MAX_SAFE_INTEGER, RowBatch, RowBody, RowOp, TextLane,
    TextLaneName,
};
use crate::cursor::{byte_at_unit, utf16_len};
use std::collections::{HashMap, VecDeque};

/// Budget units each op and each row costs besides its strings.
pub const OP_OVERHEAD_BYTES: u64 = 64;

fn row_cost(row: &FeedRow) -> u64 {
    let lanes = row.text.as_ref().map_or(0, |l| l.value.len())
        + row.output.as_ref().map_or(0, |l| l.value.len());
    // Fields other than lanes are short; a row's JSON is dominated by its lanes.
    OP_OVERHEAD_BYTES + row.id.len() as u64 + lanes as u64 + body_cost(row)
}

fn body_cost(row: &FeedRow) -> u64 {
    match &row.body {
        RowBody::User { meta, actions, .. } | RowBody::Assistant { meta, actions, .. } => {
            let meta_bytes = meta.as_ref().map_or(0, String::len);
            let action_bytes = actions.as_ref().map_or(0, |items| {
                items
                    .iter()
                    .map(|a| a.id.len() + a.label.len() + a.symbol.as_ref().map_or(0, String::len))
                    .sum()
            });
            (meta_bytes + action_bytes) as u64
        }
        RowBody::McpApp { document, .. } => document.len() as u64,
        RowBody::HtmlRender {
            preload_script,
            theme_script,
            ..
        } => {
            (preload_script.as_ref().map_or(0, String::len)
                + theme_script.as_ref().map_or(0, String::len)) as u64
        }
        _ => 0,
    }
}

/// Exact payload bytes and nested item count for a single row (for hard-bounds preflight).
pub fn row_payload_metrics(row: &FeedRow) -> (usize, usize) {
    row_fields_payload_metrics(&row.id, &row.body, row.text.as_ref(), row.output.as_ref())
}

/// Exact payload bytes and nested item count from borrowed row fields (avoids cloning `FeedRow`
/// when validating `EntryRow` inputs).
pub fn row_fields_payload_metrics(
    id: &str,
    body: &RowBody,
    text: Option<&TextLane>,
    output: Option<&TextLane>,
) -> (usize, usize) {
    let mut bytes = id.len();
    if let Some(lane) = text {
        bytes = bytes.saturating_add(lane.value.len());
    }
    if let Some(lane) = output {
        bytes = bytes.saturating_add(lane.value.len());
    }
    let opt = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    let mut nested = 0usize;
    match body {
        RowBody::User {
            timestamp,
            meta,
            actions,
            ..
        } => {
            bytes = bytes
                .saturating_add(opt(timestamp))
                .saturating_add(opt(meta));
            if let Some(items) = actions {
                nested = items.len();
                for a in items {
                    bytes = bytes
                        .saturating_add(a.id.len())
                        .saturating_add(a.label.len())
                        .saturating_add(opt(&a.symbol));
                }
            }
        }
        RowBody::Assistant {
            model,
            meta,
            actions,
            ..
        } => {
            bytes = bytes.saturating_add(opt(model)).saturating_add(opt(meta));
            if let Some(items) = actions {
                nested = items.len();
                for a in items {
                    bytes = bytes
                        .saturating_add(a.id.len())
                        .saturating_add(a.label.len())
                        .saturating_add(opt(&a.symbol));
                }
            }
        }
        RowBody::Reasoning { label, .. } => {
            bytes = bytes.saturating_add(opt(label));
        }
        RowBody::Tool { title, summary, .. } => {
            bytes = bytes
                .saturating_add(title.len())
                .saturating_add(opt(summary));
        }
        RowBody::Diff { path, turn_id, .. } => {
            bytes = bytes
                .saturating_add(path.len())
                .saturating_add(opt(turn_id));
        }
        RowBody::Plan { title, items } => {
            nested = items.len();
            bytes = bytes.saturating_add(title.len());
            for item in items {
                bytes = bytes.saturating_add(item.text.len());
            }
        }
        RowBody::Approval {
            request_id,
            title,
            detail,
            command,
            decisions,
            labels,
            ..
        } => {
            nested = decisions.len().max(labels.len());
            bytes = bytes
                .saturating_add(request_id.len())
                .saturating_add(title.len())
                .saturating_add(opt(detail))
                .saturating_add(opt(command));
            for label in labels {
                bytes = bytes.saturating_add(label.len());
            }
        }
        RowBody::Subagent {
            thread_id,
            title,
            detail,
            steer_label,
            ..
        } => {
            bytes = bytes
                .saturating_add(thread_id.len())
                .saturating_add(title.len())
                .saturating_add(opt(detail))
                .saturating_add(opt(steer_label));
        }
        RowBody::Artifact {
            artifact_id,
            title,
            subtitle,
            template_id,
            template_label,
        } => {
            bytes = bytes
                .saturating_add(artifact_id.len())
                .saturating_add(title.len())
                .saturating_add(opt(subtitle))
                .saturating_add(opt(template_id))
                .saturating_add(opt(template_label));
        }
        RowBody::Media { items } => {
            nested = items.len();
            for item in items {
                bytes = bytes
                    .saturating_add(item.id.len())
                    .saturating_add(item.label.len());
            }
        }
        RowBody::Status { .. } => {}
        RowBody::Separator { label } => {
            bytes = bytes.saturating_add(label.len());
        }
        RowBody::BotActivity {
            thread_id,
            title,
            machine,
            detail,
            ..
        } => {
            bytes = bytes
                .saturating_add(thread_id.len())
                .saturating_add(title.len())
                .saturating_add(opt(machine))
                .saturating_add(opt(detail));
        }
        RowBody::HtmlRender {
            uri,
            title,
            preload_script,
            theme_script,
            restore_label,
            ..
        } => {
            bytes = bytes
                .saturating_add(uri.len())
                .saturating_add(title.len())
                .saturating_add(opt(preload_script))
                .saturating_add(opt(theme_script))
                .saturating_add(opt(restore_label));
        }
        RowBody::McpApp {
            title,
            app_uri,
            document,
            frame_domains,
            restore_label,
            ..
        } => {
            nested = frame_domains.len();
            bytes = bytes
                .saturating_add(title.len())
                .saturating_add(app_uri.len())
                .saturating_add(document.len())
                .saturating_add(opt(restore_label));
            for domain in frame_domains {
                bytes = bytes.saturating_add(domain.len());
            }
        }
    }
    (bytes, nested)
}

/// Non-mutating selection computed by `OpQueue::plan_drain`, shared identically by bounds checking
/// and `OpQueue::commit_drain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrainPlan {
    /// Pop the first `count` whole ops from `self.ops`.
    WholeOps(usize),
    /// Split the front `Insert` or `ResetWindow` op, taking the last `tail_rows` rows (`1..rows.len()`).
    SplitFrontTail { tail_rows: usize },
}

/// An op's budget cost: an estimate of its JSON size. Ids, lane text, scripts and documents count by their UTF-8 bytes;
/// every other field is short and covered by [OP_OVERHEAD_BYTES] per op and per row. A drain budget is a target, not
/// a bound: the first op of a batch always goes, and the ops of a move go together.
pub fn op_cost(op: &RowOp) -> u64 {
    match op {
        RowOp::Insert { rows, .. } | RowOp::ResetWindow { rows } => {
            OP_OVERHEAD_BYTES + rows.iter().map(row_cost).sum::<u64>()
        }
        RowOp::AppendText { id, text, .. } | RowOp::ReplaceText { id, text, .. } => {
            OP_OVERHEAD_BYTES + (id.len() + text.len()) as u64
        }
        RowOp::UpdateItem { row } => row_cost(row),
        RowOp::Remove { ids } => {
            OP_OVERHEAD_BYTES + ids.iter().map(|id| id.len() as u64 + 4).sum::<u64>()
        }
    }
}

type LaneKey = (String, TextLaneName);

#[derive(Debug, Default)]
pub(crate) struct OpQueue {
    /// Each op with the pass that made it.
    ops: VecDeque<(u64, RowOp)>,
    /// Position of `ops[0]` among every op ever queued.
    head: u64,
    /// The queued text op each lane may still fold into.
    open: HashMap<LaneKey, u64>,
    /// The revision the next batch starts from (the last drained one, or the native revision after a restart).
    revision: u64,
    /// The highest revision ever handed out: a batch never reuses one, so a stale batch still on its way after a
    /// restart can only be refused as a gap, never applied to rows it was not made for.
    issued: u64,
}

impl OpQueue {
    pub(crate) fn len(&self) -> usize {
        self.ops.len()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Forget every queued op and continue from `revision` (the revision the native feed holds); the next batch still
    /// gets a revision above every one handed out before.
    pub(crate) fn restart(&mut self, revision: u64) {
        self.head += self.ops.len() as u64;
        self.ops.clear();
        self.open.clear();
        self.revision = revision;
    }

    /// The highest revision handed out so far.
    pub(crate) fn issued(&self) -> u64 {
        self.issued
    }

    /// Never hand out a revision at or below `floor` (the revisions an earlier projector of the same view issued).
    pub(crate) fn raise_issued(&mut self, floor: u64) {
        self.issued = self.issued.max(floor);
    }

    pub(crate) fn push(&mut self, op: RowOp, group: u64) {
        match &op {
            RowOp::AppendText { id, lane, .. } | RowOp::ReplaceText { id, lane, .. } => {
                let key = (id.clone(), *lane);
                let mut op = op;
                if let Some(&at) = self.open.get(&key)
                    && let Some((_, slot)) = at
                        .checked_sub(self.head)
                        .and_then(|i| self.ops.get_mut(i as usize))
                {
                    match fold(slot, op) {
                        None => return,
                        Some(unfolded) => op = unfolded,
                    }
                }
                let at = self.head + self.ops.len() as u64;
                self.open.insert(key, at);
                self.ops.push_back((group, op));
            }
            RowOp::UpdateItem { row } => {
                self.close(&row.id);
                self.ops.push_back((group, op));
            }
            RowOp::Remove { ids } => {
                for id in ids {
                    self.close(id);
                }
                self.ops.push_back((group, op));
            }
            RowOp::Insert { after_id, rows } => {
                if let Some(after) = after_id {
                    self.close(after);
                }
                for row in rows {
                    self.close(&row.id);
                }
                self.ops.push_back((group, op));
            }
            RowOp::ResetWindow { .. } => {
                // A reset carries every row: nothing queued before it matters any more.
                self.head += self.ops.len() as u64;
                self.ops.clear();
                self.open.clear();
                self.ops.push_back((group, op));
            }
        }
    }

    fn close(&mut self, id: &str) {
        for lane in [TextLaneName::Text, TextLaneName::Output] {
            self.open.remove(&(id.to_owned(), lane));
        }
    }

    fn pop(&mut self) -> Option<RowOp> {
        let (_, op) = self.ops.pop_front()?;
        if let RowOp::AppendText { id, lane, .. } | RowOp::ReplaceText { id, lane, .. } = &op {
            let key = (id.clone(), *lane);
            if self.open.get(&key) == Some(&self.head) {
                self.open.remove(&key);
            }
        }
        self.head += 1;
        Some(op)
    }

    /// Non-destructively computes the exact next drain selection for `byte_budget`.
    pub(crate) fn plan_drain(&self, byte_budget: u64) -> Option<DrainPlan> {
        // The feed takes revisions up to MAX_SAFE_INTEGER only: a view that used them all needs a new native view.
        if self.ops.is_empty() || self.issued.max(self.revision) >= MAX_SAFE_INTEGER {
            return None;
        }
        let mut count = 0usize;
        let mut used = 0u64;
        let mut sticky: Option<u64> = None;
        for (group, front) in &self.ops {
            let group = *group;
            if sticky == Some(group) {
                count += 1;
                continue;
            }
            let cost = op_cost(front);
            let fits = used.saturating_add(cost) <= byte_budget;
            if !fits && count > 0 {
                break;
            }
            if !fits
                && count == 0
                && let Some(tail_rows) = plan_split_rows(front, byte_budget)
            {
                return Some(DrainPlan::SplitFrontTail { tail_rows });
            }
            used = used.saturating_add(cost);
            count += 1;
            if matches!(front, RowOp::Remove { .. }) {
                sticky = Some(group);
            }
        }
        (count > 0).then_some(DrainPlan::WholeOps(count))
    }

    /// Validates a planned drain selection against hard limits without mutating `self.ops` or revisions.
    pub(crate) fn check_drain_plan(
        &self,
        plan: DrainPlan,
        limits: &DrainLimits,
    ) -> Result<(), DrainBoundsError> {
        let mut total_rows = 0usize;
        let mut total_bytes = 0usize;

        let check_row = |row: &FeedRow,
                         total_rows: &mut usize,
                         total_bytes: &mut usize|
         -> Result<(), DrainBoundsError> {
            *total_rows = total_rows.saturating_add(1);
            if *total_rows > limits.max_rows {
                return Err(DrainBoundsError {
                    reason: format!(
                        "planned drain rows {} exceeds max {}",
                        *total_rows, limits.max_rows
                    ),
                });
            }
            let (bytes, nested) = row_payload_metrics(row);
            if nested > limits.max_nested_items_per_row {
                return Err(DrainBoundsError {
                    reason: format!(
                        "row nested items {} exceeds max {}",
                        nested, limits.max_nested_items_per_row
                    ),
                });
            }
            *total_bytes = total_bytes.saturating_add(bytes);
            if *total_bytes > limits.max_bytes {
                return Err(DrainBoundsError {
                    reason: format!(
                        "planned drain bytes {} exceeds max {}",
                        *total_bytes, limits.max_bytes
                    ),
                });
            }
            Ok(())
        };

        match plan {
            DrainPlan::SplitFrontTail { tail_rows } => {
                if 1 > limits.max_ops {
                    return Err(DrainBoundsError {
                        reason: format!("planned drain ops 1 exceeds max {}", limits.max_ops),
                    });
                }
                let Some((_, front)) = self.ops.front() else {
                    return Ok(());
                };
                let (after_len, rows) = match front {
                    RowOp::Insert { after_id, rows } => {
                        (after_id.as_ref().map_or(0, String::len), rows.as_slice())
                    }
                    RowOp::ResetWindow { rows } => (0, rows.as_slice()),
                    _ => unreachable!("SplitFrontTail only plans Insert or ResetWindow"),
                };
                total_bytes = total_bytes.saturating_add(after_len);
                if total_bytes > limits.max_bytes {
                    return Err(DrainBoundsError {
                        reason: format!(
                            "planned drain bytes {} exceeds max {}",
                            total_bytes, limits.max_bytes
                        ),
                    });
                }
                let start = rows.len().saturating_sub(tail_rows);
                for row in &rows[start..] {
                    check_row(row, &mut total_rows, &mut total_bytes)?;
                }
            }
            DrainPlan::WholeOps(count) => {
                if count > limits.max_ops {
                    return Err(DrainBoundsError {
                        reason: format!(
                            "planned drain ops {} exceeds max {}",
                            count, limits.max_ops
                        ),
                    });
                }
                for (_, op) in self.ops.iter().take(count) {
                    match op {
                        RowOp::Insert { after_id, rows } => {
                            total_bytes = total_bytes
                                .saturating_add(after_id.as_ref().map_or(0, String::len));
                            if total_bytes > limits.max_bytes {
                                return Err(DrainBoundsError {
                                    reason: format!(
                                        "planned drain bytes {} exceeds max {}",
                                        total_bytes, limits.max_bytes
                                    ),
                                });
                            }
                            for row in rows {
                                check_row(row, &mut total_rows, &mut total_bytes)?;
                            }
                        }
                        RowOp::ResetWindow { rows } => {
                            for row in rows {
                                check_row(row, &mut total_rows, &mut total_bytes)?;
                            }
                        }
                        RowOp::UpdateItem { row } => {
                            check_row(row, &mut total_rows, &mut total_bytes)?;
                        }
                        RowOp::AppendText { id, text, .. }
                        | RowOp::ReplaceText { id, text, .. } => {
                            total_bytes = total_bytes
                                .saturating_add(id.len())
                                .saturating_add(text.len());
                            if total_bytes > limits.max_bytes {
                                return Err(DrainBoundsError {
                                    reason: format!(
                                        "planned drain bytes {} exceeds max {}",
                                        total_bytes, limits.max_bytes
                                    ),
                                });
                            }
                        }
                        RowOp::Remove { ids } => {
                            if ids.len() > limits.max_remove_ids_per_op {
                                return Err(DrainBoundsError {
                                    reason: format!(
                                        "remove ids {} exceeds max {}",
                                        ids.len(),
                                        limits.max_remove_ids_per_op
                                    ),
                                });
                            }
                            for id in ids {
                                total_bytes = total_bytes.saturating_add(id.len());
                            }
                            if total_bytes > limits.max_bytes {
                                return Err(DrainBoundsError {
                                    reason: format!(
                                        "planned drain bytes {} exceeds max {}",
                                        total_bytes, limits.max_bytes
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Consumes the exact selection returned by `plan_drain` and advances `issued` / `revision`.
    pub(crate) fn commit_drain(&mut self, plan: DrainPlan) -> RowBatch {
        let ops = match plan {
            DrainPlan::WholeOps(count) => {
                let mut out = Vec::with_capacity(count);
                for _ in 0..count {
                    let Some(op) = self.pop() else {
                        break;
                    };
                    out.push(op);
                }
                out
            }
            DrainPlan::SplitFrontTail { tail_rows } => {
                if let Some((_, front)) = self.ops.front_mut() {
                    vec![apply_split_rows(front, tail_rows)]
                } else {
                    Vec::new()
                }
            }
        };
        let from_revision = self.revision;
        self.issued = self.issued.max(from_revision) + 1;
        self.revision = self.issued;
        RowBatch {
            from_revision,
            revision: self.revision,
            ops,
            has_more: !self.ops.is_empty(),
        }
    }

    /// The queued ops that fit `byte_budget`. The first op always goes; a too-large `insert` or `resetWindow` is split
    /// by rows from the tail (a feed pinned to its end sees the rows it shows first); once a `remove` goes, the rest of
    /// its pass goes with it, so a moved row is never missing between two batches. `None` when nothing is queued.
    pub(crate) fn drain(&mut self, byte_budget: u64) -> Option<RowBatch> {
        let plan = self.plan_drain(byte_budget)?;
        Some(self.commit_drain(plan))
    }

    /// Bounded, lossless drain: validates `byte_budget <= limits.max_bytes` before planning, then
    /// validates the exact planned selection against `limits` before mutating `self.ops` or revisions.
    pub(crate) fn try_drain_bounded(
        &mut self,
        byte_budget: u64,
        limits: &DrainLimits,
    ) -> Result<Option<RowBatch>, DrainBoundsError> {
        if byte_budget > limits.max_bytes as u64 {
            return Err(DrainBoundsError {
                reason: format!(
                    "byte_budget {} exceeds max {}",
                    byte_budget, limits.max_bytes
                ),
            });
        }
        let Some(plan) = self.plan_drain(byte_budget) else {
            return Ok(None);
        };
        self.check_drain_plan(plan, limits)?;
        Ok(Some(self.commit_drain(plan)))
    }
}

/// Computes how many trailing rows of an `insert` or `resetWindow` fit `budget` without mutating `op`.
fn plan_split_rows(op: &RowOp, budget: u64) -> Option<usize> {
    let rows = match op {
        RowOp::Insert { rows, .. } | RowOp::ResetWindow { rows } => rows,
        _ => return None,
    };
    if rows.len() < 2 {
        return None;
    }
    let mut used = OP_OVERHEAD_BYTES;
    let mut take = 0;
    for row in rows.iter().rev() {
        let cost = row_cost(row);
        if take > 0 && used.saturating_add(cost) > budget {
            break;
        }
        used = used.saturating_add(cost);
        take += 1;
    }
    (take < rows.len()).then_some(take)
}

/// Applies a precomputed tail split of `take` rows onto `op`, leaving the head queued as an `Insert`.
fn apply_split_rows(op: &mut RowOp, take: usize) -> RowOp {
    let (after_id, rows, is_reset) = match op {
        RowOp::Insert { after_id, rows } => (after_id.clone(), rows, false),
        RowOp::ResetWindow { rows } => (None, rows, true),
        _ => unreachable!("apply_split_rows called on non-splittable op"),
    };
    let tail = rows.split_off(rows.len() - take);
    let head = std::mem::take(rows);
    // The head goes in front of the tail: after the same row, or at the top after a reset.
    *op = RowOp::Insert {
        after_id: after_id.clone(),
        rows: head,
    };
    if is_reset {
        RowOp::ResetWindow { rows: tail }
    } else {
        RowOp::Insert {
            after_id,
            rows: tail,
        }
    }
}

/// Fold `next` into the queued text op `slot` of the same lane (`None`), or hand it back. A replace wins outright; an
/// append that continues the queued text is added to it (a replace keeps being a replace of the kept slice).
fn fold(slot: &mut RowOp, next: RowOp) -> Option<RowOp> {
    if matches!(next, RowOp::ReplaceText { .. }) {
        *slot = next;
        return None;
    }
    let RowOp::AppendText {
        offset: next_offset,
        text: suffix,
        base: next_base,
        ..
    } = &next
    else {
        return Some(next);
    };
    match slot {
        RowOp::AppendText {
            offset, text, base, ..
        } => {
            if *offset + utf16_len(text) != *next_offset {
                return Some(next);
            }
            text.push_str(suffix);
            *base = *next_base;
            None
        }
        RowOp::ReplaceText { base, text, .. } => {
            if *base + utf16_len(text) != *next_offset || *next_base < *base {
                return Some(next);
            }
            let mut joined = std::mem::take(text);
            joined.push_str(suffix);
            match byte_at_unit(&joined, *next_base - *base) {
                Some(cut) => {
                    *text = joined.split_off(cut);
                    *base = *next_base;
                    None
                }
                None => {
                    // Put the slot back as it was and queue the append on its own.
                    joined.truncate(joined.len() - suffix.len());
                    *text = joined;
                    Some(next)
                }
            }
        }
        _ => Some(next),
    }
}
