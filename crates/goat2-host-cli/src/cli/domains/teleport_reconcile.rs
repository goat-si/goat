//! Status and reconciliation handlers for `goat2 thread teleport`.

use std::path::Path;

use goat2_contracts::{ClientFrame, ThreadId, ThreadOffloadPhase};
use goat2_host_worktree::carry::teleport::{
    ReconciliationResolution, TeleportLedger, TeleportRefusal,
};
use serde_json::{Value, json};

use crate::cli::client::{COMMAND_TIMEOUT, HostClient, scrub_text};
use crate::cli::{CliOutcome, CliOutput, EXIT_NEEDS_APPROVAL, EXIT_OK, output};

pub(super) fn execute_status(data_dir: &Path, thread_id: &str, json_mode: bool) -> CliOutput {
    let ledger = TeleportLedger::open(data_dir);
    match ledger.load(thread_id) {
        Ok(Some(record)) => {
            let needs_reconciliation = record.requires_reconciliation();
            let payload = json!({
                "status": if needs_reconciliation { "reconciliation_required" } else { "ok" },
                "record": record,
            });
            let exit_code = if needs_reconciliation {
                EXIT_NEEDS_APPROVAL
            } else {
                EXIT_OK
            };
            if json_mode {
                CliOutput {
                    stdout: payload.to_string(),
                    stderr: String::new(),
                    exit_code,
                }
            } else {
                let text = format!(
                    "Thread {} teleport {}: phase={:?}, source_archived={}, auto_resume_prohibited={}",
                    record.thread_id,
                    record.teleport_id,
                    record.phase,
                    record.source_archived,
                    record.auto_resume_prohibited
                );
                CliOutput {
                    stdout: scrub_text(&text, &[]),
                    stderr: String::new(),
                    exit_code,
                }
            }
        }
        Ok(None) => output::format_outcome(
            &CliOutcome::Applied(json!({
                "threadId": thread_id,
                "record": Value::Null,
            })),
            None,
            json_mode,
        ),
        Err(err) => output::format_outcome(
            &CliOutcome::error(err.refusal.code(), err.detail),
            None,
            json_mode,
        ),
    }
}

pub(super) fn execute_reconcile_local(
    data_dir: &Path,
    thread_id: &str,
    resolution: ReconciliationResolution,
    now_ms: u64,
    json_mode: bool,
) -> CliOutput {
    let ledger = TeleportLedger::open(data_dir);
    match ledger.reconcile(thread_id, resolution, now_ms) {
        Ok(record) => output::format_outcome(
            &CliOutcome::Applied(json!({
                "reconciled": true,
                "pendingContinueWith": record.continue_with,
                "continueWithPending": record.has_pending_continue_with(),
                "record": record,
            })),
            None,
            json_mode,
        ),
        Err(err) => output::format_outcome(
            &CliOutcome::error(err.refusal.code(), err.detail),
            None,
            json_mode,
        ),
    }
}

fn promote_confirmed_from_host(
    ledger: &TeleportLedger,
    thread_id: &str,
    target_node_id: &str,
    new_thread_id: Option<&ThreadId>,
    now_ms: u64,
) -> CliOutcome {
    let Some(dest_id) = new_thread_id else {
        return CliOutcome::error(
            TeleportRefusal::SplitBrainGuardActive.code(),
            "Refusing --reconcile-absent: host reports move as Moved; keeping split-brain guard active.",
        );
    };
    match ledger.reconcile(
        thread_id,
        ReconciliationResolution::ConfirmedAtDestination {
            destination_thread_id: dest_id.as_str().to_owned(),
            destination_worktree: None,
        },
        now_ms,
    ) {
        Ok(confirmed) => {
            let suffix = if confirmed.has_pending_continue_with() {
                format!(
                    " Run `goat2 thread teleport {thread_id} --resume` to deliver the saved --continue-with note."
                )
            } else {
                String::new()
            };
            CliOutcome::error(
                TeleportRefusal::SplitBrainGuardActive.code(),
                format!(
                    "Refusing --reconcile-absent: host confirmed teleport SUCCEEDED on `{target_node_id}` as `{dest_id}`; recorded as Completed and kept source archived.{suffix}"
                ),
            )
        }
        Err(err) => CliOutcome::error(
            TeleportRefusal::SplitBrainGuardActive.code(),
            format!(
                "Refusing --reconcile-absent: host confirmed teleport SUCCEEDED on `{target_node_id}` as `{dest_id}`, and updating local ledger failed ({}); keeping split-brain guard active.",
                err.detail
            ),
        ),
    }
}

