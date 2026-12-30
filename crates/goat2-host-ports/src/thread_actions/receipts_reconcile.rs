//! Expiration pruning and crash-recovery reconciliation for soft-delete recovery receipts.

use std::path::Path;

use goat2_contracts::ThreadId;

use super::receipts::{ReceiptSweepOutcome, sweep_receipt_snapshot};
use super::{
    RECEIPTS_LOCK, bundle_restored_bot_tab, format_ms, is_receipt_op_active, now_ms,
    read_delete_receipts, remove_snapshot_checked, write_delete_receipts,
};

/// Prunes expired soft-delete recovery receipts past `expires_at` ONLY after confirming their
/// snapshot folders are removed, and retries cleanup of any restored receipts whose snapshots
/// were not yet confirmed purged. Any receipt whose snapshot cannot be removed is retained in
/// the ledger so later sweeps retry until removal succeeds.
pub fn prune_expired_delete_receipts(data_dir: &Path, now_ms: i64) -> std::io::Result<usize> {
    let receipts = read_delete_receipts(data_dir)?;
    if receipts.is_empty() {
        return Ok(0);
    }
    let mut kept = Vec::with_capacity(receipts.len());
    let mut pruned = 0usize;
    let mut changed = false;
    for receipt in receipts {
        match sweep_receipt_snapshot(data_dir, receipt, now_ms, true) {
            ReceiptSweepOutcome::Pruned => {
                pruned += 1;
                changed = true;
            }
            ReceiptSweepOutcome::Keep(updated) => {
                changed = true;
                kept.push(updated);
            }
            ReceiptSweepOutcome::RetainUnchanged(unchanged) => {
                kept.push(unchanged);
            }
        }
    }
    if changed {
        write_delete_receipts(data_dir, &kept)?;
    }
    Ok(pruned)
}

/// Reconciles durable delete/restore intents and retired-snapshot cleanup records against the
/// live store for any receipt that does NOT have an active in-process operation guard in
/// `ACTIVE_RECEIPT_OPS`.
///
/// Active in-flight delete/restore transactions hold an `ActiveReceiptGuard` until they finish
/// (including finalization/rollback), so runtime callers never mistake a live operation for a
/// crashed one, while any durable intent left behind after a crash or transient finalization
/// write error reconciles immediately once the guard is gone.
pub fn reconcile_delete_receipts_locked(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
) -> std::io::Result<()> {
    reconcile_delete_receipts_locked_with(data_dir, store, cell_journals, |_, _| false)
}

/// Like [reconcile_delete_receipts_locked], invoking `on_restored_bot_tab` before finalizing a
/// crashed mid-restore bot chat tab receipt so the caller can re-attach it to `BotProfile.chat_tabs`
/// (returning `false` defers finalization and preserves the snapshot until bots are loaded).
pub fn reconcile_delete_receipts_locked_with(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
    mut on_restored_bot_tab: impl FnMut(&goat2_contracts::BotId, &ThreadId) -> bool,
) -> std::io::Result<()> {
    let receipts = read_delete_receipts(data_dir)?;
    if receipts.is_empty() {
        return Ok(());
    }
    let now = now_ms();
    let mut changed = false;
    let mut kept = Vec::with_capacity(receipts.len());
    for mut receipt in receipts {
        if receipt.delete_in_progress {
            if is_receipt_op_active(&receipt.receipt_id) {
                kept.push(receipt);
                continue;
            }
            if store.card(&receipt.thread_id).is_some() {
                // Host crashed (or rolled back with a transient write error) after persisting the
                // receipt and before removing the live thread. Roll back the interrupted delete:
                // remove its snapshot and drop the orphaned receipt once removal is confirmed.
                if remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id)
                    .is_ok()
                {
                    changed = true;
                    continue;
                }
                kept.push(receipt);
                continue;
            }
            // The live thread is already gone and no delete guard is active (crash or transient
            // finalization write error): finalize the receipt so Recently deleted shows it.
            receipt.delete_in_progress = false;
            changed = true;
        }
        if receipt.restore_in_progress {
            if is_receipt_op_active(&receipt.receipt_id) {
                kept.push(receipt);
                continue;
            }
            if store.card(&receipt.thread_id).is_some() {
                if let Some(bot_id) = bundle_restored_bot_tab(data_dir, &receipt.snapshot_dir)
                    && !on_restored_bot_tab(&bot_id, &receipt.thread_id)
                {
                    kept.push(receipt);
                    continue;
                }
                receipt.restore_in_progress = false;
                if receipt.restored_at.is_none() {
                    receipt.restored_at = Some(format_ms(now));
                }
                let _ = cell_journals.unfence_thread(receipt.thread_id.as_str());
                if !receipt.snapshot_purged
                    && remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id)
                        .is_ok()
                {
                    receipt.snapshot_purged = true;
                }
            } else {
                receipt.restore_in_progress = false;
            }
            changed = true;
        } else if receipt.restored_at.is_some()
            && !receipt.snapshot_purged
            && remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id).is_ok()
        {
            receipt.snapshot_purged = true;
            changed = true;
        }
        kept.push(receipt);
    }
    if changed {
        write_delete_receipts(data_dir, &kept)?;
    }
    Ok(())
}

/// Reconciles interrupted delete/restore intents and pending retired-snapshot cleanups on host
/// startup (when no delete/restore commands are in flight).
pub fn reconcile_delete_receipts_on_startup(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
) {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(err) = reconcile_delete_receipts_locked(data_dir, store, cell_journals) {
        tracing::warn!(%err, "could not reconcile delete receipts on startup");
    }
}
