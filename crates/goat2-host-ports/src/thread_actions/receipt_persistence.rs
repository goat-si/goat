//! Blocking soft-delete receipt persistence and recovery validation.

use super::*;

pub fn persist_delete_snapshot(
    data_dir: std::path::PathBuf,
    snapshot_dir: std::path::PathBuf,
    thread_id_str: String,
    card_clone: ThreadCard,
    events: Vec<LogEvent>,
    receipt_clone: ThreadDeleteReceipt,
    deleted_ms: i64,
) -> Result<(), String> {
    let snapshot_write = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&snapshot_dir)?;
        let thread_store_dir = data_dir.join("threads").join(&thread_id_str);
        if thread_store_dir.is_dir() {
            copy_dir_recursive(&thread_store_dir, &snapshot_dir.join("thread-files"))?;
        }
        let bundle = ThreadRestoreBundle {
            version: RESTORE_BUNDLE_VERSION,
            card: card_clone,
            events,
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

/// Caller holds RECEIPTS_LOCK through its subsequent host cleanup.
pub fn purge_delete_receipt_locked(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
    receipt_id: &str,
) -> Result<(), Refusal> {
    reconcile_delete_receipts_locked(data_dir, store, cell_journals).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not reconcile delete receipts: {err}"),
        )
    })?;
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
    })?;
    Ok(())
}

pub fn read_recovery_bundle(
    data_dir: &Path,
    receipt: &ThreadDeleteReceipt,
    receipt_id: &str,
) -> Result<(std::path::PathBuf, ThreadRestoreBundle), Refusal> {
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

/// Caller holds RECEIPTS_LOCK.
pub fn list_delete_receipts_locked(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
) -> Result<Vec<ThreadDeleteReceipt>, Refusal> {
    reconcile_delete_receipts_locked(data_dir, store, cell_journals).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not reconcile delete receipts: {err}"),
        )
    })?;
    let now = now_ms();
    prune_expired_delete_receipts(data_dir, now).map_err(|err| {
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
