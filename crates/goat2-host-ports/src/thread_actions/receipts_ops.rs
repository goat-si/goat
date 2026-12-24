//! Pure filesystem helpers for purging and peeking soft-delete recovery receipts.
//! Extracted from `goat2-host-core/src/thread_actions` so host-core stays below its
//! line budget while keeping receipt I/O beside the ledger primitives in `goat2-host-ports`.

use std::path::{Path, PathBuf};

use goat2_contracts::{BotId, LogEvent, ThreadCard, ThreadId};

use super::{
    RECEIPTS_LOCK, RESTORE_BUNDLE_FILE, RESTORE_BUNDLE_VERSION, ThreadDeleteReceipt,
    ThreadRestoreBundle, copy_thread_dir_held, is_bot_chat_tab_bundle, is_receipt_expired,
    is_receipt_op_active, now_ms, read_delete_receipts, refuse, remove_snapshot_checked,
    validate_snapshot_dir, write_delete_receipts,
};
use crate::api::{Reason, Refusal};

/// Writes a soft-delete recovery snapshot (thread folder + restore bundle) and appends its
/// receipt under [`RECEIPTS_LOCK`], pruning expired or already-restored snapshots in the same pass.
#[allow(clippy::too_many_arguments)] // reason: owns the snapshot fields moved into spawn_blocking
pub fn persist_delete_snapshot(
    store: &dyn crate::store::ThreadStore,
    thread_id: &ThreadId,
    data_dir: PathBuf,
    snapshot_dir: PathBuf,
    card_clone: ThreadCard,
    events: Vec<LogEvent>,
    was_bot_chat_tab: bool,
    receipt_clone: ThreadDeleteReceipt,
    deleted_ms: i64,
) -> Result<(), String> {
    let snapshot_write = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&snapshot_dir)?;
        copy_thread_dir_held(store, thread_id, &data_dir, &snapshot_dir)?;
        let bundle = ThreadRestoreBundle {
            version: RESTORE_BUNDLE_VERSION,
            card: card_clone,
            events,
            was_bot_chat_tab,
        };
        let mut bytes = serde_json::to_vec_pretty(&bundle)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        bytes.push(b'\n');
        std::fs::write(snapshot_dir.join(RESTORE_BUNDLE_FILE), bytes)?;
        Ok(())
    })();
    if let Err(err) = snapshot_write {
        let _ = std::fs::remove_dir_all(&snapshot_dir);
        return Err(format!(
            "could not create soft-delete recovery snapshot: {err}"
        ));
    }

    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let existing = match read_delete_receipts(&data_dir) {
        Ok(receipts) => receipts,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&snapshot_dir);
            return Err(format!("could not read soft-delete receipts: {err}"));
        }
    };
    let mut kept = Vec::with_capacity(existing.len() + 1);
    for mut item in existing {
        if is_receipt_expired(&item, deleted_ms) {
            if remove_snapshot_checked(&data_dir, &item.snapshot_dir, &item.receipt_id).is_err() {
                kept.push(item);
            }
        } else if item.restored_at.is_some() && !item.snapshot_purged {
            if remove_snapshot_checked(&data_dir, &item.snapshot_dir, &item.receipt_id).is_ok() {
                item.snapshot_purged = true;
            }
            kept.push(item);
        } else {
            kept.push(item);
        }
    }
    kept.push(receipt_clone);
    if let Err(err) = write_delete_receipts(&data_dir, &kept) {
        let _ = std::fs::remove_dir_all(&snapshot_dir);
        return Err(format!("could not persist soft-delete receipt: {err}"));
    }
    Ok(())
}