/// Inspects the host's persisted offload record read-only from disk (NEVER sending an unflagged
/// `OffloadThread` that could start a new move) BEFORE clearing the local guard:
/// - Missing or closed (`Failed`/`Abandoned`/unrelated): clears locally without sending frames.
/// - Closed `Moved` for this dispatch: promotes to `Completed` and REFUSES to clear.
/// - Open move: sends ONLY `OffloadThread { abandon: Some(true) }` and clears ONLY on `Abandoned`.
pub(crate) async fn execute_reconcile_absent_with_client(
    data_dir: &Path,
    client: &mut HostClient,
    thread_id: &str,
    operator_note: &str,
    now_ms: u64,
) -> Result<Value, CliOutcome> {
    execute_reconcile_absent_inner(data_dir, Some(client), thread_id, operator_note, now_ms).await
}

pub(super) async fn execute_reconcile_absent_inner(
    data_dir: &Path,
    client: Option<&mut HostClient>,
    thread_id: &str,
    operator_note: &str,
    now_ms: u64,
) -> Result<Value, CliOutcome> {
    let ledger = TeleportLedger::open(data_dir);
    let _in_flight = ledger
        .try_lock_in_flight(thread_id)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
    let saved = ledger
        .load(thread_id)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?
        .ok_or_else(|| {
            CliOutcome::error(
                TeleportRefusal::InvalidRequest.code(),
                format!("No teleport record exists for thread `{thread_id}`."),
            )
        })?;
    if !saved.requires_reconciliation() {
        return Err(CliOutcome::error(
            TeleportRefusal::InvalidRequest.code(),
            format!(
                "Teleport `{}` is in phase {:?} and does not require reconciliation.",
                saved.teleport_id, saved.phase
            ),
        ));
    }

    let host_move = ledger.read_host_offload_move(thread_id).map_err(|err| {
        CliOutcome::error(
            TeleportRefusal::SplitBrainGuardActive.code(),
            format!(
                "Refusing --reconcile-absent: cannot read host offload state ({}); keeping split-brain guard active.",
                err.detail
            ),
        )
    })?;

    let host_move_abandoned = match host_move {
        None => false,
        Some(mv) if mv.is_open() => {
            let client = client.ok_or_else(|| {
                CliOutcome::error(
                    TeleportRefusal::SplitBrainGuardActive.code(),
                    "Host holds an open offload move; retry --reconcile-absent with the host running to abandon it.",
                )
            })?;
            let abandon_req = client.next_id("offload-abandon");
            let abandon_frame = ClientFrame::OffloadThread {
                req_id: abandon_req.clone(),
                client_request_id: client.next_id("req"),
                thread_id: ThreadId::new(thread_id),
                machine: None,
                source_node_id: saved.source_node_id.clone(),
                target_node_id: None,
                abandon: Some(true),
            };
            let abandoned = client
                .send_command(&abandon_req, &abandon_frame, COMMAND_TIMEOUT)
                .await?;
            match abandoned.and_then(|v| v.thread_offload).map(|b| *b) {
                Some(offload) if offload.phase == ThreadOffloadPhase::Abandoned => true,
                Some(offload) if offload.phase == ThreadOffloadPhase::Moved => {
                    return Err(promote_confirmed_from_host(
                        &ledger,
                        thread_id,
                        &offload.target_node_id,
                        offload.new_thread_id.as_ref(),
                        now_ms,
                    ));
                }
                _ => {
                    return Err(CliOutcome::error(
                        TeleportRefusal::SplitBrainGuardActive.code(),
                        "Host did not confirm abandoning the open move; keeping split-brain guard active.",
                    ));
                }
            }
        }
        Some(mv)
            if mv.phase == ThreadOffloadPhase::Moved
                && mv.matches_request(&saved.dispatch_request_id) =>
        {
            return Err(promote_confirmed_from_host(
                &ledger,
                thread_id,
                &mv.target.node_id,
                mv.new_thread_id.as_ref(),
                now_ms,
            ));
        }
        Some(_) => false,
    };

    let record = ledger
        .reconcile(
            thread_id,
            ReconciliationResolution::VerifiedAbsentAtDestination {
                operator_note: operator_note.to_owned(),
            },
            now_ms,
        )
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
    Ok(json!({
        "reconciled": true,
        "hostMoveAbandoned": host_move_abandoned,
        "record": record,
    }))
}
