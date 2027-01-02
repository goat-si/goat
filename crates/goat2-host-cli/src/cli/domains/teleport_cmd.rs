//! `goat2 thread teleport` and `goat2 thread move`: confirmation-gated workspace teleport with
//! `--continue-with` handoff notes, fail-closed queue & split-brain guards, and cross-project
//! thread move preserving full history and metadata.

use std::path::Path;

use goat2_contracts::{
    ClientFrame, InputMode, MachineRef, ProjectId, ThreadId, ThreadOffloadPhase,
    ThreadQueueSnapshot,
};
use goat2_host_peer::teleport::CrossProjectMoveWireRequest;
use goat2_host_worktree::carry::teleport::{
    ContinueWithNote, DEFAULT_GRACE_SHUTDOWN_SECS, MAX_GRACE_SHUTDOWN_SECS,
    MIN_GRACE_SHUTDOWN_SECS, ReconciliationResolution, ReconciliationState, TeleportLedger,
    TeleportPhase, TeleportRecord, TeleportRefusal,
};
use serde_json::{Value, json};

use super::super::args::ParseError;
use super::super::client::{COMMAND_TIMEOUT, HostClient, scrub_text};
use super::super::{CliOutcome, CliOutput, EXIT_NEEDS_APPROVAL, EXIT_OK, output};

const TELEPORT_USAGE: &str = "usage: goat2 thread teleport <thread_id> (--to <target_node_id> [--source <source_node_id>] [--continue-with <note>] [--grace-secs <secs>] [--confirm] | --status | --reconcile-confirmed <dest_thread_id> | --reconcile-absent <note>)";
const MOVE_USAGE: &str = "usage: goat2 thread move <thread_id> (--project <project_id> | --clear-project) [--machine <node_id>]";

/// Action selected for `goat2 thread teleport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadTeleportAction {
    Execute {
        target_node_id: String,
        source_node_id: Option<String>,
        continue_with: Option<String>,
        grace_shutdown_secs: u64,
        confirm: bool,
    },
    Status,
    ReconcileConfirmed {
        destination_thread_id: String,
    },
    ReconcileAbsent {
        operator_note: String,
    },
}

/// Parsed arguments for `goat2 thread teleport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadTeleportArgs {
    pub thread_id: String,
    pub action: ThreadTeleportAction,
}

/// Parsed arguments for `goat2 thread move`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMoveArgs {
    pub thread_id: String,
    /// `Some(project_id)` moves into that project; `None` clears the project assignment.
    pub project_id: Option<String>,
    pub machine_node_id: Option<String>,
}

fn require_value<'a>(
    flag: &str,
    inline: Option<&'a str>,
    iter: &mut std::slice::Iter<'a, String>,
    json: bool,
) -> Result<String, ParseError> {
    let val = inline
        .map(str::to_owned)
        .or_else(|| iter.next().cloned())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ParseError::new(
                "invalid_arguments",
                format!("{flag} requires a non-empty value"),
                json,
            )
        })?;
    Ok(val)
}

