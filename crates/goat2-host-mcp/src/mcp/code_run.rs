//! Universal Code Mode (`goat_run` / `code.run`) execution inside the MCP `Service`
//! (`D-2026-12-01-R` §9.5).
//!
//! Every inner `goat.call` routes through the exact same `Service::call` authorization, approval,
//! and idempotency pipeline as external `goat_call` — zero second permission system.
//! Per-call metadata is propagated strictly via `tokio::task_local!` (`ACTIVE_CODE_CELL_CALL`)
//! for BOTH parallel reads and serialized writes so concurrent outer calls never inherit it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use goat2_contracts::{
    CodeCellApprovalMeta, CodeRunRequest, SCREEN_CELL_WALL_MS, ScreenCellActionKind,
    ScreenRunStatus,
};
use serde_json::{Value, json};

use crate::api::{self, ActiveCodeCellCall, ErrorCode, McpGrant, SurfaceResult};
use crate::mcp::code_cell_images::CellImages;
use crate::mcp::code_mode::{CodeModeTelemetry, emit_code_mode_telemetry};
use crate::mcp::{Service, describe_with_proposals, entry};
use crate::screen::child::{CellRequest, ChildError};
use crate::screen::goat_port::{
    CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
};
use crate::screen::handoff_lease::{self, ReleaseUnopened};
use crate::screen::journal::{
    CellJournalStore, MAX_ARGS_SUMMARY_BYTES, canonical_json, redact_preserving_lines,
    step_fingerprint, truncate_args_summary,
};
use crate::screen::supervisor::SupervisorError;

// The code-cell task-local lives in goat2-host-ports (one copy: the router scopes it, the gates read it).
pub(crate) use goat2_host_ports::mcp::code_run::{ACTIVE_CODE_CELL_CALL, current_active_code_cell};

mod port;
use port::ServiceGoatCallPort;

/// MCP progress sink bound around a `code.run` request when the client passes `_meta.progressToken`.
#[derive(Clone)]
pub(crate) struct ActiveMcpProgress {
    pub(crate) peer: rmcp::Peer<rmcp::RoleServer>,
    pub(crate) token: rmcp::model::ProgressToken,
}

tokio::task_local! {
    /// Per-request MCP progress sink bound around `code.run` (`goat_run`).
    pub(crate) static ACTIVE_MCP_PROGRESS: ActiveMcpProgress;
    pub(crate) static CELL_OUTPUT_TAINT: Arc<AtomicBool>;
}

/// Clone the task-local `ActiveMcpProgress` for the current async task, if present.
pub(crate) fn current_mcp_progress() -> Option<ActiveMcpProgress> {
    ACTIVE_MCP_PROGRESS.try_with(Clone::clone).ok()
}

const MAX_ECHOED_NOTIFICATIONS: usize = 8;
const MAX_ECHOED_NOTIFICATION_BYTES: usize = 2048;
const PROGRESS_FLUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

/// Single ordered FIFO progress queue per cell. Preserves strictly increasing MCP `progress`
/// sequence numbers and flushes (with a bounded timeout) before the `code.run` response returns.
struct OrderedProgressQueue {
    tx: std::sync::Mutex<Option<tokio::sync::mpsc::Sender<(u32, String)>>>,
    handle: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl OrderedProgressQueue {
    fn start<F, Fut>(mut send_fn: F) -> Self
    where
        F: FnMut(u32, String) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(u32, String)>(32);
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handle = tokio::spawn(async move {
            while let Some((seq, msg)) = rx.recv().await {
                send_fn(seq, msg).await;
            }
        });
        Self {
            tx: std::sync::Mutex::new(Some(tx)),
            handle: tokio::sync::Mutex::new(Some(handle)),
            dropped,
        }
    }

