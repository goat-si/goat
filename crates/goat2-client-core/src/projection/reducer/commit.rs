//! Batch commit and O(N log N) reset LIS edit script computation for [super::FeedReducer].

use super::{FeedReducer, HeldRow, LaneTouch, OwnedBacking, OwnedBatchCommit, apply_staged_to_row};
use crate::projection::row::{
    FeedAppliedBatch, FeedRowKind, FeedViewCommands, RowBatchDiff, RowPosition, TextLaneDelta,
    TextLaneName, TextLaneUpdate,
};
use std::collections::{HashMap, HashSet};

impl OwnedBatchCommit {
    pub(super) fn apply(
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
