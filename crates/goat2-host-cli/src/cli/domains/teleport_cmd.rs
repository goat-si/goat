//! `goat2 thread teleport` and `goat2 thread move`: confirmation-gated workspace teleport with
//! `--continue-with` handoff notes, progress-aware offload polling, fail-closed queue &
//! split-brain guards, host-coordinated reconciliation, and cross-project thread move.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, InputMode, MachineRef, ProjectId, ThreadId, ThreadOffloadPhase,
    ThreadQueueSnapshot,
};
use goat2_host_peer::teleport::{
    CrossProjectMoveWireRequest, TeleportWireRequest, is_definite_pre_start_refusal_code,
};
use goat2_host_worktree::carry::teleport::{
    ContinueWithNote, ReconciliationResolution, ReconciliationState, SourceQueueSnapshot,
    TeleportLedger, TeleportPhase, TeleportRecord, TeleportRefusal,
};
use serde_json::{Value, json};

use super::super::client::{COMMAND_TIMEOUT, HostClient, scrub_text};
use super::super::{CliOutcome, CliOutput, EXIT_NEEDS_APPROVAL, output};

#[path = "teleport_parse.rs"]
mod parse;
#[path = "teleport_reconcile.rs"]
mod reconcile;
pub use parse::{
    ThreadMoveArgs, ThreadTeleportAction, ThreadTeleportArgs, parse_move, parse_teleport,
};
#[cfg(test)]
pub(crate) use reconcile::execute_reconcile_absent_with_client;
#[cfg(test)]
use reconcile::execute_status;
use reconcile::{execute_reconcile_absent_inner, execute_reconcile_local};

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(1);

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub async fn execute_teleport_output(
    data_dir: &Path,
    args: &ThreadTeleportArgs,
    json_mode: bool,
) -> CliOutput {
    let now_ms = current_epoch_ms();
    match &args.action {
        ThreadTeleportAction::Status => {
            reconcile::execute_status(data_dir, &args.thread_id, json_mode)
        }
        ThreadTeleportAction::ReconcileConfirmed {
            destination_thread_id,
        } => execute_reconcile_local(
            data_dir,
            &args.thread_id,
            ReconciliationResolution::ConfirmedAtDestination {
                destination_thread_id: destination_thread_id.clone(),
                destination_worktree: None,
            },
            now_ms,
            json_mode,
        ),
        ThreadTeleportAction::Reopen { operator_note } => execute_reconcile_local(
            data_dir,
            &args.thread_id,
            ReconciliationResolution::OperatorReopenedSource {
                operator_note: operator_note.clone(),
            },
            now_ms,
            json_mode,
        ),
        ThreadTeleportAction::ReconcileAbsent { operator_note } => {
            let needs_host = matches!(
                TeleportLedger::open(data_dir).read_host_offload_move(&args.thread_id),
                Ok(Some(ref m)) if m.is_open()
            );
            let outcome = if needs_host {
                match HostClient::connect(data_dir).await {
                    Ok(mut client) => {
                        let res = reconcile::execute_reconcile_absent_with_client(
                            data_dir,
                            &mut client,
                            &args.thread_id,
                            operator_note,
                            now_ms,
                        )
                        .await;
                        client.send_close().await;
                        res
                    }
                    Err(err) => Err(err),
                }
            } else {
                execute_reconcile_absent_inner(
                    data_dir,
                    None,
                    &args.thread_id,
                    operator_note,
                    now_ms,
                )
                .await
            };
            match outcome {
                Ok(payload) => {
                    output::format_outcome(&CliOutcome::Applied(payload), None, json_mode)
                }
                Err(err) => output::format_outcome(&err, None, json_mode),
            }
        }
        ThreadTeleportAction::Resume {
            grace_shutdown_secs,
        } => {
            let mut client = match HostClient::connect(data_dir).await {
                Ok(client) => client,
                Err(outcome) => return output::format_outcome(&outcome, None, json_mode),
            };
            let result = execute_resume_with_client(
                data_dir,
                &mut client,
                &args.thread_id,
                *grace_shutdown_secs,
                now_ms,
                DEFAULT_POLL_INTERVAL,
            )
            .await;
            client.send_close().await;
            format_teleport_result(result, json_mode)
        }
        ThreadTeleportAction::Execute {
            target_node_id,
            source_node_id,
            continue_with,
            grace_shutdown_secs,
            confirm,
        } => {
            if let Err(outcome) = preflight_teleport_local(
                data_dir,
                &args.thread_id,
                *confirm,
                continue_with.as_deref(),
            ) {
                return output::format_outcome(&outcome, None, json_mode);
            }
            let mut client = match HostClient::connect(data_dir).await {
                Ok(client) => client,
                Err(outcome) => return output::format_outcome(&outcome, None, json_mode),
            };
            let result = execute_teleport_with_client(
                data_dir,
                &mut client,
                &args.thread_id,
                target_node_id,
                source_node_id.as_deref(),
                continue_with.as_deref(),
                *grace_shutdown_secs,
                *confirm,
                now_ms,
                DEFAULT_POLL_INTERVAL,
            )
            .await;
            client.send_close().await;
            format_teleport_result(result, json_mode)
        }
    }
}

