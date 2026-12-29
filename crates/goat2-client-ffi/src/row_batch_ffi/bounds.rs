//! Pre-lock hard payload bounds validation for `FeedReducerHandle` and `RowProjectorHandle`.

use crate::error::ClientCoreError;
use goat2_client_core::projection::{
    FeedEntry, FeedRow, RowBatchInput, RowBody, RowOp, RowOpInput, TextLane,
    row_fields_payload_metrics, row_payload_metrics,
};
use goat2_client_core::{Change, ChangeBatch, IndexNotifications, StreamScope};

use super::types::RowProjectorError;
use super::{
    MAX_NESTED_ITEMS_PER_ROW, MAX_REMOVE_IDS_PER_OP, MAX_ROW_BATCH_BYTES, MAX_ROW_BATCH_OPS,
    MAX_ROW_BATCH_ROWS,
};

fn check_row_fields_bounds(
    id: &str,
    body: &RowBody,
    text: Option<&TextLane>,
    output: Option<&TextLane>,
    total_rows: &mut usize,
    total_bytes: &mut usize,
) -> Result<(), ClientCoreError> {
    *total_rows = total_rows.saturating_add(1);
    if *total_rows > MAX_ROW_BATCH_ROWS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_rows as u64,
            max: MAX_ROW_BATCH_ROWS as u64,
        });
    }
    let (bytes, nested) = row_fields_payload_metrics(id, body, text, output);
    if nested > MAX_NESTED_ITEMS_PER_ROW {
        return Err(ClientCoreError::BatchTooLarge {
            frames: nested as u64,
            max: MAX_NESTED_ITEMS_PER_ROW as u64,
        });
    }
    *total_bytes = total_bytes.saturating_add(bytes);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_bytes as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    Ok(())
}

fn check_row_bounds(
    row: &FeedRow,
    total_rows: &mut usize,
    total_bytes: &mut usize,
) -> Result<(), ClientCoreError> {
    *total_rows = total_rows.saturating_add(1);
    if *total_rows > MAX_ROW_BATCH_ROWS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_rows as u64,
            max: MAX_ROW_BATCH_ROWS as u64,
        });
    }
    let (bytes, nested) = row_payload_metrics(row);
    if nested > MAX_NESTED_ITEMS_PER_ROW {
        return Err(ClientCoreError::BatchTooLarge {
            frames: nested as u64,
            max: MAX_NESTED_ITEMS_PER_ROW as u64,
        });
    }
    *total_bytes = total_bytes.saturating_add(bytes);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_bytes as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    Ok(())
}

pub(super) fn check_batch_input_bounds(batch: &RowBatchInput) -> Result<(), ClientCoreError> {
    if batch.ops.len() > MAX_ROW_BATCH_OPS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: batch.ops.len() as u64,
            max: MAX_ROW_BATCH_OPS as u64,
        });
    }
    let mut total_rows = 0usize;
    let mut total_bytes = 0usize;
    for op in &batch.ops {
        let RowOpInput::Valid(op) = op else {
            continue;
        };
        match op {
            RowOp::Insert { after_id, rows } => {
                total_bytes = total_bytes.saturating_add(after_id.as_ref().map_or(0, String::len));
                if total_bytes > MAX_ROW_BATCH_BYTES {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: total_bytes as u64,
                        max: MAX_ROW_BATCH_BYTES as u64,
                    });
                }
                for row in rows {
                    check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
                }
            }
            RowOp::ResetWindow { rows } => {
                for row in rows {
                    check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
                }
            }
            RowOp::UpdateItem { row } => {
                check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
            }
            RowOp::AppendText { id, text, .. } | RowOp::ReplaceText { id, text, .. } => {
                total_bytes = total_bytes
                    .saturating_add(id.len())
                    .saturating_add(text.len());
                if total_bytes > MAX_ROW_BATCH_BYTES {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: total_bytes as u64,
                        max: MAX_ROW_BATCH_BYTES as u64,
                    });
                }
            }
            RowOp::Remove { ids } => {
                if ids.len() > MAX_REMOVE_IDS_PER_OP {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: ids.len() as u64,
                        max: MAX_REMOVE_IDS_PER_OP as u64,
                    });
                }
                for id in ids {
                    total_bytes = total_bytes.saturating_add(id.len());
                    if total_bytes > MAX_ROW_BATCH_BYTES {
                        return Err(ClientCoreError::BatchTooLarge {
                            frames: total_bytes as u64,
                            max: MAX_ROW_BATCH_BYTES as u64,
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn check_entries_bounds(entries: &[FeedEntry]) -> Result<(), RowProjectorError> {
    if entries.len() > MAX_ROW_BATCH_ROWS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "entries {} exceeds max {}",
                entries.len(),
                MAX_ROW_BATCH_ROWS
            ),
        });
    }
    let mut total_rows = 0usize;
    let mut total_bytes = 0usize;
    for entry in entries {
        match entry {
            FeedEntry::Row(row) => {
                check_row_fields_bounds(
                    &row.key,
                    &row.body,
                    row.text.as_ref(),
                    row.output.as_ref(),
                    &mut total_rows,
                    &mut total_bytes,
                )?;
                if let Some(live) = &row.live {
                    total_bytes = total_bytes
                        .saturating_add(live.source_thread.len())
                        .saturating_add(live.item_id.len())
                        .saturating_add(live.run_id.as_ref().map_or(0, String::len));
                }
            }
            FeedEntry::ChildCards {
                parent_thread_id,
                steer_label,
            } => {
                total_bytes = total_bytes
                    .saturating_add(parent_thread_id.len())
                    .saturating_add(steer_label.as_ref().map_or(0, String::len));
            }
            FeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            } => {
                total_bytes = total_bytes
                    .saturating_add(parent_thread_id.len())
                    .saturating_add(thread_id.len())
                    .saturating_add(node_id.as_ref().map_or(0, String::len))
                    .saturating_add(steer_label.as_ref().map_or(0, String::len));
            }
            FeedEntry::FollowedThreads {
                bot_id,
                titles,
                fallback_title,
            } => {
                if titles.len() > MAX_ROW_BATCH_ROWS {
                    return Err(RowProjectorError::BatchTooLarge {
                        reason: format!(
                            "follow titles {} exceeds max {}",
                            titles.len(),
                            MAX_ROW_BATCH_ROWS
                        ),
                    });
                }
                total_bytes = total_bytes
                    .saturating_add(bot_id.len())
                    .saturating_add(fallback_title.len());
                for t in titles {
                    total_bytes = total_bytes
                        .saturating_add(t.environment_id.len())
                        .saturating_add(t.thread_id.len())
                        .saturating_add(t.title.len());
                }
            }
        }
        if total_bytes > MAX_ROW_BATCH_BYTES {
            return Err(RowProjectorError::BatchTooLarge {
                reason: format!(
                    "entries payload {} exceeds max {}",
                    total_bytes, MAX_ROW_BATCH_BYTES
                ),
            });
        }
    }
    Ok(())
}

