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

use super::row::{
    FeedAppliedBatch, FeedApplyOutcome, FeedRow, FeedRowKind, FeedViewCommands, MAX_SAFE_INTEGER,
    RowBatch, RowBatchDiff, RowBatchInput, RowBatchRejection, RowOp, RowOpInput, RowPosition,
    TextLane, TextLaneDelta, TextLaneName, TextLaneUpdate,
};
use crate::cursor::{byte_at_unit, utf16_len};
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

struct BatchWork<'a> {
    backing: WorkingBacking<'a>,
    structural: bool,
    reset: bool,
    removed_during_batch: HashSet<String>,
    updated: HashSet<String>,
    text_touches: HashMap<(String, TextLaneName), LaneTouch>,
}

impl<'a> BatchWork<'a> {
    fn new(base_rows: &'a [HeldRow], base_positions: &'a HashMap<String, usize>) -> Self {
        Self {
            backing: WorkingBacking::Overlay {
                base_rows,
                base_positions,
                overrides: HashMap::new(),
                staged_appends: HashMap::new(),
            },
            structural: false,
            reset: false,
            removed_during_batch: HashSet::new(),
            updated: HashSet::new(),
            text_touches: HashMap::new(),
        }
    }

    fn contains(&self, id: &str) -> bool {
        match &self.backing {
            WorkingBacking::Overlay { base_positions, .. } => base_positions.contains_key(id),
            WorkingBacking::Linked(linked) => linked.contains(id),
            WorkingBacking::ResetFlat { positions, .. } => positions.contains_key(id),
        }
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut HeldRow> {
        match &mut self.backing {
            WorkingBacking::Overlay {
                base_rows,
                base_positions,
                overrides,
                staged_appends,
            } => {
                let &idx = base_positions.get(id)?;
                let held = overrides
                    .entry(idx)
                    .or_insert_with(|| base_rows[idx].clone());
                if let Some(staged) = staged_appends.remove(&(idx, TextLaneName::Text)) {
                    apply_staged_to_row(held, TextLaneName::Text, staged);
                }
                if let Some(staged) = staged_appends.remove(&(idx, TextLaneName::Output)) {
                    apply_staged_to_row(held, TextLaneName::Output, staged);
                }
                Some(held)
            }
            WorkingBacking::Linked(linked) => linked.get_mut(id),
            WorkingBacking::ResetFlat { rows, positions } => {
                let &idx = positions.get(id)?;
                Some(&mut rows[idx])
            }
        }
    }

    fn ensure_linked(&mut self) -> &mut LinkedRows {
        if !matches!(self.backing, WorkingBacking::Linked(_)) {
            let owned_rows = match std::mem::replace(
                &mut self.backing,
                WorkingBacking::ResetFlat {
                    rows: Vec::new(),
                    positions: HashMap::new(),
                },
            ) {
                WorkingBacking::Overlay {
                    base_rows,
                    mut overrides,
                    mut staged_appends,
                    ..
                } => {
                    let mut out: Vec<HeldRow> = base_rows
                        .iter()
                        .enumerate()
                        .map(|(i, r)| overrides.remove(&i).unwrap_or_else(|| r.clone()))
                        .collect();
                    for ((idx, lane), staged) in staged_appends.drain() {
                        if let Some(held) = out.get_mut(idx) {
                            apply_staged_to_row(held, lane, staged);
                        }
                    }
                    out
                }
                WorkingBacking::ResetFlat { rows, .. } => rows,
                WorkingBacking::Linked(_) => unreachable!(),
            };
            self.backing = WorkingBacking::Linked(LinkedRows::from_rows(owned_rows));
        }
        match &mut self.backing {
            WorkingBacking::Linked(linked) => linked,
            _ => unreachable!(),
        }
    }

    fn apply_op(&mut self, op: RowOp) -> Result<(), RowBatchRejection> {
        match op {
            RowOp::Insert { after_id, rows } => {
                let mut incoming = Vec::with_capacity(rows.len());
                for row in rows {
                    row.validate_for_ingress()
                        .map_err(|_| RowBatchRejection::Invalid)?;
                    incoming.push(row);
                }
                let mut seen = HashSet::with_capacity(incoming.len().saturating_mul(2));
                for row in &incoming {
                    if !seen.insert(row.id.as_str()) || self.contains(&row.id) {
                        return Err(RowBatchRejection::DuplicateId);
                    }
                }
                if let Some(anchor) = after_id.as_deref()
                    && !self.contains(anchor)
                {
                    return Err(RowBatchRejection::UnknownId);
                }
                if incoming.is_empty() {
                    return Ok(());
                }
                let linked = self.ensure_linked();
                let mut anchor = match after_id.as_deref() {
                    Some(id) => Some(*linked.by_id.get(id).ok_or(RowBatchRejection::UnknownId)?),
                    None => None,
                };
                for row in incoming {
                    anchor = Some(linked.link_after(HeldRow::new(row), anchor));
                }
                self.structural = true;
                Ok(())
            }
            RowOp::AppendText {
                id,
                lane,
                offset,
                text,
                base,
            } => {
                if offset > MAX_SAFE_INTEGER || base > MAX_SAFE_INTEGER {
                    return Err(RowBatchRejection::Invalid);
                }
                // Zero-copy fast path on Overlay: stage pure suffix appends without cloning the held prefix.
                if let WorkingBacking::Overlay {
                    base_rows,
                    base_positions,
                    overrides,
                    staged_appends,
                } = &mut self.backing
                    && let Some(&idx) = base_positions.get(&id)
                    && !overrides.contains_key(&idx)
                {
                    let base_held = &base_rows[idx];
                    if !base_held.row.kind().has_lane(lane) {
                        return Err(RowBatchRejection::Invalid);
                    }
                    let (held_base, held_units) = match staged_appends.get(&(idx, lane)) {
                        Some(staged) => (staged.base, staged.units),
                        None => match base_held.row.lane(lane) {
                            Some(existing) => (existing.base, base_held.lane_units(lane)),
                            None => (0, 0),
                        },
                    };
                    if held_base.checked_add(held_units) != Some(offset) {
                        return Err(RowBatchRejection::OffsetMismatch);
                    }
                    if base < held_base {
                        return Err(RowBatchRejection::Invalid);
                    }
                    let text_units = utf16_len(&text);
                    let joined_units = held_units
                        .checked_add(text_units)
                        .ok_or(RowBatchRejection::Invalid)?;
                    let drop = base - held_base;
                    if drop > joined_units {
                        return Err(RowBatchRejection::Invalid);
                    }
                    let next_units = joined_units - drop;
                    if base.checked_add(next_units).is_none() {
                        return Err(RowBatchRejection::Invalid);
                    }
                    if drop == 0 {
                        match staged_appends.get_mut(&(idx, lane)) {
                            Some(staged) => {
                                staged.base = base;
                                staged.units = next_units;
                                staged.suffix.push_str(&text);
                            }
                            None => {
                                staged_appends.insert(
                                    (idx, lane),
                                    StagedAppend {
                                        base,
                                        units: next_units,
                                        suffix: text.clone(),
                                    },
                                );
                            }
                        }
                        let key = (id, lane);
                        match self.text_touches.get_mut(&key) {
                            Some(LaneTouch::Appended {
                                text: acc,
                                base: touch_base,
                            }) => {
                                acc.push_str(&text);
                                *touch_base = base;
                            }
                            Some(LaneTouch::Replaced) => {}
                            None => {
                                self.text_touches
                                    .insert(key, LaneTouch::Appended { text, base });
                            }
                        }
                        return Ok(());
                    }
                }
                let held = self.row_mut(&id).ok_or(RowBatchRejection::UnknownId)?;
                if !held.row.kind().has_lane(lane) {
                    return Err(RowBatchRejection::Invalid);
                }
                let (held_base, held_units) = match held.row.lane(lane) {
                    Some(existing) => (existing.base, held.lane_units(lane)),
                    None => (0, 0),
                };
                let expected_offset = held_base.checked_add(held_units);
                if expected_offset != Some(offset) {
                    return Err(RowBatchRejection::OffsetMismatch);
                }
                if base < held_base {
                    return Err(RowBatchRejection::Invalid);
                }
                let text_units = utf16_len(&text);
                let joined_units = held_units
                    .checked_add(text_units)
                    .ok_or(RowBatchRejection::Invalid)?;
                let drop = base - held_base;
                if drop > joined_units {
                    return Err(RowBatchRejection::Invalid);
                }
                let next_units = joined_units - drop;
                if base.checked_add(next_units).is_none() {
                    return Err(RowBatchRejection::Invalid);
                }
                if drop == 0 {
                    // Pure suffix append: mutate in place without re-slicing or cloning the prefix.
                    match lane {
                        TextLaneName::Text => {
                            let target = held
                                .row
                                .text
                                .get_or_insert_with(|| TextLane::new(base, String::new()));
                            target.base = base;
                            target.value.push_str(&text);
                            held.text_units = next_units;
                        }
                        TextLaneName::Output => {
                            let target = held
                                .row
                                .output
                                .get_or_insert_with(|| TextLane::new(base, String::new()));
                            target.base = base;
                            target.value.push_str(&text);
                            held.output_units = next_units;
                        }
                    }
                    let key = (id, lane);
                    match self.text_touches.get_mut(&key) {
                        Some(LaneTouch::Appended {
                            text: acc,
                            base: touch_base,
                        }) => {
                            acc.push_str(&text);
                            *touch_base = base;
                        }
                        Some(LaneTouch::Replaced) => {}
                        None => {
                            self.text_touches
                                .insert(key, LaneTouch::Appended { text, base });
                        }
                    }
                } else {
                    let existing_value = held.row.lane(lane).map_or("", |l| l.value.as_str());
                    let mut joined = String::with_capacity(existing_value.len() + text.len());
                    joined.push_str(existing_value);
                    joined.push_str(&text);
                    let cut = byte_at_unit(&joined, drop).ok_or(RowBatchRejection::Invalid)?;
                    let trimmed = joined[cut..].to_owned();
                    held.set_lane(lane, TextLane::new(base, trimmed), next_units);
                    self.text_touches.insert((id, lane), LaneTouch::Replaced);
                }
                Ok(())
            }
            RowOp::ReplaceText {
                id,
                lane,
                base,
                text,
            } => {
                if base > MAX_SAFE_INTEGER {
                    return Err(RowBatchRejection::Invalid);
                }
                let text_units = utf16_len(&text);
                if base.checked_add(text_units).is_none() {
                    return Err(RowBatchRejection::Invalid);
                }
                let held = self.row_mut(&id).ok_or(RowBatchRejection::UnknownId)?;
                if !held.row.kind().has_lane(lane) {
                    return Err(RowBatchRejection::Invalid);
                }
                held.set_lane(lane, TextLane::new(base, text), text_units);
                self.text_touches.insert((id, lane), LaneTouch::Replaced);
                Ok(())
            }
            RowOp::UpdateItem { mut row } => {
                row.validate_for_ingress()
                    .map_err(|_| RowBatchRejection::Invalid)?;
                let id = row.id.clone();
                let held = self.row_mut(&id).ok_or(RowBatchRejection::UnknownId)?;
                if held.row.kind() != row.kind() {
                    return Err(RowBatchRejection::Invalid);
                }
                let text_units = if let Some(lane) = &row.text {
                    utf16_len(&lane.value)
                } else {
                    row.text = held.row.text.clone();
                    held.text_units
                };
                let output_units = if let Some(lane) = &row.output {
                    utf16_len(&lane.value)
                } else {
                    row.output = held.row.output.clone();
                    held.output_units
                };
                *held = HeldRow {
                    row,
                    text_units,
                    output_units,
                };
                self.updated.insert(id);
                Ok(())
            }
            RowOp::Remove { ids } => {
                let mut seen = HashSet::with_capacity(ids.len().saturating_mul(2));
                for id in &ids {
                    if !seen.insert(id.as_str()) {
                        return Err(RowBatchRejection::Invalid);
                    }
                }
                for id in &ids {
                    if !self.contains(id) {
                        return Err(RowBatchRejection::UnknownId);
                    }
                }
                if ids.is_empty() {
                    return Ok(());
                }
                let linked = self.ensure_linked();
                for id in &ids {
                    linked.unlink(id);
                }
                self.removed_during_batch.extend(ids);
                self.structural = true;
                Ok(())
            }
            RowOp::ResetWindow { rows } => {
                // Validate every incoming row before duplicate-ID detection (exact parity with reducer.ts).
                let mut validated = Vec::with_capacity(rows.len());
                for row in rows {
                    row.validate_for_ingress()
                        .map_err(|_| RowBatchRejection::Invalid)?;
                    validated.push(row);
                }
                let mut incoming = Vec::with_capacity(validated.len());
                let mut positions = HashMap::with_capacity(validated.len().saturating_mul(2));
                for (idx, row) in validated.into_iter().enumerate() {
                    if positions.insert(row.id.clone(), idx).is_some() {
                        return Err(RowBatchRejection::DuplicateId);
                    }
                    incoming.push(HeldRow::new(row));
                }
                self.backing = WorkingBacking::ResetFlat {
                    rows: incoming,
                    positions,
                };
                self.reset = true;
                self.structural = false;
                self.removed_during_batch.clear();
                self.updated.clear();
                self.text_touches.clear();
                Ok(())
            }
        }
    }

    fn into_owned_commit(self) -> OwnedBatchCommit {
        let backing = match self.backing {
            WorkingBacking::Overlay {
                overrides,
                staged_appends,
                ..
            } => OwnedBacking::Overlay {
                overrides,
                staged_appends,
            },
            WorkingBacking::Linked(linked) => OwnedBacking::Linked(linked),
            WorkingBacking::ResetFlat { rows, positions } => {
                OwnedBacking::ResetFlat { rows, positions }
            }
        };
        OwnedBatchCommit {
            backing,
            structural: self.structural,
            reset: self.reset,
            removed_during_batch: self.removed_during_batch,
            updated: self.updated,
            text_touches: self.text_touches,
        }
    }
}

impl OwnedBatchCommit {
    fn apply(
        mut self,
        reducer: &mut FeedReducer,
        from_revision: u64,
        to_revision: u64,
    ) -> FeedAppliedBatch {
        // Non-structural fast path: mutate only touched slots in place, O(touched log touched).
        if !self.reset && !self.structural {
            let (overrides, staged_appends) = match self.backing {
                OwnedBacking::Overlay {
                    overrides,
                    staged_appends,
                } => (overrides, staged_appends),
                _ => unreachable!("non-reset non-structural work always stays in Overlay"),
            };
            for (idx, held) in overrides {
                reducer.rows[idx] = held;
            }
            for ((idx, lane), staged) in staged_appends {
                apply_staged_to_row(&mut reducer.rows[idx], lane, staged);
            }
            reducer.revision = to_revision;

            let mut updated_pairs: Vec<(usize, String)> = self
                .updated
                .into_iter()
                .filter_map(|id| reducer.positions.get(&id).copied().map(|pos| (pos, id)))
                .collect();
            updated_pairs.sort_unstable_by_key(|(pos, _)| *pos);

            let updated_set: HashSet<&str> =
                updated_pairs.iter().map(|(_, id)| id.as_str()).collect();
            let mut text_entries: Vec<(usize, u8, String, TextLaneName, LaneTouch)> = self
                .text_touches
                .into_iter()
                .filter_map(|((id, lane), touch)| {
                    if updated_set.contains(id.as_str()) {
                        return None;
                    }
                    let &pos = reducer.positions.get(&id)?;
                    let lane_ord = match lane {
                        TextLaneName::Text => 0,
                        TextLaneName::Output => 1,
                    };
                    Some((pos, lane_ord, id, lane, touch))
                })
                .collect();
            text_entries.sort_unstable_by_key(|(pos, lane_ord, _, _, _)| (*pos, *lane_ord));

            let mut updated_ids = Vec::with_capacity(updated_pairs.len());
            let mut updated_positions = Vec::with_capacity(updated_pairs.len());
            let mut changed_rows = Vec::with_capacity(updated_pairs.len());
            for (pos, id) in updated_pairs {
                changed_rows.push(reducer.rows[pos].row.clone());
                updated_positions.push(RowPosition {
                    id: id.clone(),
                    position: pos as u32,
                });
                updated_ids.push(id);
            }

            let mut text_keys = Vec::with_capacity(text_entries.len());
            let mut text_updates = Vec::with_capacity(text_entries.len());
            let mut text_deltas = Vec::with_capacity(text_entries.len());
            for (pos, _, id, lane, touch) in text_entries {
                text_keys.push(format!("{id}:{}", lane.as_wire()));
                text_updates.push(TextLaneUpdate {
                    id: id.clone(),
                    lane,
                    position: pos as u32,
                });
                let delta = match touch {
                    LaneTouch::Appended { text, base } => TextLaneDelta::Append {
                        id,
                        lane,
                        position: pos as u32,
                        text,
                        base,
                    },
                    LaneTouch::Replaced => {
                        let (base, value) = match reducer.rows[pos].row.lane(lane) {
                            Some(held_lane) => (held_lane.base, held_lane.value.clone()),
                            None => (0, String::new()),
                        };
                        TextLaneDelta::Replace {
                            id,
                            lane,
                            position: pos as u32,
                            base,
                            value,
                        }
                    }
                };
                text_deltas.push(delta);
            }

            let changes_content_size = !updated_ids.is_empty() || !text_keys.is_empty();
            return FeedAppliedBatch {
                from_revision,
                revision: to_revision,
                diff: RowBatchDiff {
                    reset: false,
                    inserted: Vec::new(),
                    removed: Vec::new(),
                    reloaded: Vec::new(),
                    updated: updated_ids,
                    text: text_keys,
                },
                commands: FeedViewCommands {
                    reset: false,
                    structural: false,
                    updated_positions,
                    text_updates,
                    prepended: false,
                    changes_content_size,
                    ..FeedViewCommands::default()
                },
                reset_rows: Vec::new(),
                ordered_ids: Vec::new(),
                changed_rows,
                text_deltas,
            };
        }

        // Materialize the new row vector + position index for reset or structural batches.
        let (new_rows, new_positions) = match self.backing {
            OwnedBacking::Linked(linked) => {
                let ordered = linked.into_ordered();
                let mut pos = HashMap::with_capacity(ordered.len().saturating_mul(2));
                for (i, held) in ordered.iter().enumerate() {
                    pos.insert(held.row.id.clone(), i);
                }
                (ordered, pos)
            }
            OwnedBacking::ResetFlat { rows, positions } => (rows, positions),
            OwnedBacking::Overlay { .. } => unreachable!("reset/structural never stays Overlay"),
        };

        let old_rows = std::mem::replace(&mut reducer.rows, new_rows);
        let old_positions = std::mem::replace(&mut reducer.positions, new_positions);
        reducer.revision = to_revision;

        let prepended = old_rows
            .first()
            .and_then(|first| reducer.positions.get(&first.row.id))
            .is_some_and(|&pos| pos > 0);

        if self.reset {
            let commands =
                compute_reset_commands(&old_rows, &reducer.rows, &reducer.positions, prepended);
            let reset_rows = reducer.rows.iter().map(|h| h.row.clone()).collect();
            return FeedAppliedBatch {
                from_revision,
                revision: to_revision,
                diff: RowBatchDiff {
                    reset: true,
                    ..RowBatchDiff::default()
                },
                commands,
                reset_rows,
                ordered_ids: Vec::new(),
                changed_rows: Vec::new(),
                text_deltas: Vec::new(),
            };
        }

        // Structural non-reset diff & commands.
        let mut inserted = Vec::new();
        let mut reloaded = Vec::new();
        let mut updated = Vec::new();
        let mut text = Vec::new();
        let mut inserted_positions_asc = Vec::new();
        let mut updated_positions = Vec::new();
        let mut text_updates = Vec::new();
        let mut ordered_ids = Vec::with_capacity(reducer.rows.len());
        let mut changed_rows = Vec::new();
        let mut text_deltas = Vec::new();

        for (pos, held) in reducer.rows.iter().enumerate() {
            let id = &held.row.id;
            ordered_ids.push(id.clone());
            if !old_positions.contains_key(id) {
                inserted.push(id.clone());
                inserted_positions_asc.push(RowPosition {
                    id: id.clone(),
                    position: pos as u32,
                });
                changed_rows.push(held.row.clone());
            } else if self.removed_during_batch.contains(id) {
                reloaded.push(id.clone());
                inserted_positions_asc.push(RowPosition {
                    id: id.clone(),
                    position: pos as u32,
                });
                changed_rows.push(held.row.clone());
            } else if self.updated.contains(id) {
                updated.push(id.clone());
                updated_positions.push(RowPosition {
                    id: id.clone(),
                    position: pos as u32,
                });
                changed_rows.push(held.row.clone());
            } else if !self.text_touches.is_empty() {
                for lane in [TextLaneName::Text, TextLaneName::Output] {
                    if let Some(touch) = self.text_touches.remove(&(id.clone(), lane)) {
                        text.push(format!("{id}:{}", lane.as_wire()));
                        text_updates.push(TextLaneUpdate {
                            id: id.clone(),
                            lane,
                            position: pos as u32,
                        });
                        let delta = match touch {
                            LaneTouch::Appended { text: chunk, base } => TextLaneDelta::Append {
                                id: id.clone(),
                                lane,
                                position: pos as u32,
                                text: chunk,
                                base,
                            },
                            LaneTouch::Replaced => {
                                let (base, value) = match held.row.lane(lane) {
                                    Some(held_lane) => (held_lane.base, held_lane.value.clone()),
                                    None => (0, String::new()),
                                };
                                TextLaneDelta::Replace {
                                    id: id.clone(),
                                    lane,
                                    position: pos as u32,
                                    base,
                                    value,
                                }
                            }
                        };
                        text_deltas.push(delta);
                    }
                }
            }
        }

        let mut removed = Vec::new();
        let mut removed_positions_desc = Vec::new();
        for (old_pos, old_held) in old_rows.iter().enumerate() {
            let id = &old_held.row.id;
            if !reducer.positions.contains_key(id) {
                removed.push(id.clone());
                removed_positions_desc.push(old_pos as u32);
            } else if self.removed_during_batch.contains(id) {
                removed_positions_desc.push(old_pos as u32);
            }
        }
        removed_positions_desc.reverse();

        let changes_content_size = !(inserted.is_empty()
            && removed.is_empty()
            && reloaded.is_empty()
            && updated.is_empty()
            && text.is_empty());

        FeedAppliedBatch {
            from_revision,
            revision: to_revision,
            diff: RowBatchDiff {
                reset: false,
                inserted,
                removed,
                reloaded,
                updated,
                text,
            },
            commands: FeedViewCommands {
                reset: false,
                structural: true,
                removed_positions_desc,
                inserted_positions_asc,
                updated_positions,
                text_updates,
                prepended,
                changes_content_size,
                ..FeedViewCommands::default()
            },
            reset_rows: Vec::new(),
            ordered_ids,
            changed_rows,
            text_deltas,
        }
    }
}

/// Computes exact reset edit commands in O(N log N) using the Longest Increasing Subsequence of
/// surviving same-kind rows so Android RecyclerView never runs main-thread `DiffUtil`.
fn compute_reset_commands(
    old_rows: &[HeldRow],
    new_rows: &[HeldRow],
    new_positions: &HashMap<String, usize>,
    prepended: bool,
) -> FeedViewCommands {
    let mut reset_forgotten_ids = Vec::new();
    let mut reset_kind_changed_ids = Vec::new();
    // Pairs of (old_pos, new_pos) for rows surviving with the same FeedRowKind.
    let mut surviving_same_kind: Vec<(usize, usize)> = Vec::new();

    for (old_pos, old_held) in old_rows.iter().enumerate() {
        let id = &old_held.row.id;
        match new_positions.get(id) {
            None => {
                reset_forgotten_ids.push(id.clone());
            }
            Some(&new_pos) => {
                let old_kind: FeedRowKind = old_held.row.kind();
                let new_kind: FeedRowKind = new_rows[new_pos].row.kind();
                if old_kind != new_kind {
                    reset_forgotten_ids.push(id.clone());
                    reset_kind_changed_ids.push(id.clone());
                } else {
                    surviving_same_kind.push((old_pos, new_pos));
                }
            }
        }
    }

    let kept_same_kind_count = surviving_same_kind.len() as u32;
    let mut reset_removed_positions_desc = Vec::new();
    let mut reset_inserted_positions_asc = Vec::new();
    let mut reset_rebound_positions_asc = Vec::new();

    if kept_same_kind_count > 0 {
        let lis_indices = lis_by_new_pos(&surviving_same_kind);
        let mut keep_old = vec![false; old_rows.len()];
        let mut keep_new: Vec<Option<usize>> = vec![None; new_rows.len()];
        for idx in lis_indices {
            let (old_pos, new_pos) = surviving_same_kind[idx];
            keep_old[old_pos] = true;
            keep_new[new_pos] = Some(old_pos);
        }
        for old_pos in (0..old_rows.len()).rev() {
            if !keep_old[old_pos] {
                reset_removed_positions_desc.push(old_pos as u32);
            }
        }
        for (new_pos, held) in new_rows.iter().enumerate() {
            match keep_new[new_pos] {
                None => {
                    reset_inserted_positions_asc.push(RowPosition {
                        id: held.row.id.clone(),
                        position: new_pos as u32,
                    });
                }
                Some(old_pos) => {
                    if old_rows[old_pos].row != held.row {
                        reset_rebound_positions_asc.push(new_pos as u32);
                    }
                }
            }
        }
    }

    FeedViewCommands {
        reset: true,
        structural: true,
        reset_forgotten_ids,
        reset_kind_changed_ids,
        reset_kept_same_kind_count: kept_same_kind_count,
        reset_removed_positions_desc,
        reset_inserted_positions_asc,
        reset_rebound_positions_asc,
        prepended,
        changes_content_size: true,
        ..FeedViewCommands::default()
    }
}

/// Indices into `pairs` (sorted by `old_pos`) forming a longest strictly increasing subsequence of `new_pos`.
fn lis_by_new_pos(pairs: &[(usize, usize)]) -> Vec<usize> {
    let n = pairs.len();
    if n == 0 {
        return Vec::new();
    }
    let mut tails_val: Vec<usize> = Vec::with_capacity(n);
    let mut tails_idx: Vec<usize> = Vec::with_capacity(n);
    let mut prev = vec![usize::MAX; n];

    for (i, &(_, new_pos)) in pairs.iter().enumerate() {
        let pos = tails_val.partition_point(|&v| v < new_pos);
        if pos > 0 {
            prev[i] = tails_idx[pos - 1];
        }
        if pos == tails_val.len() {
            tails_val.push(new_pos);
            tails_idx.push(i);
        } else {
            tails_val[pos] = new_pos;
            tails_idx[pos] = i;
        }
    }

    let mut out = Vec::with_capacity(tails_idx.len());
    let Some(&last_tail) = tails_idx.last() else {
        return out;
    };
    let mut cursor = last_tail;
    while cursor != usize::MAX {
        out.push(cursor);
        cursor = prev[cursor];
    }
    out.reverse();
    out
}