/// Resumes polling a saved in-progress or `UnknownOutcomeReconciliationRequired` teleport using
/// its persisted `dispatch_request_id`, or retries an undelivered `--continue-with` note on a
/// `Completed` teleport.
pub(crate) async fn execute_resume_with_client(
    data_dir: &Path,
    client: &mut HostClient,
    thread_id: &str,
    grace_shutdown_secs: u64,
    now_ms: u64,
    poll_interval: Duration,
) -> Result<TeleportCliResult, CliOutcome> {
    let ledger = TeleportLedger::open(data_dir);
    let _in_flight = ledger
        .try_lock_in_flight(thread_id)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
    let mut record = ledger
        .load(thread_id)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?
        .ok_or_else(|| {
            CliOutcome::error(
                TeleportRefusal::InvalidRequest.code(),
                format!("No teleport record exists for thread `{thread_id}` to resume."),
            )
        })?;
    if record.phase == TeleportPhase::Completed && record.has_pending_continue_with() {
        let dest_id = record.destination_thread_id.clone().ok_or_else(|| {
            CliOutcome::error(
                TeleportRefusal::InvalidRequest.code(),
                "Completed teleport is missing destinationThreadId; cannot resend --continue-with.",
            )
        })?;
        let raw_note = record.continue_with.as_deref().unwrap_or_default();
        let note = ContinueWithNote::parse(raw_note)
            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
        deliver_continue_with_note(
            client,
            &ThreadId::new(&dest_id),
            &record.target_node_id,
            &note,
        )
        .await
        .map_err(|err| CliOutcome::error("continue_with_delivery_failed", err))?;
        record.continue_with_delivered = true;
        record.updated_at_ms = now_ms;
        ledger
            .save_if_teleport_id_matches(&record)
            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
        return Ok(TeleportCliResult::Completed {
            record,
            continue_with_delivered: true,
            continue_with_error: None,
        });
    }
    if !record.requires_reconciliation() {
        return Err(CliOutcome::error(
            TeleportRefusal::InvalidRequest.code(),
            format!(
                "Teleport `{}` is in phase {:?} and cannot be resumed.",
                record.teleport_id, record.phase
            ),
        ));
    }
    let note = match record.continue_with.as_deref() {
        Some(raw) => Some(
            ContinueWithNote::parse(raw)
                .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?,
        ),
        None => None,
    };
    let wire = TeleportWireRequest {
        teleport_id: record.teleport_id.clone(),
        thread_id: ThreadId::new(&record.thread_id),
        source_node_id: record.source_node_id.clone(),
        target_node_id: record.target_node_id.clone(),
        confirm: true,
        continue_with: note.as_ref().map(|n| n.as_str().to_owned()),
        grace_shutdown_secs: Some(grace_shutdown_secs),
    };
    record.updated_at_ms = now_ms;
    poll_offload_to_completion(
        &ledger,
        client,
        &wire,
        &mut record,
        note.as_ref(),
        grace_shutdown_secs,
        poll_interval,
        true,
    )
    .await
}

