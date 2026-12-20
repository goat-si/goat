//! Pure filesystem helpers for purging and peeking soft-delete recovery receipts.
//! Extracted from `goat2-host-core/src/thread_actions` so host-core stays below its
//! line budget while keeping receipt I/O beside the ledger primitives in `goat2-host-ports`.

use std::path::Path;

use goat2_contracts::BotId;

use super::{
    RECEIPTS_LOCK, RESTORE_BUNDLE_FILE, ThreadRestoreBundle, is_bot_chat_tab_bundle,
    is_receipt_expired, is_receipt_op_active, now_ms, read_delete_receipts, refuse,
    remove_snapshot_checked, validate_snapshot_dir, write_delete_receipts,
};
use crate::api::{Reason, Refusal};

/// Permanently removes a soft-delete recovery receipt and every sibling snapshot for the
/// same thread from `data_dir`. Caller must hold [`RECEIPTS_LOCK`] and have reconciled the
/// host's receipt ledger beforehand.
pub fn purge_delete_receipt_locked(data_dir: &Path, receipt_id: &str) -> Result<(), Refusal> {
    let now = now_ms();
    let receipts = read_delete_receipts(data_dir).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not read delete receipts: {err}"),
        )
    })?;
    let Some(pos) = receipts.iter().position(|r| r.receipt_id == receipt_id) else {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("Delete receipt \"{receipt_id}\" was not found."),
        ));
    };
    if receipts[pos].delete_in_progress
        || receipts[pos].restore_in_progress
        || is_receipt_op_active(receipt_id)
    {
        return Err(refuse(format!(
            "Delete receipt \"{receipt_id}\" has an operation currently in progress."
        )));
    }
    if receipts[pos].restored_at.is_some() {
        return Err(refuse(format!(
            "Delete receipt \"{receipt_id}\" has already been restored."
        )));
    }
    let target_thread_id = receipts[pos].thread_id.clone();

    // Refuse if any sibling receipt for the same thread is currently in an active delete or
    // restore transaction, so purge never races an in-flight operation.
    if receipts.iter().enumerate().any(|(idx, item)| {
        idx != pos
            && item.thread_id == target_thread_id
            && (item.delete_in_progress
                || item.restore_in_progress
                || is_receipt_op_active(&item.receipt_id))
    }) {
        return Err(refuse(format!(
            "Another delete or restore is currently in progress for thread {target_thread_id}."
        )));
    }

    // Fail-closed remove snapshots for EVERY sibling receipt belonging to the same thread
    // FIRST (restored, expired, interrupted-delete, or duplicate active), then remove and
    // verify the target snapshot itself, BEFORE updating the ledger. That way permanent
    // deletion never reports success while any copy of the conversation remains on disk,
    // and a failure on an older copy leaves the target receipt intact for retry.
    for (idx, item) in receipts.iter().enumerate() {
        if idx != pos && item.thread_id == target_thread_id {
            remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id)?;
        }
    }
    remove_snapshot_checked(data_dir, &receipts[pos].snapshot_dir, receipt_id)?;

    let mut kept = Vec::with_capacity(receipts.len().saturating_sub(1));
    for (idx, mut item) in receipts.into_iter().enumerate() {
        if idx == pos || item.thread_id == target_thread_id {
            // Target and all sibling snapshots for this permanently deleted thread are now
            // confirmed removed above; drop their ledger entries too.
            continue;
        }
        if is_receipt_expired(&item, now) {
            if remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id).is_err() {
                kept.push(item);
            }
        } else if item.restored_at.is_some() && !item.snapshot_purged {
            if remove_snapshot_checked(data_dir, &item.snapshot_dir, &item.receipt_id).is_ok() {
                item.snapshot_purged = true;
            }
            kept.push(item);
        } else {
            kept.push(item);
        }
    }
    write_delete_receipts(data_dir, &kept).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not update delete receipts: {err}"),
        )
    })
}

/// Reads the persisted [`ThreadRestoreBundle`] for `receipt_id` under [`RECEIPTS_LOCK`]
/// without mutating the ledger.
pub fn peek_restore_bundle(data_dir: &Path, receipt_id: &str) -> Option<ThreadRestoreBundle> {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let receipts = read_delete_receipts(data_dir).ok()?;
    let receipt = receipts.iter().find(|r| r.receipt_id == receipt_id)?;
    let snapshot_dir = validate_snapshot_dir(data_dir, &receipt.snapshot_dir).ok()?;
    let bundle_path = snapshot_dir.join(RESTORE_BUNDLE_FILE);
    let real_bundle = std::fs::canonicalize(&bundle_path).ok()?;
    if !real_bundle.starts_with(&snapshot_dir) {
        return None;
    }
    let bytes = std::fs::read(&real_bundle).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Best-effort read of the bot owning a soft-deleted bot chat-tab receipt so
/// `Host::restore_deleted_thread` can acquire `lock_bot_lifecycle` before touching the store.
pub fn peek_restore_bot_id(data_dir: &Path, receipt_id: &str) -> Option<BotId> {
    let bundle = peek_restore_bundle(data_dir, receipt_id)?;
    is_bot_chat_tab_bundle(&bundle)
        .then_some(bundle.card.bot_id)
        .flatten()
}
