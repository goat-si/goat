//! Production Single Source of Truth (SSOT) feed row reducer (`FeedReducer`).
//!
//! Owns every feed state transition, validation rule, UTF-16 offset/surrogate-pair arithmetic,
//! deterministic `RowBatchDiff`, and precomputed `FeedViewCommands` (including O(N log N)
//! overlapping-reset LIS edit scripts) so Swift and Kotlin native views are pure dumb views.
//!
//! Complexity:
//! - Streaming `appendText` / `replaceText` / `updateItem` (non-structural batches): O(touched)
//!   with O(1) cached UTF-16 length lookup and zero full-window copying; emits incremental
//!   `TextLaneDelta::Append` on pure suffix appends (`drop == 0`).
//! - Structural catch-up batches (`insert` / `remove`): O(rows + ops) via a lazy index-arena
//!   doubly-linked list materialized only on the first non-empty structural op.
//! - Atomic rollback: any rejection leaves `FeedReducer` completely untouched.

mod batch_work;
mod commit;

use super::row::{
    FeedApplyOutcome, FeedRow, MAX_SAFE_INTEGER, RowBatch, RowBatchInput, RowBatchRejection,
    RowOpInput, TextLane, TextLaneName,
};
use crate::cursor::utf16_len;
use batch_work::BatchWork;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
struct HeldRow {
    row: FeedRow,
    text_units: u64,
    output_units: u64,
}

impl HeldRow {
    fn new(row: FeedRow) -> Self {
        let text_units = row.text.as_ref().map_or(0, |l| utf16_len(&l.value));
        let output_units = row.output.as_ref().map_or(0, |l| utf16_len(&l.value));
        Self {
            row,
            text_units,
            output_units,
        }
    }

    fn lane_units(&self, lane: TextLaneName) -> u64 {
        match lane {
            TextLaneName::Text => self.text_units,
            TextLaneName::Output => self.output_units,
        }
    }

    fn set_lane(&mut self, lane: TextLaneName, next: TextLane, units: u64) {
        match lane {
            TextLaneName::Text => {
                self.row.text = Some(next);
                self.text_units = units;
            }
            TextLaneName::Output => {
                self.row.output = Some(next);
                self.output_units = units;
            }
        }
    }
}

/// How a single row's lane was touched in the current batch, for minimal `TextLaneDelta` emission.
#[derive(Clone, Debug)]
enum LaneTouch {
    /// Every op on this lane in this batch was a pure suffix append (`drop == 0`).
    Appended { text: String, base: u64 },
    /// At least one `replaceText` or front-trimmed `appendText` (`drop > 0`) touched this lane.
    Replaced,
}

/// Index-arena doubly-linked list for O(ops + rows) structural batches without pointer chasing.
struct LinkedRows {
    nodes: Vec<LinkNode>,
    by_id: HashMap<String, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    len: usize,
}

struct LinkNode {
    held: Option<HeldRow>,
    prev: Option<usize>,
    next: Option<usize>,
}