/// Fail-closed preflight run BEFORE opening any host connection.
pub(crate) fn preflight_teleport_local(
    data_dir: &Path,
    thread_id: &str,
    confirm: bool,
    continue_with: Option<&str>,
) -> Result<Option<ContinueWithNote>, CliOutcome> {
    if !confirm {
        return Err(CliOutcome::error(
            TeleportRefusal::Unconfirmed.code(),
            "Workspace teleport requires explicit --confirm; refused fail-closed.",
        ));
    }
    let ledger = TeleportLedger::open(data_dir);
    if let Err(err) = ledger.guard_source_execution(thread_id) {
        return Err(CliOutcome::error(err.refusal.code(), err.detail));
    }
    match continue_with {
        Some(raw) => ContinueWithNote::parse(raw)
            .map(Some)
            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail)),
        None => Ok(None),
    }
}

/// Resolves the local host's real node ID from the fleet snapshot when `--source` is omitted.
async fn resolve_source_node_id(
    client: &mut HostClient,
    explicit: Option<&str>,
) -> Result<String, CliOutcome> {
    if let Some(id) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(id.to_owned());
    }
    let fleet = client.get_fleet().await?;
    // The first row of a fleet snapshot is the machine that served it (local host).
    fleet
        .machines
        .first()
        .map(|m| m.status.machine.node_id.clone())
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            CliOutcome::error(
                "not_available",
                "Could not determine local machine nodeId from fleet; pass --source <node_id>.",
            )
        })
}

#[allow(clippy::too_many_arguments)] // -- keeps CLI entrypoint and deterministic test seam sharing one explicit argument list
pub(crate) async fn execute_teleport_with_client(
    data_dir: &Path,
    client: &mut HostClient,
    thread_id: &str,
    target_node_id: &str,
    source_node_id: Option<&str>,
    continue_with: Option<&str>,
    grace_shutdown_secs: u64,
    confirm: bool,
    now_ms: u64,
    poll_interval: Duration,
) -> Result<TeleportCliResult, CliOutcome> {
    let ledger = TeleportLedger::open(data_dir);
    let _in_flight = ledger
        .try_lock_in_flight(thread_id)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
    let note = preflight_teleport_local(data_dir, thread_id, confirm, continue_with)?;

    // 1. Refuse fail-closed when unpaused or held messages sit waiting in queue, OR if queueState is absent.
    let queue_req = client.next_id("list-queued");
    let queue_frame = ClientFrame::ListQueued {
        req_id: queue_req.clone(),
        client_request_id: client.next_id("req"),
        thread_id: ThreadId::new(thread_id),
        machine: None,
    };
    let queue_val = client
        .send_command(&queue_req, &queue_frame, COMMAND_TIMEOUT)
        .await?;
    let Some(queue_state) = queue_val.and_then(|v| v.queue_state).map(|boxed| *boxed) else {
        return Err(CliOutcome::error(
            "protocol_error",
            "Host answered list_queued without queueState; refusing teleport fail-closed.",
        ));
    };
    check_queue_snapshot(&queue_state)?;

    // 2. Resolve real local source node ID and validate peer wire request.
    let source_node = resolve_source_node_id(client, source_node_id).await?;
    let teleport_id = client.next_id("teleport");
    let dispatch_request_id = format!("teleport-dispatch-{teleport_id}");
    let wire = TeleportWireRequest {
        teleport_id: teleport_id.clone(),
        thread_id: ThreadId::new(thread_id),
        source_node_id: source_node.clone(),
        target_node_id: target_node_id.to_owned(),
        confirm,
        continue_with: note.as_ref().map(|n| n.as_str().to_owned()),
        grace_shutdown_secs: Some(grace_shutdown_secs),
    };
    wire.validate()
        .map_err(|err| CliOutcome::error(err.code, err.message))?;

    // 3. Arm durable ledger before first offload dispatch.
    let mut record = TeleportRecord {
        teleport_id,
        thread_id: thread_id.to_owned(),
        source_node_id: source_node,
        target_node_id: target_node_id.to_owned(),
        dispatch_request_id,
        phase: TeleportPhase::Dispatched,
        source_archived: true,
        auto_resume_prohibited: true,
        continue_with: note.as_ref().map(|n| n.as_str().to_owned()),
        continue_with_delivered: false,
        destination_thread_id: None,
        destination_worktree: None,
        reconciliation: None,
        last_error: None,
        updated_at_ms: now_ms,
    };
    ledger
        .save(&record)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;

    poll_offload_to_completion(
        &ledger,
        client,
        &wire,
        &mut record,
        note.as_ref(),
        grace_shutdown_secs,
        poll_interval,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)] // -- shared offload polling loop for initial execute and --resume