fn check_scope_bytes(
    scope: &StreamScope,
    total_bytes: &mut usize,
) -> Result<(), RowProjectorError> {
    let added = match scope {
        StreamScope::Thread { key } => key
            .environment_id
            .len()
            .saturating_add(key.machine_id.as_ref().map_or(0, String::len))
            .saturating_add(key.thread_id.len()),
        StreamScope::GoatBot {
            environment_id,
            machine_id,
            bot_id,
            ..
        } => environment_id
            .len()
            .saturating_add(machine_id.as_ref().map_or(0, String::len))
            .saturating_add(bot_id.len()),
    };
    *total_bytes = total_bytes.saturating_add(added);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "projector input bytes {} exceeds max {}",
                *total_bytes, MAX_ROW_BATCH_BYTES
            ),
        });
    }
    Ok(())
}

pub(super) fn check_change_batch_bounds(batch: &ChangeBatch) -> Result<(), RowProjectorError> {
    if batch.changes.len() > MAX_ROW_BATCH_OPS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "change batch len {} exceeds max {}",
                batch.changes.len(),
                MAX_ROW_BATCH_OPS
            ),
        });
    }
    let mut total_bytes = 0usize;
    for change in &batch.changes {
        check_scope_bytes(change.scope(), &mut total_bytes)?;
        let extra = match change {
            Change::TextAppended {
                item, kind, text, ..
            }
            | Change::TextReplaced {
                item, kind, text, ..
            } => {
                let kind_bytes = match kind {
                    goat2_client_core::StreamKind::Other { name } => name.len(),
                    _ => 0,
                };
                item.source_thread
                    .len()
                    .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                    .saturating_add(item.item_id.len())
                    .saturating_add(kind_bytes)
                    .saturating_add(text.len())
            }
            Change::ResyncNeeded { item, .. } | Change::ItemCleared { item, .. } => item
                .source_thread
                .len()
                .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                .saturating_add(item.item_id.len()),
            Change::ToolOutputFinished {
                item,
                finished_run_id,
                ..
            } => item
                .source_thread
                .len()
                .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                .saturating_add(item.item_id.len())
                .saturating_add(finished_run_id.len()),
            Change::SourceReset { source_thread, .. } => source_thread.len(),
            Change::ScopeRemoved { .. } => 0,
        };
        total_bytes = total_bytes.saturating_add(extra);
        if total_bytes > MAX_ROW_BATCH_BYTES {
            return Err(RowProjectorError::BatchTooLarge {
                reason: format!(
                    "change batch bytes {} exceeds max {}",
                    total_bytes, MAX_ROW_BATCH_BYTES
                ),
            });
        }
    }
    Ok(())
}

pub(super) fn check_index_notifications_bounds(
    notifications: &IndexNotifications,
) -> Result<(), RowProjectorError> {
    let total_items = notifications
        .child_lists
        .len()
        .saturating_add(notifications.bots.len())
        .saturating_add(notifications.followed_threads.len());
    if total_items > MAX_ROW_BATCH_OPS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "index notifications count {} exceeds max {}",
                total_items, MAX_ROW_BATCH_OPS
            ),
        });
    }
    let mut total_bytes = 0usize;
    for s in &notifications.child_lists {
        total_bytes = total_bytes.saturating_add(s.len());
    }
    for s in &notifications.bots {
        total_bytes = total_bytes.saturating_add(s.len());
    }
    for key in &notifications.followed_threads {
        total_bytes = total_bytes
            .saturating_add(key.environment_id.len())
            .saturating_add(key.thread_id.len());
    }
    if total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "index notifications bytes {} exceeds max {}",
                total_bytes, MAX_ROW_BATCH_BYTES
            ),
        });
    }
    Ok(())
}