pub fn parse_teleport(tail: &[String], json: bool) -> Result<ThreadTeleportArgs, ParseError> {
    let usage = || ParseError::new("invalid_arguments", TELEPORT_USAGE, json);
    let mut thread_id: Option<String> = None;
    let mut target_node_id: Option<String> = None;
    let mut source_node_id: Option<String> = None;
    let mut continue_with: Option<String> = None;
    let mut grace_shutdown_secs: u64 = DEFAULT_GRACE_SHUTDOWN_SECS;
    let mut confirm = false;
    let mut status = false;
    let mut reconcile_confirmed: Option<String> = None;
    let mut reconcile_absent: Option<String> = None;

    let mut iter = tail.iter();
    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') {
            if thread_id.is_some() || arg.trim().is_empty() {
                return Err(usage());
            }
            thread_id = Some(arg.clone());
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        match flag {
            "--confirm" => {
                if inline.is_some() {
                    return Err(usage());
                }
                confirm = true;
            }
            "--status" => {
                if inline.is_some() {
                    return Err(usage());
                }
                status = true;
            }
            "--to" => target_node_id = Some(require_value("--to", inline, &mut iter, json)?),
            "--source" => {
                source_node_id = Some(require_value("--source", inline, &mut iter, json)?);
            }
            "--continue-with" => {
                continue_with = Some(require_value("--continue-with", inline, &mut iter, json)?);
            }
            "--grace-secs" => {
                let raw = require_value("--grace-secs", inline, &mut iter, json)?;
                let parsed: u64 = raw.parse().map_err(|_| {
                    ParseError::new(
                        "invalid_arguments",
                        "--grace-secs must be a positive integer",
                        json,
                    )
                })?;
                if !(MIN_GRACE_SHUTDOWN_SECS..=MAX_GRACE_SHUTDOWN_SECS).contains(&parsed) {
                    return Err(ParseError::new(
                        "invalid_arguments",
                        format!(
                            "--grace-secs must be between {MIN_GRACE_SHUTDOWN_SECS} and {MAX_GRACE_SHUTDOWN_SECS}"
                        ),
                        json,
                    ));
                }
                grace_shutdown_secs = parsed;
            }
            "--reconcile-confirmed" => {
                reconcile_confirmed = Some(require_value(
                    "--reconcile-confirmed",
                    inline,
                    &mut iter,
                    json,
                )?);
            }
            "--reconcile-absent" => {
                reconcile_absent = Some(require_value(
                    "--reconcile-absent",
                    inline,
                    &mut iter,
                    json,
                )?);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!("unknown option for thread teleport: {flag}; {TELEPORT_USAGE}"),
                    json,
                ));
            }
        }
    }

    let thread_id = thread_id.ok_or_else(usage)?;
    let mode_count = usize::from(status)
        + usize::from(reconcile_confirmed.is_some())
        + usize::from(reconcile_absent.is_some())
        + usize::from(target_node_id.is_some());
    if mode_count != 1 {
        return Err(usage());
    }
    let action = if status {
        ThreadTeleportAction::Status
    } else if let Some(destination_thread_id) = reconcile_confirmed {
        ThreadTeleportAction::ReconcileConfirmed {
            destination_thread_id,
        }
    } else if let Some(operator_note) = reconcile_absent {
        ThreadTeleportAction::ReconcileAbsent { operator_note }
    } else {
        ThreadTeleportAction::Execute {
            target_node_id: target_node_id.ok_or_else(usage)?,
            source_node_id,
            continue_with,
            grace_shutdown_secs,
            confirm,
        }
    };
    Ok(ThreadTeleportArgs { thread_id, action })
}

pub fn parse_move(tail: &[String], json: bool) -> Result<ThreadMoveArgs, ParseError> {
    let usage = || ParseError::new("invalid_arguments", MOVE_USAGE, json);
    let mut thread_id: Option<String> = None;
    let mut project_id: Option<String> = None;
    let mut clear_project = false;
    let mut machine_node_id: Option<String> = None;

    let mut iter = tail.iter();
    while let Some(arg) = iter.next() {
        if !arg.starts_with('-') {
            if thread_id.is_some() || arg.trim().is_empty() {
                return Err(usage());
            }
            thread_id = Some(arg.clone());
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        match flag {
            "--project" => {
                project_id = Some(require_value("--project", inline, &mut iter, json)?);
            }
            "--clear-project" => {
                if inline.is_some() {
                    return Err(usage());
                }
                clear_project = true;
            }
            "--machine" => {
                machine_node_id = Some(require_value("--machine", inline, &mut iter, json)?);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid_arguments",
                    format!("unknown option for thread move: {flag}; {MOVE_USAGE}"),
                    json,
                ));
            }
        }
    }

    let thread_id = thread_id.ok_or_else(usage)?;
    if clear_project == project_id.is_some() {
        return Err(usage());
    }
    Ok(ThreadMoveArgs {
        thread_id,
        project_id,
        machine_node_id,
    })
}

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
        ThreadTeleportAction::Status => execute_status(data_dir, &args.thread_id, json_mode),
        ThreadTeleportAction::ReconcileConfirmed {
            destination_thread_id,
        } => execute_reconcile(
            data_dir,
            &args.thread_id,
            ReconciliationResolution::ConfirmedAtDestination {
                destination_thread_id: destination_thread_id.clone(),
                destination_worktree: None,
            },
            now_ms,
            json_mode,
        ),
        ThreadTeleportAction::ReconcileAbsent { operator_note } => execute_reconcile(
            data_dir,
            &args.thread_id,
            ReconciliationResolution::VerifiedAbsentAtDestination {
                operator_note: operator_note.clone(),
            },
            now_ms,
            json_mode,
        ),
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
            )
            .await;
            client.send_close().await;
            format_teleport_result(result, json_mode)
        }
    }
}

