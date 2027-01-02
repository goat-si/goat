//! Batch commit and O(N log N) reset LIS edit script computation for [super::FeedReducer].

use super::{FeedReducer, HeldRow, LaneTouch, OwnedBacking, OwnedBatchCommit, apply_staged_to_row};
use crate::projection::longest_increasing_indices;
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
            let mut text_entries: Vec<(usize, u8, String, TextLaneName, LaneTouch)> = Vec::new();
            for (id, [text_touch, output_touch]) in self.text_touches {
                if updated_set.contains(id.as_str()) {
                    continue;
                }
                let Some(&pos) = reducer.positions.get(&id) else {
                    continue;
                };
                match (text_touch, output_touch) {
                    (Some(t), Some(o)) => {
                        text_entries.push((pos, 0, id.clone(), TextLaneName::Text, t));
                        text_entries.push((pos, 1, id, TextLaneName::Output, o));
                    }
                    (Some(t), None) => {
                        text_entries.push((pos, 0, id, TextLaneName::Text, t));
                    }
                    (None, Some(o)) => {
                        text_entries.push((pos, 1, id, TextLaneName::Output, o));
                    }
                    (None, None) => {}
                }
            }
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
                compute_reset_commands(old_rows, &reducer.rows, &reducer.positions, prepended);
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
            } else if let Some([text_touch, output_touch]) = self.text_touches.remove(id.as_str()) {
                for (lane, touch) in [
                    (TextLaneName::Text, text_touch),
                    (TextLaneName::Output, output_touch),
                ] {
                    let Some(touch) = touch else {
                        continue;
                    };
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

        let mut removed = Vec::new();
        let mut removed_positions_desc = Vec::new();
        for (old_pos, old_held) in old_rows.into_iter().enumerate() {
            let id = old_held.row.id;
            if !reducer.positions.contains_key(&id) {
                removed.push(id);
                removed_positions_desc.push(old_pos as u32);
            } else if self.removed_during_batch.contains(&id) {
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
    mut old_rows: Vec<HeldRow>,
    new_rows: &[HeldRow],
    new_positions: &HashMap<String, usize>,
    prepended: bool,
) -> FeedViewCommands {
    let mut reset_forgotten_ids = Vec::new();
    let mut reset_kind_changed_ids = Vec::new();
    // Pairs of (old_pos, new_pos) for rows surviving with the same FeedRowKind.
    let mut surviving_same_kind: Vec<(usize, usize)> = Vec::new();

    for (old_pos, old_held) in old_rows.iter_mut().enumerate() {
        match new_positions.get(&old_held.row.id) {
            None => {
                reset_forgotten_ids.push(std::mem::take(&mut old_held.row.id));
            }
            Some(&new_pos) => {
                let old_kind: FeedRowKind = old_held.row.kind();
                let new_kind: FeedRowKind = new_rows[new_pos].row.kind();
                if old_kind != new_kind {
                    let id = std::mem::take(&mut old_held.row.id);
                    reset_forgotten_ids.push(id.clone());
                    reset_kind_changed_ids.push(id);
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
        let lis_indices = longest_increasing_indices(&surviving_same_kind, |&(_, new_pos)| new_pos);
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
