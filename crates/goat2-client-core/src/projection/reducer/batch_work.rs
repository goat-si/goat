//! Transactional batch staging (BatchWork) for [super::FeedReducer].

use super::{
    HeldRow, LaneTouch, LinkedRows, OwnedBacking, OwnedBatchCommit, StagedAppend, WorkingBacking,
    apply_staged_to_row,
};
use crate::cursor::{byte_at_unit, utf16_len};
use crate::projection::row::{MAX_SAFE_INTEGER, RowBatchRejection, RowOp, TextLane, TextLaneName};
use std::collections::{HashMap, HashSet};

pub(super) struct BatchWork<'a> {
    backing: WorkingBacking<'a>,
    structural: bool,
    reset: bool,
    removed_during_batch: HashSet<String>,
    updated: HashSet<String>,
    text_touches: HashMap<(String, TextLaneName), LaneTouch>,
}

impl<'a> BatchWork<'a> {
    pub(super) fn new(
        base_rows: &'a [HeldRow],
        base_positions: &'a HashMap<String, usize>,
    ) -> Self {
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

    pub(super) fn apply_op(&mut self, op: RowOp) -> Result<(), RowBatchRejection> {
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

    pub(super) fn into_owned_commit(self) -> OwnedBatchCommit {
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
