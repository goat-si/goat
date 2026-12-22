//! How a transfer ends on the source Hub: given up (the relay's hold, the gateway fence and the task lock are released)
//! or retired (both local copies are deleted once the target is live).

use std::path::Path;

use goat2_contracts::public_webhook::PublicWebhookBindingState;
use goat2_host_core::gateway::store::GatewayStore;
use goat2_host_ports::scheduled_tasks::webhook_transfer::{
    release_webhook_task_lock, retire_transferred_webhook_task,
};

use super::{
    ExportJournal, ExportJournalState, TransferError, TransferJournal, TransferJournalState,
    WebhookRelayControl, transfer_operations, validate_transfer_id,
};

/// Give an export up after error. While the relay can not confirm the release of its hold, the journal stays open with
/// its fence, and recovery tries again.
pub(super) fn give_up(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
    error: TransferError,
) -> TransferError {
    match abort_export(source_data_dir, gateway, relay, journal) {
        Ok(()) | Err(TransferError::RelayUnavailable) => error,
        Err(other) => other,
    }
}

/// Release the relay's hold, the fence and the task lock of an export whose bundle never left this machine (journal
/// `Fenced`). An `Exported` journal keeps all three: the caller gets its error and they stay until relay-proven
/// recovery or abort.
pub(super) fn abort_export(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    if journal.state != ExportJournalState::Fenced {
        return Ok(());
    }
    if journal.hold_requested {
        relay.release(&journal.webhook_id, journal.old_hub_epoch)?;
    }
    release_export(source_data_dir, gateway, journal)
}

/// Hand the webhook back to the source owner: the gateway fence first (deliveries flow again), then the task lock,
/// then the journal. Each step is idempotent, so a crash in between is finished by the next abort or recovery.
fn release_export(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    gateway
        .release_webhook_export_fence(&journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    release_webhook_task_lock(source_data_dir, &journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::ScheduledTasks)?;
    journal.state = ExportJournalState::Aborted;
    journal.save(source_data_dir)
}

/// Release the fence of an `Exported` journal only on relay proof that the target never activated: the binding is
/// back at the old epoch, on this source node, out of the hold. Anything else keeps the fence.
pub(super) fn abort_exported_with_proof(
    source_data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    let binding = relay.binding(&journal.webhook_id)?;
    let back_on_source = binding.hub_epoch == journal.old_hub_epoch
        && binding.active_hub_node_id.as_deref() == Some(journal.source_hub_node_id.as_str())
        && binding.state == PublicWebhookBindingState::Active
        && !binding.expired;
    if !back_on_source {
        return Err(TransferError::RelayState);
    }
    release_export(source_data_dir, gateway, journal)
}

/// Delete the source's gateway and scheduled-task copies only after the target journal is `Activated`, and only
/// under this transfer's own export fence (a later generation of the webhook is never deleted).
pub fn retire_source_after_activation(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    target_journal: &TransferJournal,
) -> Result<(), TransferError> {
    let operations = transfer_operations(source_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    if target_journal.state != TransferJournalState::Activated {
        return Err(TransferError::InvalidState);
    }
    let mut journal = ExportJournal::load(source_data_dir, &target_journal.transfer_id)?;
    if journal.webhook_id != target_journal.webhook_id
        || journal.target_hub_node_id != target_journal.target_hub_node_id
        || journal.old_hub_epoch != target_journal.old_hub_epoch
    {
        return Err(TransferError::InvalidState);
    }
    retire_export(source_data_dir, source_gateway, &mut journal)
}

/// Idempotent retirement across both databases, journaled as `Retiring` first so a crash between the gateway
/// and the task store is finished at boot.
pub(super) fn retire_export(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    journal: &mut ExportJournal,
) -> Result<(), TransferError> {
    match journal.state {
        ExportJournalState::Retired => return Ok(()),
        ExportJournalState::Exported | ExportJournalState::Retiring => {}
        ExportJournalState::Fenced | ExportJournalState::Aborted => {
            return Err(TransferError::InvalidState);
        }
    }
    if journal.state != ExportJournalState::Retiring {
        journal.state = ExportJournalState::Retiring;
        journal.save(source_data_dir)?;
    }
    source_gateway
        .retire_exported_webhook(&journal.webhook_id, &journal.transfer_id)
        .map_err(|_| TransferError::Gateway)?;
    retire_transferred_webhook_task(
        source_data_dir,
        &journal.webhook_id,
        journal.task_created_at_ms,
        &journal.transfer_id,
    )
    .map_err(|_| TransferError::ScheduledTasks)?;
    journal.state = ExportJournalState::Retired;
    journal.save(source_data_dir)
}

/// Source side abort: drop this transfer's export fence so the webhook's rows are the source consumer's again, and
/// journal `Aborted`. The relay's hold is released first. For an `Exported` transfer that release decides the race with
/// the target: either it wins and the target can no longer bind, or the target has bound and the abort is refused with
/// the fence in place. Retiring/retired exports and unknown transfers are refused.
pub fn abort_portable_export(
    source_data_dir: &Path,
    source_gateway: &GatewayStore,
    webhook_id: &str,
    transfer_id: &str,
    relay: &dyn WebhookRelayControl,
) -> Result<bool, TransferError> {
    let operations = transfer_operations(source_data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    validate_transfer_id(transfer_id)?;
    let mut journal =
        ExportJournal::find(source_data_dir, transfer_id)?.ok_or(TransferError::InvalidState)?;
    if journal.webhook_id != webhook_id {
        return Err(TransferError::InvalidState);
    }
    match journal.state {
        ExportJournalState::Aborted => Ok(false),
        ExportJournalState::Fenced => {
            abort_export(source_data_dir, source_gateway, relay, &mut journal)?;
            Ok(true)
        }
        ExportJournalState::Exported => {
            relay.release(&journal.webhook_id, journal.old_hub_epoch)?;
            abort_exported_with_proof(source_data_dir, source_gateway, relay, &mut journal)?;
            Ok(true)
        }
        ExportJournalState::Retiring | ExportJournalState::Retired => {
            Err(TransferError::InvalidState)
        }
    }
}
