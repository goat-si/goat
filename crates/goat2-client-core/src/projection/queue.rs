//! The op queue: ops in the order they were made, each built against the rows as left by the ops before it.
//! Consecutive text ops of one row lane fold into one until an op that names the row is queued after them, so a
//! fold never moves text across a structural op of its row. [OpQueue::drain] hands out ops within a byte budget,
//! splitting a large `insert` or `resetWindow` by rows.

use super::row::{FeedRow, MAX_SAFE_INTEGER, RowBatch, RowOp, TextLaneName};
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
    use super::row::RowBody;
    match &row.body {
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

    fn pop(&mut self) -> RowOp {
        let (_, op) = self
            .ops
            .pop_front()
            .expect("pop is called on a non-empty queue");
        if let RowOp::AppendText { id, lane, .. } | RowOp::ReplaceText { id, lane, .. } = &op {
            let key = (id.clone(), *lane);
            if self.open.get(&key) == Some(&self.head) {
                self.open.remove(&key);
            }
        }
        self.head += 1;
        op
    }

    /// The queued ops that fit `byte_budget`. The first op always goes; a too-large `insert` or `resetWindow` is split
    /// by rows from the tail (a feed pinned to its end sees the rows it shows first); once a `remove` goes, the rest of
    /// its pass goes with it, so a moved row is never missing between two batches. `None` when nothing is queued.
    pub(crate) fn drain(&mut self, byte_budget: u64) -> Option<RowBatch> {
        // The feed takes revisions up to MAX_SAFE_INTEGER only: a view that used them all needs a new native view.
        if self.ops.is_empty() || self.issued.max(self.revision) >= MAX_SAFE_INTEGER {
            return None;
        }
        let mut ops = Vec::new();
        let mut used = 0u64;
        let mut sticky: Option<u64> = None;
        while let Some((group, front)) = self.ops.front_mut() {
            let group = *group;
            if sticky == Some(group) {
                ops.push(self.pop());
                continue;
            }
            let cost = op_cost(front);
            let fits = used.saturating_add(cost) <= byte_budget;
            if !fits && !ops.is_empty() {
                break;
            }
            if !fits && let Some(piece) = split_rows(front, byte_budget) {
                ops.push(piece);
                break;
            }
            used = used.saturating_add(cost);
            let op = self.pop();
            if matches!(op, RowOp::Remove { .. }) {
                sticky = Some(group);
            }
            ops.push(op);
        }
        let from_revision = self.revision;
        self.issued = self.issued.max(from_revision) + 1;
        self.revision = self.issued;
        Some(RowBatch {
            from_revision,
            revision: self.revision,
            ops,
            has_more: !self.ops.is_empty(),
        })
    }
}

/// Split the last rows that fit `budget` (at least one) off an `insert` or `resetWindow`, leaving the rest queued as an
/// `insert` in front of them. `None` when the op cannot be split.
fn split_rows(op: &mut RowOp, budget: u64) -> Option<RowOp> {
    let (after_id, rows, is_reset) = match op {
        RowOp::Insert { after_id, rows } => (after_id.clone(), rows, false),
        RowOp::ResetWindow { rows } => (None, rows, true),
        _ => return None,
    };
    if rows.len() < 2 {
        return None;
    }
    let mut used = OP_OVERHEAD_BYTES;
    let mut take = 0;
    for row in rows.iter().rev() {
        let cost = row_cost(row);
        if take > 0 && used + cost > budget {
            break;
        }
        used += cost;
        take += 1;
    }
    if take >= rows.len() {
        return None;
    }
    let tail = rows.split_off(rows.len() - take);
    let head = std::mem::take(rows);
    // The head goes in front of the tail: after the same row, or at the top after a reset.
    *op = RowOp::Insert {
        after_id: after_id.clone(),
        rows: head,
    };
    Some(if is_reset {
        RowOp::ResetWindow { rows: tail }
    } else {
        RowOp::Insert {
            after_id,
            rows: tail,
        }
    })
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