async fn poll_offload_to_completion(
    ledger: &TeleportLedger,
    client: &mut HostClient,
    wire: &TeleportWireRequest,
    record: &mut TeleportRecord,
    note: Option<&ContinueWithNote>,
    grace_shutdown_secs: u64,
    poll_interval: Duration,
    initial_reached_remote: bool,
) -> Result<TeleportCliResult, CliOutcome> {
    // Allow up to `grace_shutdown_secs` stagnant polls per phase; advancing phases reset the counter
    // so a healthy 60s stop + 60s transfer does not time out prematurely as "unknown".
    let max_polls_per_phase = usize::try_from(grace_shutdown_secs.max(1))
        .unwrap_or(60)
        .saturating_add(15);
    let mut polls_in_phase = 0usize;
    let mut last_phase: Option<ThreadOffloadPhase> = None;
    let mut reached_remote_phase = initial_reached_remote;
    let mut saw_starting = initial_reached_remote;

    while polls_in_phase < max_polls_per_phase {
        let offload_req = client.next_id("offload");
        let offload_frame = wire
            .to_offload_frame(&offload_req, &record.dispatch_request_id, None)
            .map_err(|err| CliOutcome::error(err.code, err.message))?;

        match client
            .send_command(&offload_req, &offload_frame, COMMAND_TIMEOUT)
            .await
        {
            Ok(Some(value)) => {
                let Some(offload) = value.thread_offload.map(|b| *b) else {
                    return record_unknown_outcome(
                        ledger,
                        record,
                        "host answered offload without a threadOffload payload",
                    );
                };
                // Refuse immediately if the host joined an existing move targeting another machine.
                if offload.target_node_id != wire.target_node_id {
                    let mismatch = format!(
                        "Host returned an active move targeting `{}` instead of requested `{}`.",
                        offload.target_node_id, wire.target_node_id
                    );
                    if !reached_remote_phase {
                        record.phase = TeleportPhase::AbortedBeforeDispatch;
                        record.source_archived = false;
                        record.auto_resume_prohibited = false;
                        record.last_error = Some(scrub_text(&mismatch, &[]));
                        ledger
                            .save_if_teleport_id_matches(record)
                            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                        return Err(CliOutcome::error("target_mismatch", mismatch));
                    }
                    return record_unknown_outcome(ledger, record, &mismatch);
                }

                if last_phase.as_ref() != Some(&offload.phase) {
                    last_phase = Some(offload.phase.clone());
                    polls_in_phase = 0;
                }
                polls_in_phase += 1;

                match offload.phase {
                    ThreadOffloadPhase::Checking
                    | ThreadOffloadPhase::Stopping
                    | ThreadOffloadPhase::Transferring => {
                        if offload.phase == ThreadOffloadPhase::Transferring {
                            reached_remote_phase = true;
                        }
                        if polls_in_phase < max_polls_per_phase && !poll_interval.is_zero() {
                            tokio::time::sleep(poll_interval).await;
                        }
                    }
                    ThreadOffloadPhase::Starting => {
                        reached_remote_phase = true;
                        saw_starting = true;
                        if let Some(msg) =
                            offload.message.as_deref().filter(|m| !m.trim().is_empty())
                        {
                            return record_unknown_outcome(ledger, record, msg);
                        }
                        if polls_in_phase < max_polls_per_phase && !poll_interval.is_zero() {
                            tokio::time::sleep(poll_interval).await;
                        }
                    }
                    ThreadOffloadPhase::Moved => {
                        let Some(dest_thread) = offload.new_thread_id else {
                            return record_unknown_outcome(
                                ledger,
                                record,
                                "host reported moved without naming newThreadId",
                            );
                        };
                        // Persist Completed FIRST so a failed --continue-with send never loses
                        // the known destination thread ID.
                        record.phase = TeleportPhase::Completed;
                        record.destination_thread_id = Some(dest_thread.as_str().to_owned());
                        record.source_archived = true;
                        record.auto_resume_prohibited = true;
                        record.continue_with_delivered = false;
                        record.reconciliation = None;
                        record.last_error = None;
                        ledger
                            .save_if_teleport_id_matches(record)
                            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;

                        let mut continue_with_delivered = false;
                        let mut continue_with_error: Option<String> = None;
                        if let Some(note_val) = note {
                            match deliver_continue_with_note(
                                client,
                                &dest_thread,
                                &wire.target_node_id,
                                note_val,
                            )
                            .await
                            {
                                Ok(()) => {
                                    continue_with_delivered = true;
                                    record.continue_with_delivered = true;
                                    ledger.save_if_teleport_id_matches(record).map_err(|err| {
                                        CliOutcome::error(err.refusal.code(), err.detail)
                                    })?;
                                }
                                Err(err_msg) => continue_with_error = Some(err_msg),
                            }
                        }
                        return Ok(TeleportCliResult::Completed {
                            record: record.clone(),
                            continue_with_delivered,
                            continue_with_error,
                        });
                    }
                    ThreadOffloadPhase::Failed => {
                        record.phase = TeleportPhase::AbortedBeforeDispatch;
                        record.source_archived = false;
                        record.auto_resume_prohibited = false;
                        record.last_error = offload.message.as_deref().map(|m| scrub_text(m, &[]));
                        ledger
                            .save_if_teleport_id_matches(record)
                            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                        return Err(CliOutcome::error(
                            "teleport_failed",
                            record.last_error.clone().unwrap_or_else(|| {
                                "workspace teleport failed before start".to_owned()
                            }),
                        ));
                    }
                    ThreadOffloadPhase::Abandoned => {
                        // If Starting was seen or the host attached a "may already be running"
                        // warning, fail closed into reconciliation rather than clearing the guard.
                        if saw_starting
                            || offload
                                .message
                                .as_deref()
                                .is_some_and(|m| !m.trim().is_empty())
                        {
                            return record_unknown_outcome(
                                ledger,
                                record,
                                offload.message.as_deref().unwrap_or(
                                    "move abandoned after dispatch; continuation may already be running on destination",
                                ),
                            );
                        }
                        record.phase = TeleportPhase::AbortedBeforeDispatch;
                        record.source_archived = false;
                        record.auto_resume_prohibited = false;
                        record.last_error =
                            Some("workspace teleport abandoned before dispatch".to_owned());
                        ledger
                            .save_if_teleport_id_matches(record)
                            .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                        return Err(CliOutcome::error(
                            "teleport_failed",
                            "workspace teleport abandoned before dispatch",
                        ));
                    }
                    _ => {
                        return record_unknown_outcome(
                            ledger,
                            record,
                            offload
                                .message
                                .as_deref()
                                .unwrap_or("destination returned an unrecognized offload phase"),
                        );
                    }
                }
            }
            Ok(None) => {
                return record_unknown_outcome(
                    ledger,
                    record,
                    "host returned empty offload response after dispatch",
                );
            }
            Err(CliOutcome::Error { code, message })
                if is_definite_pre_start_refusal_code(&code, reached_remote_phase) =>
            {
                record.phase = TeleportPhase::AbortedBeforeDispatch;
                record.source_archived = false;
                record.auto_resume_prohibited = false;
                record.last_error = Some(scrub_text(&message, &[]));
                ledger
                    .save_if_teleport_id_matches(record)
                    .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                return Err(CliOutcome::Error { code, message });
            }
            Err(CliOutcome::Error { message, .. }) => {
                return record_unknown_outcome(ledger, record, &message);
            }
            Err(_) => {
                return record_unknown_outcome(
                    ledger,
                    record,
                    "ambiguous host response while polling offload dispatch",
                );
            }
        }
    }

    record_unknown_outcome(
        ledger,
        record,
        "workspace teleport did not advance within the per-phase poll window; use --resume to continue polling",
    )
}

