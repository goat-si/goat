//! Agent-initiated workspace teleport (`--continue-with` + fail-closed split-brain guard)
//! and cross-project thread move helpers for the MCP surface.

use std::path::Path;

use goat2_contracts::{ProjectId, RuntimeMode, ThreadCard, ThreadId};
use goat2_host_ports::core::{branch::BranchTree, fork::source::read_source_lines};
use goat2_host_ports::thread_actions::move_project::{self as move_rules, MoveTarget};
use goat2_host_store::ThreadStore;
use goat2_host_worktree::carry::teleport::{
    ContinueWithNote, DEFAULT_GRACE_SHUTDOWN_SECS, ReconciliationResolution, TeleportDriver,
    TeleportError, TeleportExecutionOutcome, TeleportLedger, TeleportRefusal, TeleportRequest,
    run_teleport,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceResult};

/// Closed input payload for agent-initiated workspace teleport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceTeleportArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub target_host: String,
    /// Must be explicitly `true`; omitted or `false` is refused fail-closed.
    #[serde(default)]
    pub confirm: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_shutdown_secs: Option<u64>,
    pub client_request_id: String,
}

/// Closed input payload for moving an existing thread cleanly into another project's workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMoveProjectArgs {
    pub thread_id: ThreadId,
    /// `Some(project_id)` moves into that project; `None` detaches back to the default workspace.
    #[serde(default)]
    pub target_project_id: Option<ProjectId>,
    pub target_workspace_root: String,
    pub client_request_id: String,
}

/// Receipt returned after moving a thread (and its side chats) cleanly across projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMoveProjectReceipt {
    pub thread_id: ThreadId,
    pub previous_project_id: Option<ProjectId>,
    pub project_id: Option<ProjectId>,
    pub previous_workspace_root: String,
    pub workspace_root: String,
    pub moved_side_chat_ids: Vec<ThreadId>,
    pub preserved_history_events: usize,
    pub session_carryover_armed: bool,
    pub sequence: u64,
}

fn valid_nonblank(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

fn map_teleport_error(err: TeleportError) -> SurfaceResult {
    let (code, retryable) = match err.refusal {
        TeleportRefusal::Unconfirmed
        | TeleportRefusal::QueuedMessagesPending
        | TeleportRefusal::SplitBrainGuardActive => (ErrorCode::FailedPrecondition, false),
        TeleportRefusal::GraceShutdownTimedOut => (ErrorCode::Timeout, true),
        TeleportRefusal::InvalidContinueWith | TeleportRefusal::InvalidRequest => {
            (ErrorCode::InvalidRequest, false)
        }
        TeleportRefusal::TransferFailed => (ErrorCode::Unavailable, true),
        TeleportRefusal::DestinationRefused => (ErrorCode::FailedPrecondition, false),
        TeleportRefusal::PersistenceFailed => (ErrorCode::Internal, false),
    };
    SurfaceResult::err(code, err.refusal.code(), err.detail, retryable)
}

/// Executes a confirmation-gated agent-initiated workspace teleport using [`TeleportLedger`]
/// and [`TeleportDriver`]. Refuses non-full-access callers, unconfirmed requests, queued messages,
/// and split-brain auto-resume attempts fail-closed.
pub async fn execute_workspace_teleport(
    ledger: &TeleportLedger,
    driver: &dyn TeleportDriver,
    caller: &Caller,
    caller_runtime_mode: &RuntimeMode,
    source_node_id: &str,
    args: WorkspaceTeleportArgs,
    now_ms: u64,
) -> SurfaceResult {
    if !matches!(caller_runtime_mode, RuntimeMode::FullAccess) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_required",
            "Workspace teleport requires full-access runtime mode.",
            false,
        );
    }
    if !valid_nonblank(&args.client_request_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId is required.",
            false,
        );
    }
    if !args.confirm {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            TeleportRefusal::Unconfirmed.code(),
            "Workspace teleport requires explicit confirmation (confirm: true); refused fail-closed.",
            false,
        );
    }
    if !valid_nonblank(&args.target_host) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "targetHost is required.",
            false,
        );
    }
    let continue_with = match args.continue_with.as_deref() {
        Some(raw) => match ContinueWithNote::parse(raw) {
            Ok(note) => Some(note),
            Err(err) => return map_teleport_error(err),
        },
        None => None,
    };
    let target_thread = args.thread_id.unwrap_or_else(|| caller.thread_id.clone());
    let request = TeleportRequest {
        teleport_id: args.client_request_id,
        thread_id: target_thread.as_str().to_owned(),
        source_node_id: source_node_id.to_owned(),
        target_node_id: args.target_host,
        confirmed: args.confirm,
        continue_with,
        grace_shutdown_secs: args
            .grace_shutdown_secs
            .unwrap_or(DEFAULT_GRACE_SHUTDOWN_SECS),
    };

    match run_teleport(ledger, driver, request, now_ms).await {
        Ok(TeleportExecutionOutcome::Completed(record)) => SurfaceResult::ok(json!({
            "status": "completed",
            "teleportId": record.teleport_id,
            "sourceThreadId": record.thread_id,
            "destinationThreadId": record.destination_thread_id,
            "destinationWorktree": record.destination_worktree,
            "targetHost": record.target_node_id,
            "sourceArchived": record.source_archived,
            "autoResumeProhibited": record.auto_resume_prohibited,
            "continueWith": record.continue_with,
            "graceShutdown": record.grace_shutdown,
        })),
        Ok(TeleportExecutionOutcome::ReconciliationRequired(record)) => SurfaceResult::ok(json!({
            "status": "reconciliation_required",
            "outcome": "unknown",
            "teleportId": record.teleport_id,
            "sourceThreadId": record.thread_id,
            "targetHost": record.target_node_id,
            "sourceArchived": record.source_archived,
            "autoResumeProhibited": record.auto_resume_prohibited,
            "reconciliation": record.reconciliation,
        })),
        Err(err) => map_teleport_error(err),
    }
}