    fn start_mcp(sink: ActiveMcpProgress) -> Self {
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mark = failed.clone();
        let mut queue = Self::start(move |seq, msg| {
            let peer = sink.peer.clone();
            let token = sink.token.clone();
            let mark = mark.clone();
            async move {
                if !matches!(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        peer.notify_progress(
                            rmcp::model::ProgressNotificationParam::new(token, f64::from(seq))
                                .with_message(msg),
                        ),
                    )
                    .await,
                    Ok(Ok(()))
                ) {
                    mark.store(true, Ordering::Release);
                }
            }
        });
        queue.dropped = failed;
        queue
    }

    fn enqueue(&self, seq: u32, message: String) {
        if self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_none_or(|tx| tx.try_send((seq, message)).is_err())
        {
            self.dropped.store(true, Ordering::Release);
        }
    }

    async fn flush(&self, max_wait: std::time::Duration) {
        // Closing the sender signals the single drainer task to exit once queued items drain.
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(mut handle) = self.handle.lock().await.take() else {
            return;
        };
        if !matches!(
            tokio::time::timeout(max_wait, &mut handle).await,
            Ok(Ok(()))
        ) {
            self.dropped.store(true, Ordering::Release);
            handle.abort();
        }
    }
}

/// Keep a bounded newest tail of notifications for clients without an MCP `progressToken`,
/// so notifications never crowd out `value` under 8 KiB / 32 KiB outbound caps.
fn echo_notification_tail(notifications: &[String]) -> (Vec<String>, bool) {
    let mut kept_rev = Vec::new();
    let mut total_bytes = 0usize;
    for msg in notifications.iter().rev() {
        if kept_rev.len() >= MAX_ECHOED_NOTIFICATIONS {
            break;
        }
        if total_bytes.saturating_add(msg.len()) > MAX_ECHOED_NOTIFICATION_BYTES {
            break;
        }
        total_bytes = total_bytes.saturating_add(msg.len());
        kept_rev.push(msg.clone());
    }
    let trimmed = kept_rev.len() < notifications.len();
    kept_rev.reverse();
    (kept_rev, trimmed)
}