async fn deliver_continue_with_note(
    client: &mut HostClient,
    dest_thread: &ThreadId,
    target_node_id: &str,
    note_val: &ContinueWithNote,
) -> Result<(), String> {
    let send_req = client.next_id("continue-with");
    let send_frame = ClientFrame::SendInput {
        req_id: send_req.clone(),
        client_request_id: client.next_id("req"),
        thread_id: dest_thread.clone(),
        machine: Some(MachineRef {
            node_id: target_node_id.to_owned(),
            name: target_node_id.to_owned(),
        }),
        expected_pool_owner: None,
        text: format!(
            "Handoff instructions (--continue-with):\n{}",
            note_val.as_str()
        ),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        context_records: None,
        model_override: None,
        quoted_message: None,
    };
    match client
        .send_command(&send_req, &send_frame, COMMAND_TIMEOUT)
        .await
    {
        Ok(_) => Ok(()),
        Err(CliOutcome::Error { message, .. }) => Err(scrub_text(&message, &[])),
        Err(_) => Err("destination did not accept --continue-with note".to_owned()),
    }
}

fn check_queue_snapshot(snapshot: &ThreadQueueSnapshot) -> Result<(), CliOutcome> {
    let model = SourceQueueSnapshot {
        queued_messages: snapshot.queued_inputs.len(),
        held_messages: 0,
        queue_paused: snapshot.held,
    };
    model
        .validate_ready_for_teleport()
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))
}