impl LinkedRows {
    fn from_rows(rows: Vec<HeldRow>) -> Self {
        let count = rows.len();
        let mut nodes = Vec::with_capacity(count);
        let mut by_id = HashMap::with_capacity(count.saturating_mul(2));
        for (idx, held) in rows.into_iter().enumerate() {
            by_id.insert(held.row.id.clone(), idx);
            nodes.push(LinkNode {
                held: Some(held),
                prev: idx.checked_sub(1),
                next: (idx + 1 < count).then_some(idx + 1),
            });
        }
        Self {
            nodes,
            by_id,
            head: (count > 0).then_some(0),
            tail: count.checked_sub(1),
            len: count,
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut HeldRow> {
        let &idx = self.by_id.get(id)?;
        self.nodes[idx].held.as_mut()
    }

    fn link_after(&mut self, held: HeldRow, after: Option<usize>) -> usize {
        let idx = self.nodes.len();
        let following = match after {
            Some(prev_idx) => self.nodes[prev_idx].next,
            None => self.head,
        };
        let id = held.row.id.clone();
        self.nodes.push(LinkNode {
            held: Some(held),
            prev: after,
            next: following,
        });
        if let Some(prev_idx) = after {
            self.nodes[prev_idx].next = Some(idx);
        } else {
            self.head = Some(idx);
        }
        if let Some(next_idx) = following {
            self.nodes[next_idx].prev = Some(idx);
        } else {
            self.tail = Some(idx);
        }
        self.by_id.insert(id, idx);
        self.len += 1;
        idx
    }

    fn unlink(&mut self, id: &str) {
        let Some(idx) = self.by_id.remove(id) else {
            return;
        };
        let prev = self.nodes[idx].prev;
        let next = self.nodes[idx].next;
        self.nodes[idx].held = None;
        self.nodes[idx].prev = None;
        self.nodes[idx].next = None;
        if let Some(prev_idx) = prev {
            self.nodes[prev_idx].next = next;
        } else {
            self.head = next;
        }
        if let Some(next_idx) = next {
            self.nodes[next_idx].prev = prev;
        } else {
            self.tail = prev;
        }
        self.len -= 1;
    }

    fn into_ordered(mut self) -> Vec<HeldRow> {
        let mut out = Vec::with_capacity(self.len);
        let mut cursor = self.head;
        while let Some(idx) = cursor {
            cursor = self.nodes[idx].next;
            if let Some(held) = self.nodes[idx].held.take() {
                out.push(held);
            }
        }
        out
    }
}

/// The feed's authoritative state: ordered rows, byte-exact id positions, and monotonic revision.
#[derive(Clone, Debug, Default)]
pub struct FeedReducer {
    revision: u64,
    rows: Vec<HeldRow>,
    positions: HashMap<String, usize>,
}

impl FeedReducer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn rows(&self) -> Vec<FeedRow> {
        self.rows.iter().map(|h| h.row.clone()).collect()
    }

    pub fn row_by_id(&self, id: &str) -> Option<&FeedRow> {
        self.positions.get(id).map(|&idx| &self.rows[idx].row)
    }

    pub fn row_at(&self, index: usize) -> Option<&FeedRow> {
        self.rows.get(index).map(|h| &h.row)
    }

    pub fn position_of(&self, id: &str) -> Option<usize> {
        self.positions.get(id).copied()
    }

    pub fn reset(&mut self) {
        self.revision = 0;
        self.rows.clear();
        self.positions.clear();
    }

    /// Applies one typed `RowBatch` atomically.
    pub fn apply_batch(&mut self, batch: RowBatch) -> FeedApplyOutcome {
        self.apply_batch_input(RowBatchInput::from(batch))
    }

    /// Applies one structured ingress batch atomically, preserving exact first-error precedence:
    /// header validity -> `from_revision` match (`RevisionGap`) -> `revision > from_revision` ->
    /// sequential op evaluation `0..ops.len()`.
    pub fn apply_batch_input(&mut self, batch: RowBatchInput) -> FeedApplyOutcome {
        let refuse =
            |rev: u64, reason: RowBatchRejection, op_index: i32| FeedApplyOutcome::Rejected {
                revision: rev,
                reason,
                op_index,
            };
        if !batch.header_valid
            || batch.from_revision > MAX_SAFE_INTEGER
            || batch.revision > MAX_SAFE_INTEGER
        {
            return refuse(self.revision, RowBatchRejection::Invalid, -1);
        }
        if batch.from_revision != self.revision {
            return refuse(self.revision, RowBatchRejection::RevisionGap, -1);
        }
        if batch.revision <= batch.from_revision {
            return refuse(self.revision, RowBatchRejection::Invalid, -1);
        }

        let mut work = BatchWork::new(&self.rows, &self.positions);
        for (index, op) in batch.ops.into_iter().enumerate() {
            let res = match op {
                RowOpInput::Invalid => Err(RowBatchRejection::Invalid),
                RowOpInput::Valid(op) => work.apply_op(op),
            };
            if let Err(reason) = res {
                let op_index = i32::try_from(index).unwrap_or(i32::MAX);
                return refuse(self.revision, reason, op_index);
            }
        }

        let commit = work.into_owned_commit();
        let from_revision = self.revision;
        let to_revision = batch.revision;
        let applied = commit.apply(self, from_revision, to_revision);
        FeedApplyOutcome::Applied { batch: applied }
    }
}

/// Zero-copy staged pure-suffix append for an uncloned row on the `Overlay` fast path.
struct StagedAppend {
    base: u64,
    units: u64,
    suffix: String,
}

/// Owned backing extracted from `BatchWork` so the immutable borrow on `FeedReducer`
/// ends before `FeedReducer` is mutated in `OwnedBatchCommit::apply`.
enum OwnedBacking {
    Overlay {
        overrides: HashMap<usize, HeldRow>,
        staged_appends: HashMap<(usize, TextLaneName), StagedAppend>,
    },
    Linked(LinkedRows),
    ResetFlat {
        rows: Vec<HeldRow>,
        positions: HashMap<String, usize>,
    },
}

struct OwnedBatchCommit {
    backing: OwnedBacking,
    structural: bool,
    reset: bool,
    removed_during_batch: HashSet<String>,
    updated: HashSet<String>,
    text_touches: HashMap<(String, TextLaneName), LaneTouch>,
}

/// Transactional working state for a single batch. Mutates `FeedReducer` only on `commit`.
enum WorkingBacking<'a> {
    /// Non-structural fast path: reads base `FeedReducer` rows, stores only touched overrides and
    /// zero-copy pure-suffix staged appends (committed in place without cloning the existing prefix).
    Overlay {
        base_rows: &'a [HeldRow],
        base_positions: &'a HashMap<String, usize>,
        overrides: HashMap<usize, HeldRow>,
        staged_appends: HashMap<(usize, TextLaneName), StagedAppend>,
    },
    /// Structural path: lazy index-arena doubly-linked list.
    Linked(LinkedRows),
    /// Post-`resetWindow` flat buffer (becomes `Linked` again if followed by `insert`/`remove`).
    ResetFlat {
        rows: Vec<HeldRow>,
        positions: HashMap<String, usize>,
    },
}

fn apply_staged_to_row(held: &mut HeldRow, lane: TextLaneName, staged: StagedAppend) {
    match lane {
        TextLaneName::Text => {
            let target = held
                .row
                .text
                .get_or_insert_with(|| TextLane::new(staged.base, String::new()));
            target.base = staged.base;
            target.value.push_str(&staged.suffix);
            held.text_units = staged.units;
        }
        TextLaneName::Output => {
            let target = held
                .row
                .output
                .get_or_insert_with(|| TextLane::new(staged.base, String::new()));
            target.base = staged.base;
            target.value.push_str(&staged.suffix);
            held.output_units = staged.units;
        }
    }
}