pub(super) async fn execute_code_run(
    service: &Service,
    breaker: &super::circuit_breaker::McpCircuitBreaker,
    grant: McpGrant,
    caller: &api::Caller,
    request: CodeRunRequest,
) -> SurfaceResult {
    // 1. OS sandbox probe gate (fail-closed on Windows unverified or failed sandbox probe).
    if let Some(reason) = service.host.sandbox_gate_reason() {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "code_mode_unavailable",
            format!("Code Mode (goat_run) is unavailable: {reason}"),
            false,
        );
    }

    // 2. Live provider `codeMode == Off` check so disabling takes effect immediately in running
    //    sessions while keeping `tools/list` frozen for prompt-cache stability.
    if service.host.is_code_mode_disabled_live(&grant) {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "code_mode_disabled",
            "Code Mode (goat_run) is turned off: by this provider's Code Mode setting or by the code-mode built-in skill in Settings.",
            false,
        );
    }

    let Some(supervisor) = service.host.screen_supervisor() else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "code_runtime_not_ready",
            "Code Mode cell runtime is not available on this host.",
            false,
        );
    };

    let journal = service
        .host
        .cell_journals()
        .unwrap_or_else(|| Arc::new(CellJournalStore::new()));
    let ephemeral_scripts = service.host.ephemeral_scripts();

    // 3. Fail-closed lineage validation: resuming with an unknown or expired `lineageId` MUST
    //    refuse immediately before spawning any cell so prior steps can never be double-executed.
    let lineage_id = match request.lineage_id.clone() {
        Some(explicit_id) => {
            if !journal.has_lineage(caller.thread_id.as_str(), &explicit_id) {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "journal_missing",
                    "Cannot resume unknown or expired lineageId; inspect state and start a fresh cell without lineageId.",
                    false,
                );
            }
            explicit_id
        }
        None => {
            let fresh = crate::util::new_id("lin");
            journal.create_lineage(caller.thread_id.as_str(), &fresh);
            fresh
        }
    };

    // The journal keeps the answers of earlier steps, without their pictures.
    let replayed_shots = journal
        .completed_steps_meta(caller.thread_id.as_str(), &lineage_id)
        .iter()
        .filter(|step| step.path == "device.screenshot")
        .count();
    let output_taint = CELL_OUTPUT_TAINT.try_with(Arc::clone).ok();
    // A resumed cell can replay a previous read without invoking the port again.
    if let Some(taint) = &output_taint
        && journal
            .completed_steps_meta(caller.thread_id.as_str(), &lineage_id)
            .iter()
            .any(|step| super::is_untrusted_output_path(&step.path))
    {
        taint.store(true, Ordering::Release);
    }

    let ticket = match supervisor.admit(caller.thread_id.as_str()) {
        Ok(ticket) => ticket,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "code_pending_limit",
                err.to_string(),
                false,
            );
        }
    };

    let landed_calls = ticket.landed_calls();
    let private_reads = super::saved_output::PrivateReads::watch(
        service,
        &caller.thread_id,
        &request.code,
        journal.clone(),
        &lineage_id,
        ticket.actions(),
    );
    let cell_id = crate::util::new_id("cell");
    let cell_title = request.title.as_deref().and_then(|raw| {
        let redacted = service.host.redact_text(raw);
        goat2_contracts::validate_safe_cell_title_str(Some(redacted.as_str()))
    });
    let turn_id = caller.run_id.to_string();
    let started = Instant::now();
    let started_at = crate::util::now_rfc3339();
    let args_bytes = request.code.len();
    let mut script = redact_preserving_lines(&request.code, |line| service.host.redact_text(line));
    goat2_contracts::redact_vault_call_text(&mut script);

    let provider_version = service.host.provider_version(&grant);

    let progress_queue = current_mcp_progress().map(OrderedProgressQueue::start_mcp);
    let has_progress_sink = progress_queue.is_some();
    let port = Arc::new(ServiceGoatCallPort {
        service: service.clone(),
        breaker: breaker.clone(),
        grant: grant.clone(),
        caller: caller.clone(),
        output_taint,
        cell_id: cell_id.clone(),
        cell_title: cell_title.clone(),
        lineage_id: lineage_id.clone(),
        redacted_script: std::sync::Mutex::new(Arc::new(script)),
        journal: journal.clone(),
        recorded_calls: std::sync::Mutex::new(Vec::new()),
        inner_calls: AtomicU32::new(0),
        inflight_reads: AtomicU32::new(0),
        parallel_max_inflight: AtomicU32::new(0),
        task_calls: AtomicU32::new(0),
        progress_queue,
        notifications: std::sync::Mutex::new(Vec::new()),
        notifications_dropped: std::sync::atomic::AtomicBool::new(false),
        images: std::sync::Mutex::default(),
    });

    let wall_ms = request
        .limits
        .as_ref()
        .and_then(|l| l.cell_wall_ms)
        .unwrap_or(SCREEN_CELL_WALL_MS);
    let mut limits = serde_json::to_value(request.limits.clone().unwrap_or_default())
        .unwrap_or_else(|_| json!({}));
    if let Some(obj) = limits.as_object_mut() {
        let defaults = crate::screen::goat_port::CodeCellLimits::default();
        obj.entry("callsPerCell".to_owned())
            .or_insert_with(|| json!(defaults.calls_per_cell));
        obj.entry("pendingCalls".to_owned())
            .or_insert_with(|| json!(defaults.pending_calls));
        obj.entry("returnBytes".to_owned())
            .or_insert_with(|| json!(defaults.return_bytes));
        obj.entry("consoleBytes".to_owned())
            .or_insert_with(|| json!(defaults.console_bytes));
    }

    let code_ctx = CodeCellRunContext {
        lineage_id: lineage_id.clone(),
        port: port.clone(),
        journal: journal.clone(),
        turn_task_count: service.host.turn_code_task_count(caller),
    };

    let binding_hints = &crate::screen::ScreenBindingHints::EMPTY;
    let run = supervisor.run(
        ticket,
        CellRequest {
            run_id: caller.run_id.as_str(),
            turn_id: &turn_id,
            cell_id: &cell_id,
            code: &request.code,
            reset: request.reset.unwrap_or(false),
            limits,
            wall_ms: u64::from(wall_ms),
            mode: CellMode::Code,
            code_ctx: Some(code_ctx),
            binding_hints,
            upload_roots: &[],
            // Each goat.call of the cell goes through the router's brain fence on its own.
            brain_deadline: None,
        },
    );
    let router = service.host.engine_router();
    let _unopened = (router.clone()).map(|router| ReleaseUnopened(router, cell_id.clone()));
    let outcome = match &router {
        Some(router) => {
            let cell = (caller.run_id.as_str(), cell_id.as_str());
            handoff_lease::scope(router, &caller.thread_id, cell, run).await
        }
        None => run.await,
    };

    // Before anything else waits: the thread's next cell may run now and see this one's globals.
    drop(private_reads);

    // Drain ordered MCP progress notifications (with bounded wait) BEFORE returning any result.
    port.flush_progress().await;

    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let inner_calls = port.inner_calls.load(Ordering::Acquire);
    let parallel_max_inflight = port.parallel_max_inflight.load(Ordering::Acquire);
    let task_calls = port.task_calls.load(Ordering::Acquire);
    let driver_kind = grant.driver_kind.as_deref().unwrap_or("unknown");

    let (frame, context_reset, poisoned, state_restored_to, needs_human, unknown_outcome) =
        match outcome {
            Ok(res) => (
                res.frame,
                res.context_reset,
                res.poisoned,
                res.state_restored_to,
                res.needs_human,
                res.unknown_outcome,
            ),
            Err(error) => {
                let (status, code, message) = if !landed_calls
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty()
                {
                    (
                        "failed",
                        "unknown_outcome",
                        "A tool call inside the code cell may have landed; inspect state before retrying.",
                    )
                } else {
                    match error {
                        SupervisorError::Stopped => ("stopped", "stopped", "Code cell stopped."),
                        SupervisorError::Child(ChildError::Deadline) => {
                            ("deadline", "deadline", "Code cell deadline exceeded.")
                        }
                        SupervisorError::PendingLimit => (
                            "failed",
                            "pending_limit",
                            "A code cell is already pending for this thread.",
                        ),
                        _ => (
                            "failed",
                            "runtime_unavailable",
                            "The code cell runtime is unavailable.",
                        ),
                    }
                };
                (
                    json!({
                        "status": status,
                        "error": { "code": code, "message": message },
                        "console": []
                    }),
                    false,
                    matches!(error, SupervisorError::Child(ChildError::Deadline)),
                    None,
                    None,
                    None,
                )
            }
        };

    let notifications_lost = frame["notificationsTruncated"] == true
        || port.notifications_dropped.load(Ordering::Acquire)
        || port
            .progress_queue
            .as_ref()
            .is_some_and(|q| q.dropped.load(Ordering::Acquire))
        || (!has_progress_sink
            && echo_notification_tail(
                &port
                    .notifications
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .1);

    let possibly_landed: Vec<u64> = landed_calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .copied()
        .collect();
    let (recorded_calls_snapshot, recorded_total) = {
        let mut calls = port
            .recorded_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Mark any in-flight calls interrupted by deadline/stop/abort as stopped so a finished
        // timeline row never displays a permanent spinner.
        for call in calls.iter_mut() {
            if call.status == "running" {
                call.status = "stopped".to_owned();
            }
        }
        let total = calls.len().min(u32::MAX as usize) as u32;
        (calls.clone(), total)
    };
    service
        .host
        .finish_code_run_progress(
            caller,
            &cell_id,
            cell_title.clone(),
            recorded_calls_snapshot,
            recorded_total,
        )
        .await;

    if let Some((step_index, failed_path)) = unknown_outcome {
        service
            .host
            .record_code_cell_item(
                caller,
                &cell_id,
                ScreenRunStatus::Failed,
                ScreenCellActionKind::Input,
                started_at,
                duration_ms,
            )
            .await;

        let mut result = SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "Step {step_index} ({failed_path}) in lineage '{lineage_id}' ended with an unknown outcome during a previous abort and cannot be replayed safely. Inspect state and start a fresh cell without lineageId."
            ),
            false,
        );
        if notifications_lost && let SurfaceResult::Error { error } = &mut result {
            error.details = Some(json!({"truncated":["notifications"]}));
        }
        let outbound_bytes = serde_json::to_vec(&result).map_or(0, |v| v.len());
        let max_bytes = crate::mcp::mcp_result_max_bytes(grant.driver_kind.as_deref());
        emit_code_mode_telemetry(&CodeModeTelemetry {
            driver_kind,
            provider_version: provider_version.as_deref(),
            code_mode_exposed: true,
            tool_name: "goat_run",
            status: "unknown_outcome",
            error_reason: Some("unknown_outcome"),
            inner_calls,
            parallel_max_inflight,
            task_calls,
            aborted_needs_human: false,
            completed_before_abort: 0,
            duration_ms,
            args_bytes,
            outbound_bytes,
            truncated: outbound_bytes > max_bytes,
        });
        return result;
    }

    if let Some(mut abort) = needs_human {
        if notifications_lost
            && !abort
                .cell_abort
                .truncated
                .iter()
                .any(|v| v == "notifications")
        {
            abort.cell_abort.truncated.push("notifications".into());
        }
        // Persist strictly source-free ScreenCell row (no source, args, or output).
        service
            .host
            .record_code_cell_item(
                caller,
                &cell_id,
                ScreenRunStatus::Stopped,
                ScreenCellActionKind::Input,
                started_at,
                duration_ms,
            )
            .await;

        let handoff_id = abort.handoff.handoff_id.clone();
        journal.pin_for_request(caller.thread_id.as_str(), &lineage_id, &handoff_id, None);

        let already_bound = ephemeral_scripts
            .as_ref()
            .and_then(|store| store.blob_id_for_request(&handoff_id));
        if already_bound.is_none() {
            let redacted_script = port.redacted_script.lock().unwrap().clone();
            let script_blob_id = ephemeral_scripts.as_ref().map(|store| {
                store.insert(
                    caller.thread_id.as_str(),
                    &handoff_id,
                    redacted_script.as_ref().clone(),
                )
            });
            let meta = CodeCellApprovalMeta {
                cell_id: cell_id.clone(),
                lineage_id: lineage_id.clone(),
                blocked_step: abort.blocked_step,
                blocked_path: abort.blocked_path.clone(),
                blocked_line: abort
                    .blocked_line
                    .filter(|_| redacted_script.as_str() != goat2_contracts::VAULT_STORE_REDACTED),
                blocked_args_summary: abort.cell_abort.blocked_call.args_summary.clone(),
                completed_steps: abort.completed_steps.clone(),
                script_blob_id,
            };
            service
                .host
                .attach_code_cell_approval(caller, &handoff_id, meta)
                .await;
        }

        if !abort.handoff.title.contains(&lineage_id) {
            abort.handoff.title = format!(
                "{} After approval, resume goat_run with the same code and lineageId '{lineage_id}'.",
                abort.handoff.title
            );
        }

        let completed_before_abort = abort.cell_abort.completed_count;
        let result = SurfaceResult::NeedsHuman {
            handoff: abort.handoff,
            next: None,
            cell_abort: Some(Box::new(abort.cell_abort)),
        };
        let outbound_bytes = serde_json::to_vec(&result).map_or(0, |v| v.len());
        let max_bytes = crate::mcp::mcp_result_max_bytes(grant.driver_kind.as_deref());
        emit_code_mode_telemetry(&CodeModeTelemetry {
            driver_kind,
            provider_version: provider_version.as_deref(),
            code_mode_exposed: true,
            tool_name: "goat_run",
            status: "needs_human",
            error_reason: Some("approval_required"),
            inner_calls,
            parallel_max_inflight,
            task_calls,
            aborted_needs_human: true,
            completed_before_abort,
            duration_ms,
            args_bytes,
            outbound_bytes,
            truncated: outbound_bytes > max_bytes,
        });
        return result;
    }

    let status = match frame["status"].as_str() {
        Some("completed") => ScreenRunStatus::Completed,
        Some("stopped" | "aborted") => ScreenRunStatus::Stopped,
        Some("deadline") => ScreenRunStatus::Deadline,
        Some("resource_exhausted" | "output_limit") => ScreenRunStatus::ResourceExhausted,
        _ => ScreenRunStatus::Failed,
    };

    let action = if possibly_landed.is_empty() {
        ScreenCellActionKind::Observe
    } else {
        ScreenCellActionKind::Input
    };
    service
        .host
        .record_code_cell_item(
            caller,
            &cell_id,
            status.clone(),
            action,
            started_at,
            duration_ms,
        )
        .await;

    let mut truncated_flags = Vec::new();
    if frame["valueTruncated"] == true {
        truncated_flags.push("value");
    }
    if frame["consoleTruncated"] == true {
        truncated_flags.push("console");
    }
    if notifications_lost {
        truncated_flags.push("notifications");
    }
    if context_reset {
        truncated_flags.push("context_reset");
    }

    // Keep the model-facing MCP result compact (count only, never the full innerCalls array) so
    // cells with many inner calls stay well under Antigravity's 8 KiB outbound cap without
    // truncating the script's return value; the UI receives full innerCalls via CellRecovery.
    let mut value = json!({
        "runId": caller.run_id,
        "turnId": turn_id,
        "cellId": cell_id,
        "lineageId": lineage_id,
        "status": status,
        "console": frame["console"],
        "possiblyLandedCallIds": possibly_landed,
        "innerCallsTotal": recorded_total,
    });
    if let Some(ref title) = cell_title {
        value["title"] = json!(title);
    }
    if let Some(res_val) = frame.get("value") {
        value["value"] = res_val.clone();
    }
    if !has_progress_sink {
        let notifications = port
            .notifications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if !notifications.is_empty() {
            let (tail, trimmed) = echo_notification_tail(&notifications);
            if trimmed && !truncated_flags.contains(&"notifications") {
                truncated_flags.push("notifications");
            }
            value["notifications"] = json!(tail);
        }
    }
    if poisoned {
        value["poisoned"] = json!(true);
    }
    if let Some(restored) = state_restored_to {
        value["stateRestoredTo"] = json!(restored);
    }
    if !truncated_flags.is_empty() {
        value["truncated"] = json!(truncated_flags);
    }

    let error_reason = if status != ScreenRunStatus::Completed {
        let code = match status {
            ScreenRunStatus::Stopped => "stopped",
            ScreenRunStatus::Deadline => "deadline",
            ScreenRunStatus::ResourceExhausted => "resource_exhausted",
            _ => frame["error"]["code"]
                .as_str()
                .unwrap_or("downstream_failure"),
        };
        value["error"] = json!({
            "code": code,
            "message": frame["error"]["message"],
            "effectStarted": frame["error"]["effectStarted"].as_bool().unwrap_or(false) || !possibly_landed.is_empty(),
            "nextStep": frame["error"]["nextStep"].as_str().unwrap_or("Inspect the cell error and retry if appropriate."),
            "cellId": cell_id,
        });
        Some(code.to_owned())
    } else {
        None
    };

    let images = std::mem::take(
        &mut *port
            .images
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
    .attach(
        status == ScreenRunStatus::Completed,
        replayed_shots,
        &mut value,
    );
    let result = SurfaceResult::Ok {
        value,
        meta: None,
        images,
    };
    let outbound_bytes = serde_json::to_vec(&result).map_or(0, |v| v.len());
    let max_bytes = crate::mcp::mcp_result_max_bytes(grant.driver_kind.as_deref());
    let status_label = match status {
        ScreenRunStatus::Completed => "completed",
        ScreenRunStatus::Stopped => "stopped",
        ScreenRunStatus::Deadline => "deadline",
        ScreenRunStatus::ResourceExhausted => "resource_exhausted",
        ScreenRunStatus::Failed | ScreenRunStatus::Unknown(_) => "failed",
    };

    emit_code_mode_telemetry(&CodeModeTelemetry {
        driver_kind,
        provider_version: provider_version.as_deref(),
        code_mode_exposed: true,
        tool_name: "goat_run",
        status: status_label,
        error_reason: error_reason.as_deref(),
        inner_calls,
        parallel_max_inflight,
        task_calls,
        aborted_needs_human: false,
        completed_before_abort: 0,
        duration_ms,
        args_bytes,
        outbound_bytes,
        truncated: outbound_bytes > max_bytes,
    });

    result
}

#[cfg(test)]
mod tests;