/// Validates snapshot containment inside `<data_dir>/deleted-threads/` and decodes the recovery bundle.
pub fn read_recovery_bundle(
    data_dir: &Path,
    receipt: &ThreadDeleteReceipt,
    receipt_id: &str,
) -> Result<(PathBuf, ThreadRestoreBundle), Refusal> {
    // Enforce strict path containment inside <data_dir>/deleted-threads/ before reading any file.
    let snapshot_dir = validate_snapshot_dir(data_dir, &receipt.snapshot_dir).map_err(|err| {
        Refusal::new(
            Reason::NotAllowed,
            format!("Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {err}"),
        )
    })?;
    let bundle_path = snapshot_dir.join(RESTORE_BUNDLE_FILE);
    if !snapshot_dir.is_dir() || !bundle_path.is_file() {
        return Err(Refusal::new(
            Reason::Internal,
            format!("Recovery snapshot for delete receipt \"{receipt_id}\" is missing."),
        ));
    }
    let real_bundle = std::fs::canonicalize(&bundle_path).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("Could not resolve recovery snapshot bundle for \"{receipt_id}\": {err}"),
        )
    })?;
    if !real_bundle.starts_with(&snapshot_dir) {
        return Err(Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot bundle for delete receipt \"{receipt_id}\" escapes its snapshot directory."
            ),
        ));
    }

    let bundle_bytes = std::fs::read(&real_bundle).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("Could not read recovery snapshot for \"{receipt_id}\": {err}"),
        )
    })?;
    let bundle: ThreadRestoreBundle = serde_json::from_slice(&bundle_bytes).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("Recovery snapshot for \"{receipt_id}\" is corrupted: {err}"),
        )
    })?;
    if bundle.version != RESTORE_BUNDLE_VERSION {
        return Err(Refusal::new(
            Reason::Internal,
            format!(
                "Unsupported recovery snapshot version {} for \"{receipt_id}\".",
                bundle.version
            ),
        ));
    }

    Ok((snapshot_dir, bundle))
}

/// Clears `delete_in_progress` on `receipt_id` once the live thread card is removed from the store.
pub fn finalize_delete_receipt(data_dir: &Path, receipt_id: &str) {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Ok(mut receipts) = read_delete_receipts(data_dir) {
        let mut updated = false;
        for item in &mut receipts {
            if item.receipt_id == receipt_id && item.delete_in_progress {
                item.delete_in_progress = false;
                updated = true;
            }
        }
        if updated {
            let _ = write_delete_receipts(data_dir, &receipts);
        }
    }
}

/// Removes an uncommitted soft-delete receipt and its snapshot directory on delete rollback.
pub fn rollback_delete_receipt(
    data_dir: &Path,
    receipt_id: &str,
    snapshot_dir: &str,
    remove_snapshot_on_ledger_error: bool,
) {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let ledger_updated = match read_delete_receipts(data_dir) {
        Ok(mut receipts) => {
            receipts.retain(|r| r.receipt_id != receipt_id);
            write_delete_receipts(data_dir, &receipts).is_ok()
        }
        Err(read_err) => {
            if remove_snapshot_on_ledger_error {
                tracing::warn!(
                    %read_err,
                    "could not read delete receipts during delete rollback"
                );
            }
            false
        }
    };
    if (ledger_updated || remove_snapshot_on_ledger_error)
        && let Err(rm_err) = remove_snapshot_checked(data_dir, snapshot_dir, receipt_id)
    {
        tracing::warn!(
            receipt_id = %receipt_id,
            reason = %rm_err.message,
            "could not remove rollback snapshot directory"
        );
    }
}

/// Prunes expired receipts and returns all live, non-expired, finalized receipts.
/// Caller must hold [`RECEIPTS_LOCK`] and have reconciled the receipt ledger beforehand.
pub fn prune_and_read_delete_receipts_locked(
    data_dir: &Path,
) -> Result<Vec<ThreadDeleteReceipt>, Refusal> {
    let now = now_ms();
    super::prune_expired_delete_receipts(data_dir, now).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not prune delete receipts: {err}"),
        )
    })?;
    read_delete_receipts(data_dir)
        .map(|receipts| {
            receipts
                .into_iter()
                .filter(|r| !is_receipt_expired(r, now) && !r.delete_in_progress)
                .collect()
        })
        .map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not read delete receipts: {err}"),
            )
        })
}

/// Removes the recovery copies of `receipt_ids` and their receipts, for a confirmed connector
/// disconnect: the conversations can then no longer be restored. A receipt that is already gone is
/// done. One whose delete or restore is running is an error, and the caller tries again.
pub fn drop_recovery_copies(data_dir: &Path, receipt_ids: &[String]) -> Result<(), String> {
    if receipt_ids.is_empty() {
        return Ok(());
    }
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let receipts = read_delete_receipts(data_dir).map_err(|e| format!("delete receipts: {e}"))?;
    let (drop, kept): (Vec<_>, Vec<_>) = receipts
        .into_iter()
        .partition(|receipt| receipt_ids.contains(&receipt.receipt_id));
    for receipt in &drop {
        if is_receipt_op_active(&receipt.receipt_id) {
            return Err("a deleted conversation is being restored".to_owned());
        }
        if !receipt.snapshot_purged {
            remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id)
                .map_err(|refusal| refusal.message)?;
        }
    }
    write_delete_receipts(data_dir, &kept).map_err(|e| format!("delete receipts: {e}"))
}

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