fn execute_status(data_dir: &Path, thread_id: &str, json_mode: bool) -> CliOutput {
    let ledger = TeleportLedger::open(data_dir);
    match ledger.load(thread_id) {
        Ok(Some(record)) => {
            let needs_reconciliation = record.requires_reconciliation();
            let payload = json!({
                "status": if needs_reconciliation { "reconciliation_required" } else { "ok" },
                "record": record,
            });
            if json_mode {
                CliOutput {
                    stdout: payload.to_string(),
                    stderr: String::new(),
                    exit_code: if needs_reconciliation {
                        EXIT_NEEDS_APPROVAL
                    } else {
                        EXIT_OK
                    },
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
                    exit_code: if needs_reconciliation {
                        EXIT_NEEDS_APPROVAL
                    } else {
                        EXIT_OK
                    },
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

fn execute_reconcile(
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

#[allow(clippy::too_many_arguments)] // -- keeps CLI entrypoint and test seam sharing one explicit argument list
pub(crate) async fn execute_teleport_with_client(
    data_dir: &Path,
    client: &mut HostClient,
    thread_id: &str,
    target_node_id: &str,
    source_node_id: Option<&str>,
    continue_with: Option<&str>,
    _grace_shutdown_secs: u64,
    confirm: bool,
    now_ms: u64,
) -> Result<TeleportCliResult, CliOutcome> {
    let note = preflight_teleport_local(data_dir, thread_id, confirm, continue_with)?;
    let ledger = TeleportLedger::open(data_dir);

    // 1. Refuse fail-closed when unpaused or held messages sit waiting in queue.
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
    if let Some(queue_state) = queue_val
        .and_then(|v| v.queue_state)
        .map(|boxed| *boxed)
        .as_ref()
    {
        check_queue_snapshot(queue_state)?;
    }

    let source_node = source_node_id.unwrap_or("local").to_owned();
    let teleport_id = client.next_id("teleport");
    let dispatch_request_id = format!("teleport-dispatch-{teleport_id}");

    // 2. Arm the durable split-brain guard BEFORE dispatching OffloadThread.
    let mut record = TeleportRecord {
        teleport_id: teleport_id.clone(),
        thread_id: thread_id.to_owned(),
        source_node_id: source_node.clone(),
        target_node_id: target_node_id.to_owned(),
        dispatch_request_id: dispatch_request_id.clone(),
        phase: TeleportPhase::Dispatched,
        source_archived: true,
        auto_resume_prohibited: true,
        continue_with: note.as_ref().map(|n| n.as_str().to_owned()),
        destination_thread_id: None,
        destination_worktree: None,
        grace_shutdown: None,
        reconciliation: None,
        last_error: None,
        updated_at_ms: now_ms,
    };
    ledger
        .save(&record)
        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;

    // 3. Dispatch workspace teleport to host.
    let offload_req = client.next_id("offload");
    let offload_frame = ClientFrame::OffloadThread {
        req_id: offload_req.clone(),
        client_request_id: dispatch_request_id.clone(),
        thread_id: ThreadId::new(thread_id),
        machine: None,
        source_node_id: source_node,
        target_node_id: Some(target_node_id.to_owned()),
        abandon: None,
    };

    match client
        .send_command(&offload_req, &offload_frame, COMMAND_TIMEOUT)
        .await
    {
        Ok(Some(value)) => {
            let Some(offload) = value.thread_offload.map(|b| *b) else {
                return record_unknown_outcome(
                    &ledger,
                    &mut record,
                    "host answered offload without a threadOffload payload",
                );
            };
            match offload.phase {
                ThreadOffloadPhase::Moved => {
                    let Some(dest_thread) = offload.new_thread_id else {
                        return record_unknown_outcome(
                            &ledger,
                            &mut record,
                            "host reported moved without naming newThreadId",
                        );
                    };
                    let mut continue_with_delivered = false;
                    if let Some(note_val) = &note {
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
                        client
                            .send_command(&send_req, &send_frame, COMMAND_TIMEOUT)
                            .await?;
                        continue_with_delivered = true;
                    }
                    record.phase = TeleportPhase::Completed;
                    record.destination_thread_id = Some(dest_thread.as_str().to_owned());
                    record.source_archived = true;
                    record.auto_resume_prohibited = true;
                    ledger
                        .save(&record)
                        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                    Ok(TeleportCliResult::Completed {
                        record,
                        continue_with_delivered,
                    })
                }
                ThreadOffloadPhase::Failed | ThreadOffloadPhase::Abandoned => {
                    record.phase = TeleportPhase::AbortedBeforeDispatch;
                    record.source_archived = false;
                    record.auto_resume_prohibited = false;
                    record.last_error = offload.message.clone();
                    ledger
                        .save(&record)
                        .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
                    Err(CliOutcome::error(
                        "teleport_failed",
                        offload
                            .message
                            .unwrap_or_else(|| "workspace teleport failed before start".to_owned()),
                    ))
                }
                _ => record_unknown_outcome(
                    &ledger,
                    &mut record,
                    offload.message.as_deref().unwrap_or(
                        "destination outcome is unknown or still starting; reconciliation required",
                    ),
                ),
            }
        }
        Ok(None) => record_unknown_outcome(
            &ledger,
            &mut record,
            "host returned empty offload response after dispatch",
        ),
        Err(CliOutcome::Error { code, message })
            if matches!(
                code.as_str(),
                "timeout"
                    | "connection_closed"
                    | "connection_error"
                    | "unknown_outcome"
                    | "not_available"
            ) =>
        {
            record_unknown_outcome(&ledger, &mut record, &message)
        }
        Err(outcome) => {
            // Definite pre-start refusal from host (e.g., not_allowed, thread_not_found).
            record.phase = TeleportPhase::AbortedBeforeDispatch;
            record.source_archived = false;
            record.auto_resume_prohibited = false;
            ledger
                .save(&record)
                .map_err(|err| CliOutcome::error(err.refusal.code(), err.detail))?;
            Err(outcome)
        }
    }
}

fn check_queue_snapshot(snapshot: &ThreadQueueSnapshot) -> Result<(), CliOutcome> {
    if !snapshot.queued_inputs.is_empty() {
        let state = if snapshot.held {
            "held queued"
        } else {
            "unpaused queued"
        };
        return Err(CliOutcome::error(
            TeleportRefusal::QueuedMessagesPending.code(),
            format!(
                "Refusing teleport: {} {state} message(s) sit waiting in queue for thread `{}`.",
                snapshot.queued_inputs.len(),
                snapshot.thread_id
            ),
        ));
    }
    Ok(())
}

fn record_unknown_outcome(
    ledger: &TeleportLedger,
    record: &mut TeleportRecord,
    reason: &str,
) -> Result<TeleportCliResult, CliOutcome> {
    // Fail-closed split-brain guard: NEVER auto-resume or restart source.
    let reconciliation = ReconciliationState {
        teleport_id: record.teleport_id.clone(),
        thread_id: record.thread_id.clone(),
        source_node_id: record.source_node_id.clone(),
        target_node_id: record.target_node_id.clone(),
        dispatch_request_id: record.dispatch_request_id.clone(),
        source_archived: true,
        auto_resume_prohibited: true,
        reason: scrub_text(reason, &[]),
        steps: vec![
            format!(
                "Check target host `{}` for continuation thread from `{}`.",
                record.target_node_id, record.dispatch_request_id
            ),
            format!(
                "Run `goat2 thread teleport {} --reconcile-confirmed <dest_thread_id>` if running on target, or `--reconcile-absent <note>` only after verifying absence.",
                record.thread_id
            ),
        ],
    };
    record.phase = TeleportPhase::UnknownOutcomeReconciliationRequired;
    record.source_archived = true;
    record.auto_resume_prohibited = true;
    record.reconciliation = Some(reconciliation);
    record.last_error = Some(scrub_text(reason, &[]));
    ledger
        .save(record)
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
                    "Teleport outcome UNKNOWN for thread {} -> {}. Source remains archived (auto-resume prohibited). Inspect {} and reconcile explicitly.",
                    record.thread_id, record.target_node_id, record.target_node_id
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
