use std::path::Path;

use goat2_host_core::gateway::store::GatewayStore;
use goat2_host_ports::scheduled_tasks::webhook_transfer::rollback_imported_webhook_task;

use super::{
    NodeSigner, PeerKeys, TransferError, TransferJournal, TransferJournalState,
    WebhookRelayControl, finish_activation,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryIssue {
    pub transfer_id: String,
    pub error: TransferError,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub activated: usize,
    pub rolled_back: usize,
    pub deferred: usize,
    /// Source exports whose copy was retired (the target is live at `old + 1`).
    pub retired: usize,
    /// Source exports aborted (the fence released: the binding is back at the old epoch, out of the hold).
    pub aborted: usize,
    pub issues: Vec<RecoveryIssue>,
}

pub(super) fn recover_with(
    data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
    now_ms: u64,
) -> Result<RecoveryReport, TransferError> {
    let operations = super::transfer_operations(data_dir);
    let _one_at_a_time = operations.lock().unwrap_or_else(|p| p.into_inner());
    let mut report = RecoveryReport::default();
    for journal in TransferJournal::list(data_dir)? {
        let id = journal.transfer_id.clone();
        let result = recover_one(data_dir, gateway, relay, signer, keys, now_ms, journal);
        match result {
            Ok(RecoveryOutcome::Activated) => report.activated += 1,
            Ok(RecoveryOutcome::RolledBack) => report.rolled_back += 1,
            Ok(RecoveryOutcome::Deferred) => report.deferred += 1,
            Ok(RecoveryOutcome::Terminal) => {}
            Err(error) => {
                report.deferred += 1;
                report.issues.push(RecoveryIssue {
                    transfer_id: id,
                    error,
                });
            }
        }
    }
    for mut journal in super::ExportJournal::list(data_dir)? {
        let id = journal.transfer_id.clone();
        match recover_export(data_dir, gateway, relay, &mut journal) {
            Ok(ExportOutcome::Retired) => report.retired += 1,
            Ok(ExportOutcome::Aborted) => report.aborted += 1,
            Ok(ExportOutcome::Terminal) => {}
            Err(error) => {
                report.deferred += 1;
                report.issues.push(RecoveryIssue {
                    transfer_id: id,
                    error,
                });
            }
        }
    }
    Ok(report)
}

enum ExportOutcome {
    Retired,
    Aborted,
    Terminal,
}

/// Source side: finish a retirement, or ask the relay what became of an open export. The target live at
/// `old + 1` -> retire; the binding back at the old epoch and out of the hold -> abort; anything else (unreachable,
/// still held, another epoch) -> keep the fence and report it.
fn recover_export(
    data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    journal: &mut super::ExportJournal,
) -> Result<ExportOutcome, TransferError> {
    use super::ExportJournalState as S;
    match journal.state {
        S::Retired | S::Aborted => return Ok(ExportOutcome::Terminal),
        S::Retiring => {
            super::retire_export(data_dir, gateway, journal)?;
            return Ok(ExportOutcome::Retired);
        }
        // No bundle left the machine, so no target can bind: only a hold that was asked for has to be released.
        S::Fenced => {
            super::abort_export(data_dir, gateway, relay, journal)?;
            return Ok(ExportOutcome::Aborted);
        }
        S::Exported => {}
    }
    let binding = relay.binding(&journal.webhook_id)?;
    let target_live = binding.hub_epoch == journal.old_hub_epoch + 1
        && binding.active_hub_node_id.as_deref() == Some(journal.target_hub_node_id.as_str())
        && binding.state == goat2_contracts::public_webhook::PublicWebhookBindingState::Active;
    if target_live && journal.state == S::Exported {
        super::retire_export(data_dir, gateway, journal)?;
        return Ok(ExportOutcome::Retired);
    }
    // Abort only on proof the target never activated: the binding back at the old epoch on this source node and
    // out of the hold (another node active at the old epoch is not that proof). Otherwise the fence stays.
    super::abort_exported_with_proof(data_dir, gateway, relay, journal)?;
    Ok(ExportOutcome::Aborted)
}

enum RecoveryOutcome {
    Activated,
    RolledBack,
    Deferred,
    Terminal,
}

#[allow(clippy::too_many_arguments)] // -- injected Stage 1 ports, no shared owner struct yet
fn recover_one(
    data_dir: &Path,
    gateway: &GatewayStore,
    relay: &dyn WebhookRelayControl,
    signer: &dyn NodeSigner,
    keys: &dyn PeerKeys,
    now_ms: u64,
    journal: TransferJournal,
) -> Result<RecoveryOutcome, TransferError> {
    match journal.state {
        TransferJournalState::Activated | TransferJournalState::RolledBack => {
            return Ok(RecoveryOutcome::Terminal);
        }
        // The relay cannot have activated before gateway quarantine. No relay call is needed for local rollback.
        TransferJournalState::Staged | TransferJournalState::TasksImported => {
            rollback(data_dir, gateway, journal)?;
            return Ok(RecoveryOutcome::RolledBack);
        }
        TransferJournalState::GatewayQuarantined | TransferJournalState::Activating => {}
    }

    // The relay is authoritative before touching either local database.
    let binding = match relay.binding(&journal.webhook_id) {
        Ok(binding) => binding,
        Err(_) => return Ok(RecoveryOutcome::Deferred),
    };
    let active_here = binding.hub_epoch == journal.old_hub_epoch + 1
        && binding.active_hub_node_id.as_deref() == Some(journal.target_hub_node_id.as_str());
    if active_here {
        finish_activation(
            data_dir, gateway, journal, relay, signer, keys, now_ms, false,
        )?;
        return Ok(RecoveryOutcome::Activated);
    }
    // Held for this move: the source or the owner decides whether it goes on. Rolling back here would end a live one.
    if binding.hub_epoch == journal.old_hub_epoch
        && binding.state == goat2_contracts::public_webhook::PublicWebhookBindingState::Migrating
    {
        return Ok(RecoveryOutcome::Deferred);
    }
    // Only the old epoch proves this transfer never activated remotely. A newer epoch, or the next epoch on another
    // node, is ambiguous for this journal: keep the quarantine (fenced, invisible, accepting nothing) and report it.
    if binding.hub_epoch == journal.old_hub_epoch {
        rollback(data_dir, gateway, journal)?;
        return Ok(RecoveryOutcome::RolledBack);
    }
    Err(TransferError::RelayState)
}

/// Roll an import back: the imported task first (only under this transfer's lock), the gateway fence and import
/// last, so a crash in between never leaves an inert task without its fence for the boot routine sync.
pub(super) fn rollback(
    data_dir: &Path,
    gateway: &GatewayStore,
    mut journal: TransferJournal,
) -> Result<(), TransferError> {
    rollback_imported_webhook_task(
        data_dir,
        &journal.webhook_id,
        journal.task_created_at_ms,
        &journal.transfer_id,
    )
    .map_err(|_| TransferError::ScheduledTasks)?;
    // Under this transfer's own target fence only; a webhook live here outside the transfer is refused.
    gateway
        .discard_activated_webhook_import(&journal.transfer_id, &journal.webhook_id)
        .map_err(|_| TransferError::Gateway)?;
    journal.state = TransferJournalState::RolledBack;
    journal.save(data_dir)?;
    Ok(())
}