/// Checks the durable split-brain guard before allowing a source thread to resume or start turns.
pub fn guard_source_execution_surface(
    ledger: &TeleportLedger,
    thread_id: &ThreadId,
) -> Result<(), Box<SurfaceResult>> {
    ledger
        .guard_source_execution(thread_id.as_str())
        .map_err(|err| Box::new(map_teleport_error(err)))
}

/// Applies an explicit operator/agent reconciliation decision for an unknown teleport outcome.
pub fn reconcile_workspace_teleport(
    ledger: &TeleportLedger,
    thread_id: &ThreadId,
    resolution: ReconciliationResolution,
    now_ms: u64,
) -> SurfaceResult {
    match ledger.reconcile(thread_id.as_str(), resolution, now_ms) {
        Ok(record) => SurfaceResult::ok(json!({
            "status": "reconciled",
            "teleportId": record.teleport_id,
            "threadId": record.thread_id,
            "phase": record.phase,
            "sourceArchived": record.source_archived,
            "autoResumeProhibited": record.auto_resume_prohibited,
            "destinationThreadId": record.destination_thread_id,
        })),
        Err(err) => map_teleport_error(err),
    }
}

fn thread_has_pending_work(store: &dyn ThreadStore, card: &ThreadCard) -> bool {
    if card.active_run_id.is_some() {
        return true;
    }
    store.fold(&card.id).is_some_and(|fold| {
        !fold.held_inputs.is_empty()
            || fold
                .queued_inputs
                .iter()
                .any(|input| !fold.active_run_input_ids.contains(&input.input_id))
    })
}

fn folder_differs(current_cwd: &str, target_root: &Path) -> bool {
    match (
        std::fs::canonicalize(Path::new(current_cwd)),
        std::fs::canonicalize(target_root),
    ) {
        (Ok(now), Ok(then)) => now != then,
        _ => true,
    }
}

fn refusal_to_surface(refusal: crate::api::Refusal) -> SurfaceResult {
    let err = crate::api::command_error(refusal.code, refusal.message);
    SurfaceResult::err(err.code, err.reason, err.message, err.retryable)
}