fn record_unknown_outcome(
    ledger: &TeleportLedger,
    record: &mut TeleportRecord,
    reason: &str,
) -> Result<TeleportCliResult, CliOutcome> {
    let scrubbed = scrub_text(reason, &[]);
    let reconciliation = ReconciliationState {
        teleport_id: record.teleport_id.clone(),
        thread_id: record.thread_id.clone(),
        source_node_id: record.source_node_id.clone(),
        target_node_id: record.target_node_id.clone(),
        dispatch_request_id: record.dispatch_request_id.clone(),
        source_archived: true,
        auto_resume_prohibited: true,
        reason: scrubbed.clone(),
        steps: vec![
            format!(
                "Run `goat2 thread teleport {} --resume` to keep polling `{}` for `{}`.",
                record.thread_id, record.target_node_id, record.dispatch_request_id
            ),
            format!(
                "Or run `goat2 thread teleport {} --reconcile-confirmed <dest_thread_id>` if running on target, or `--reconcile-absent <note>` only after verifying absence.",
                record.thread_id
            ),
        ],
    };
    record.phase = TeleportPhase::UnknownOutcomeReconciliationRequired;
    record.source_archived = true;
    record.auto_resume_prohibited = true;
    record.reconciliation = Some(reconciliation);
    record.last_error = Some(scrubbed);
    ledger
        .save_if_teleport_id_matches(record)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
    Ok(TeleportCliResult::ReconciliationRequired {
        record: record.clone(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TeleportCliResult {
    Completed {
        record: TeleportRecord,
        continue_with_delivered: bool,
        continue_with_error: Option<String>,
    },
    ReconciliationRequired {
        record: TeleportRecord,
    },
}

fn format_teleport_result(
    result: Result<TeleportCliResult, CliOutcome>,
    json_mode: bool,
) -> CliOutput {
    match result {
        Ok(TeleportCliResult::Completed {
            record,
            continue_with_delivered,
            continue_with_error,
        }) => output::format_outcome(
            &CliOutcome::Applied(json!({
                "teleportId": record.teleport_id,
                "sourceThreadId": record.thread_id,
                "destinationThreadId": record.destination_thread_id,
                "targetNodeId": record.target_node_id,
                "sourceArchived": record.source_archived,
                "autoResumeProhibited": record.auto_resume_prohibited,
                "continueWith": record.continue_with,
                "continueWithDelivered": continue_with_delivered,
                "continueWithError": continue_with_error,
            })),
            None,
            json_mode,
        ),
        Ok(TeleportCliResult::ReconciliationRequired { record }) => {
            if json_mode {
                let mut payload = json!({
                    "status": "reconciliation_required",
                    "outcome": "unknown",
                    "sourceArchived": record.source_archived,
                    "autoResumeProhibited": record.auto_resume_prohibited,
                    "reconciliation": record.reconciliation,
                });
                crate::control::redact_value(&mut payload, &[]);
                CliOutput {
                    stdout: payload.to_string(),
                    stderr: String::new(),
                    exit_code: EXIT_NEEDS_APPROVAL,
                }
            } else {
                let msg = format!(
                    "Teleport outcome UNKNOWN for thread {} -> {}. Source remains archived (auto-resume prohibited). Run `goat2 thread teleport {} --resume` or reconcile explicitly.",
                    record.thread_id, record.target_node_id, record.thread_id
                );
                CliOutput {
                    stdout: scrub_text(&msg, &[]),
                    stderr: String::new(),
                    exit_code: EXIT_NEEDS_APPROVAL,
                }
            }
        }
        Err(outcome) => output::format_outcome(&outcome, None, json_mode),
    }
}

pub async fn execute_move_output(
    data_dir: &Path,
    args: &ThreadMoveArgs,
    json_mode: bool,
) -> CliOutput {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(outcome) => return output::format_outcome(&outcome, None, json_mode),
    };
    let outcome = execute_move_with_client(&mut client, args).await;
    client.send_close().await;
    match outcome {
        Ok(payload) => output::format_outcome(&CliOutcome::Applied(payload), None, json_mode),
        Err(err) => output::format_outcome(&err, None, json_mode),
    }
}

pub(crate) async fn execute_move_with_client(
    client: &mut HostClient,
    args: &ThreadMoveArgs,
) -> Result<Value, CliOutcome> {
    let req_id = client.next_id("move-project");
    let wire = CrossProjectMoveWireRequest {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        thread_id: ThreadId::new(&args.thread_id),
        project_id: args.project_id.as_deref().map(ProjectId::new),
        machine: args.machine_node_id.as_ref().map(|node_id| MachineRef {
            node_id: node_id.clone(),
            name: node_id.clone(),
        }),
    };
    let frame = wire
        .into_client_frame()
        .map_err(|err| CliOutcome::error(err.code, err.message))?;
    let value = client
        .send_command(&req_id, &frame, COMMAND_TIMEOUT)
        .await?;
    let moved_id = value
        .and_then(|v| v.thread_id)
        .map_or_else(|| args.thread_id.clone(), |id| id.as_str().to_owned());
    Ok(json!({
        "threadId": moved_id,
        "projectId": args.project_id,
        "historyPreserved": true,
    }))
}

#[cfg(test)]
#[path = "teleport_cmd_tests.rs"]
mod tests;