/// Moves an existing thread (and any attached side chats) cleanly into another project's
/// workspace while preserving full append-only thread history, metadata, and session continuity.
pub fn move_thread_to_project(
    store: &dyn ThreadStore,
    args: &ThreadMoveProjectArgs,
    ceiling: Option<&RuntimeMode>,
) -> SurfaceResult {
    if !valid_nonblank(&args.client_request_id)
        || !valid_nonblank(args.thread_id.as_str())
        || args.target_workspace_root.trim().is_empty()
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "threadId, targetWorkspaceRoot, and clientRequestId are required.",
            false,
        );
    }

    let target_path = Path::new(&args.target_workspace_root);
    let canonical_target = match std::fs::canonicalize(target_path) {
        Ok(p) if p.is_dir() => p,
        _ => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "folder_unavailable",
                "Target project workspace folder does not exist or is not a directory.",
                false,
            );
        }
    };
    let canonical_root_str = canonical_target.display().to_string();
    let target = MoveTarget {
        project_id: args.target_project_id.clone(),
        root: canonical_root_str.clone(),
    };

    let Some(main_card) = store.card(&args.thread_id) else {
        return refusal_to_surface(move_rules::missing());
    };
    if let Err(refusal) = move_rules::check(&main_card, false, ceiling) {
        return refusal_to_surface(refusal);
    }

    let previous_project_id = main_card.project_id.clone();
    let previous_workspace_root = main_card.resolved_cwd().to_owned();

    // Gather all side chats + main thread and validate every single one BEFORE writing anything.
    let mut participants: Vec<(ThreadCard, bool)> = store
        .cards()
        .into_iter()
        .filter(|card| card.side_chat_of.as_ref() == Some(&args.thread_id) && !target.holds(card))
        .map(|card| (card, true))
        .collect();
    participants.sort_by(|a, b| a.0.id.as_str().cmp(b.0.id.as_str()));
    if !target.holds(&main_card) {
        participants.push((main_card.clone(), false));
    }

    let mut plans = Vec::with_capacity(participants.len());
    for (card, with_main) in &participants {
        if let Err(refusal) = move_rules::check(card, *with_main, ceiling) {
            return refusal_to_surface(refusal);
        }
        if thread_has_pending_work(store, card) {
            return refusal_to_surface(move_rules::busy());
        }
        let lines = match read_source_lines(store, &card.id) {
            Ok(lines) => lines,
            Err(err) => {
                return SurfaceResult::err(ErrorCode::Internal, "internal", err.message, false);
            }
        };
        let new_folder = folder_differs(card.resolved_cwd(), &canonical_target);
        let loses_session = move_rules::loses_session(card);
        let head = if new_folder && loses_session {
            let active_head = BranchTree::from_lines(&lines, None).active_head;
            if let Err(refusal) = move_rules::keeps_history(card, active_head.as_ref()) {
                return refusal_to_surface(refusal);
            }
            active_head
        } else {
            None
        };
        let events = match move_rules::events(card, &target, new_folder, head) {
            Ok(events) => events,
            Err(refusal) => return refusal_to_surface(refusal),
        };
        plans.push((
            card.id.clone(),
            *with_main,
            lines.len(),
            new_folder && loses_session,
            events,
        ));
    }

    let mut moved_side_chat_ids = Vec::new();
    let mut main_preserved_history = read_source_lines(store, &args.thread_id)
        .map(|l| l.len())
        .unwrap_or(0);
    let mut main_carryover_armed = false;

    for (id, with_main, history_len, carryover_armed, events) in plans {
        if !events.is_empty()
            && let Err(err) = store.append(&id, events)
        {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to append cross-project move events for `{id}`: {err}"),
                false,
            );
        }
        if with_main {
            moved_side_chat_ids.push(id);
        } else {
            main_preserved_history = history_len;
            main_carryover_armed = carryover_armed;
        }
    }

    let Some(updated) = store.card(&args.thread_id) else {
        return refusal_to_surface(move_rules::missing());
    };
    let receipt = ThreadMoveProjectReceipt {
        thread_id: updated.id,
        previous_project_id,
        project_id: updated.project_id,
        previous_workspace_root,
        workspace_root: canonical_root_str,
        moved_side_chat_ids,
        preserved_history_events: main_preserved_history,
        session_carryover_armed: main_carryover_armed,
        sequence: updated.applied_seq,
    };
    SurfaceResult::ok(receipt)
}

#[cfg(test)]
#[path = "teleport_tests.rs"]
mod tests;
