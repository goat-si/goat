//! Universal Code Mode (`goat_run` / `code.run`) execution inside the MCP `Service`
//! (`D-2026-12-01-R` §9.5).
//!
//! Every inner `goat.call` routes through the exact same `Service::call` authorization, approval,
//! and idempotency pipeline as external `goat_call` — zero second permission system.
//! Per-call metadata is propagated strictly via `tokio::task_local!` (`ACTIVE_CODE_CELL_CALL`)
//! for BOTH parallel reads and serialized writes so concurrent outer calls never inherit it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use goat2_contracts::{
    CodeCellApprovalMeta, CodeRunRequest, SCREEN_CELL_WALL_MS, ScreenCellActionKind,
    ScreenRunStatus,
};
use serde_json::{Value, json};

use crate::api::{self, ActiveCodeCellCall, ErrorCode, McpGrant, SurfaceResult};
use crate::mcp::code_mode::{CodeModeTelemetry, emit_code_mode_telemetry};
use crate::mcp::{Service, describe, entry};
use crate::screen::child::{CellRequest, ChildError};
use crate::screen::goat_port::{
    CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
};
use crate::screen::journal::{
    CellJournalStore, MAX_ARGS_SUMMARY_BYTES, canonical_json, redact_preserving_lines,
    step_fingerprint, truncate_args_summary,
};
use crate::screen::supervisor::SupervisorError;

tokio::task_local! {
    /// Per-call Code Mode context bound strictly to the future of one inner `Service::call`
    /// (both parallel reads and serialized writes).
    pub(crate) static ACTIVE_CODE_CELL_CALL: ActiveCodeCellCall;
}

/// Clone the task-local `ActiveCodeCellCall` for the current async task, if running inside a
/// `goat_run` cell call. Must be read on the async task BEFORE entering `spawn_blocking`.
pub(crate) fn current_active_code_cell() -> Option<ActiveCodeCellCall> {
    ACTIVE_CODE_CELL_CALL.try_with(Clone::clone).ok()
}

/// MCP progress sink bound around a `code.run` request when the client passes `_meta.progressToken`.
#[derive(Clone)]
pub(crate) struct ActiveMcpProgress {
    pub(crate) peer: rmcp::Peer<rmcp::RoleServer>,
    pub(crate) token: rmcp::model::ProgressToken,
}

tokio::task_local! {
    /// Per-request MCP progress sink bound around `code.run` (`goat_run`).
    pub(crate) static ACTIVE_MCP_PROGRESS: ActiveMcpProgress;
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
}

impl OrderedProgressQueue {
    fn start<F, Fut>(mut send_fn: F) -> Self
    where
        F: FnMut(u32, String) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(u32, String)>(32);
        let handle = tokio::spawn(async move {
            while let Some((seq, msg)) = rx.recv().await {
                send_fn(seq, msg).await;
            }
        });
        Self {
            tx: std::sync::Mutex::new(Some(tx)),
            handle: tokio::sync::Mutex::new(Some(handle)),
        }
    }

    fn start_mcp(sink: ActiveMcpProgress) -> Self {
        Self::start(move |seq, msg| {
            let peer = sink.peer.clone();
            let token = sink.token.clone();
            async move {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    peer.notify_progress(
                        rmcp::model::ProgressNotificationParam::new(token, f64::from(seq))
                            .with_message(msg),
                    ),
                )
                .await;
            }
        })
    }

    fn enqueue(&self, seq: u32, message: String) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.try_send((seq, message));
        }
    }

    async fn flush(&self, max_wait: std::time::Duration) {
        // Closing the sender signals the single drainer task to exit once queued items drain.
        let _ = self.tx.lock().unwrap().take();
        let Some(mut handle) = self.handle.lock().await.take() else {
            return;
        };
        if tokio::time::timeout(max_wait, &mut handle).await.is_err() {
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
        if total_bytes.saturating_add(msg.len()) > MAX_ECHOED_NOTIFICATION_BYTES
            && !kept_rev.is_empty()
        {
            break;
        }
        total_bytes = total_bytes.saturating_add(msg.len());
        kept_rev.push(msg.clone());
    }
    let trimmed = kept_rev.len() < notifications.len();
    kept_rev.reverse();
    (kept_rev, trimmed)
}

struct ReadInflightGuard<'a>(&'a AtomicU32);
impl Drop for ReadInflightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct ServiceGoatCallPort {
    service: Service,
    /// Shared host circuit breaker so inner cell calls respect open circuits and contribute
    /// failures to the host breaker across cells and direct `goat_call` invocations.
    breaker: super::circuit_breaker::McpCircuitBreaker,
    grant: McpGrant,
    caller: api::Caller,
    cell_id: String,
    lineage_id: String,
    redacted_script: Arc<String>,
    journal: Arc<CellJournalStore>,
    inner_calls: AtomicU32,
    inflight_reads: AtomicU32,
    parallel_max_inflight: AtomicU32,
    task_calls: AtomicU32,
    progress_queue: Option<OrderedProgressQueue>,
    notifications: std::sync::Mutex<Vec<String>>,
}

impl ServiceGoatCallPort {
    async fn flush_progress(&self) {
        if let Some(queue) = self.progress_queue.as_ref() {
            queue.flush(PROGRESS_FLUSH_TIMEOUT).await;
        }
    }
    fn surface_to_outcome(res: SurfaceResult, is_read_only: bool) -> GoatCallOutcome {
        match res {
            SurfaceResult::Ok { value, .. } => GoatCallOutcome::Ok { value },
            SurfaceResult::NeedsHuman { handoff, next, .. } => {
                GoatCallOutcome::NeedsHuman { handoff, next }
            }
            SurfaceResult::Error { error } => {
                let code_str = serde_json::to_value(error.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "internal".to_owned());
                let effect_started = match error.code {
                    ErrorCode::InvalidRequest
                    | ErrorCode::PermissionDenied
                    | ErrorCode::NotFound
                    | ErrorCode::FailedPrecondition
                    | ErrorCode::Unauthenticated => false,
                    ErrorCode::UnknownOutcome => true,
                    ErrorCode::Timeout => !is_read_only,
                    _ => !is_read_only && !error.retryable,
                };
                GoatCallOutcome::Error {
                    code: code_str,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    effect_started,
                }
            }
        }
    }
}

#[async_trait::async_trait]
impl GoatCallPort for ServiceGoatCallPort {
    fn canonical_path(&self, raw: &str) -> Option<String> {
        if matches!(raw, "goat.describe" | "surface.describe" | "goat_describe") {
            return Some("goat.describe".to_owned());
        }
        entry(raw)
            .and_then(|e| e["path"].as_str())
            .map(str::to_owned)
    }

    fn is_read_only(&self, path: &str) -> Option<bool> {
        if matches!(path, "goat.describe" | "surface.describe") {
            return Some(true);
        }
        entry(path)
            .and_then(|e| e["effect"].as_str())
            .map(|effect| effect == "read")
    }

    fn redact_text(&self, text: &str) -> String {
        self.service.host.redact_text(text)
    }

    async fn is_plan_mode(&self) -> bool {
        self.service.host.is_plan_mode(&self.caller).await
    }

    async fn notify(&self, seq: u32, message: String) {
        {
            let mut list = self.notifications.lock().unwrap();
            if list.len() < 32 {
                list.push(message.clone());
            }
        }
        if let Some(queue) = self.progress_queue.as_ref() {
            queue.enqueue(seq, message.clone());
        }
        self.service
            .host
            .emit_code_cell_notify(&self.caller, &self.cell_id, seq, &message)
            .await;
    }

    async fn call(
        &self,
        path: &str,
        mut args: Value,
        idempotency_key: Option<String>,
        meta: CodeCellCallMeta,
    ) -> GoatCallOutcome {
        self.inner_calls.fetch_add(1, Ordering::AcqRel);

        if matches!(path, "goat.describe" | "surface.describe") {
            let fresh_caller = match self.service.host.caller(&self.grant).await {
                Ok(c) => c,
                Err(err) => return Self::surface_to_outcome(err.into(), true),
            };
            // Hide `screen.run` and `code.run` inside a code cell since recursive calls to them
            // are unconditionally refused below.
            let res = describe(&args, &fresh_caller, false, false);
            return Self::surface_to_outcome(res, true);
        }

        let resolved = entry(path);
        let canonical_path = resolved.and_then(|e| e["path"].as_str()).unwrap_or(path);

        if matches!(canonical_path, "code.run" | "screen.run" | "surface.call") {
            return GoatCallOutcome::Error {
                code: "invalid_argument".to_owned(),
                reason: "not_callable_in_code_cell".to_owned(),
                message: format!(
                    "Tool '{canonical_path}' cannot be called recursively inside a goat_run cell."
                ),
                retryable: false,
                effect_started: false,
            };
        }

        if matches!(canonical_path, "task.create" | "thread.start")
            && args
                .get("mode")
                .and_then(Value::as_str)
                .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))
        {
            return GoatCallOutcome::Error {
                code: "invalid_argument".to_owned(),
                reason: "wait_forbidden".to_owned(),
                message: "Blocking wait mode ('mode: \"wait\"') is forbidden inside a goat_run code cell; use mode: 'async' and let GOAT wake you.".to_owned(),
                retryable: false,
                effect_started: false,
            };
        }

        if matches!(canonical_path, "task.create" | "thread.start") {
            self.task_calls.fetch_add(1, Ordering::AcqRel);
        }

        // Compute the call fingerprint BEFORE injecting `clientRequestId` so it stays identical
        // to the journal's `step_fingerprint(canonical_path, &args)` across approval resumes!
        let fingerprint = meta
            .fingerprint
            .unwrap_or_else(|| step_fingerprint(canonical_path, &args));
        let raw_args = canonical_json(&args);
        let redacted_args = self.redact_text(&raw_args);
        let args_summary = Some(truncate_args_summary(
            &redacted_args,
            MAX_ARGS_SUMMARY_BYTES,
        ));

        // Inject host-authoritative lineageId idempotency key when the target accepts
        // `clientRequestId` and the script did not supply one.
        if let (Some(key), Some(reg_entry)) = (idempotency_key.as_deref(), resolved) {
            let accepts_key = reg_entry["idempotency"] == "key"
                || (reg_entry["idempotency"] == "domain"
                    && reg_entry["inputSchema"]["properties"]
                        .get("clientRequestId")
                        .is_some());
            if accepts_key
                && let Some(obj) = args.as_object_mut()
                && !obj.contains_key("clientRequestId")
            {
                obj.insert("clientRequestId".to_owned(), Value::String(key.to_owned()));
            }
        }

        let is_read = resolved
            .and_then(|e| e["effect"].as_str())
            .is_some_and(|eff| eff == "read");

        let _read_guard = if is_read {
            let now = self.inflight_reads.fetch_add(1, Ordering::AcqRel) + 1;
            self.parallel_max_inflight.fetch_max(now, Ordering::AcqRel);
            Some(ReadInflightGuard(&self.inflight_reads))
        } else {
            None
        };

        let completed_steps = self
            .journal
            .completed_steps_meta(self.caller.thread_id.as_str(), &self.lineage_id);
        let active_call = ActiveCodeCellCall {
            cell_id: self.cell_id.clone(),
            lineage_id: self.lineage_id.clone(),
            step_index: meta.step_index.unwrap_or(0),
            path: canonical_path.to_owned(),
            fingerprint,
            call_line: meta.call_line,
            args_summary,
            completed_steps,
            redacted_script: self.redacted_script.clone(),
        };

        // Route directly through the exact same `Service::call` path as external `goat_call`,
        // scoped strictly to this single inner call's tokio task via `ACTIVE_CODE_CELL_CALL`
        // (for BOTH parallel reads and serialized writes).
        let res = ACTIVE_CODE_CELL_CALL
            .scope(
                active_call,
                Box::pin(self.service.call(
                    &self.breaker,
                    self.grant.clone(),
                    canonical_path,
                    args,
                )),
            )
            .await;
        Self::surface_to_outcome(res, is_read)
    }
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
            "Code Mode (goat_run) is disabled for this provider.",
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
    let cell_id = crate::util::new_id("cell");
    let turn_id = caller.run_id.to_string();
    let started = Instant::now();
    let started_at = crate::util::now_rfc3339();
    let args_bytes = request.code.len();
    let redacted_script = Arc::new(redact_preserving_lines(&request.code, |line| {
        service.host.redact_text(line)
    }));
    let provider_version = service.host.provider_version(&grant);

    let progress_queue = current_mcp_progress().map(OrderedProgressQueue::start_mcp);
    let has_progress_sink = progress_queue.is_some();
    let port = Arc::new(ServiceGoatCallPort {
        service: service.clone(),
        breaker: breaker.clone(),
        grant: grant.clone(),
        caller: caller.clone(),
        cell_id: cell_id.clone(),
        lineage_id: lineage_id.clone(),
        redacted_script: redacted_script.clone(),
        journal: journal.clone(),
        inner_calls: AtomicU32::new(0),
        inflight_reads: AtomicU32::new(0),
        parallel_max_inflight: AtomicU32::new(0),
        task_calls: AtomicU32::new(0),
        progress_queue,
        notifications: std::sync::Mutex::new(Vec::new()),
    });

    let wall_ms = request
        .limits
        .as_ref()
        .and_then(|l| l.cell_wall_ms)
        .unwrap_or(SCREEN_CELL_WALL_MS);
    let mut limits = serde_json::to_value(request.limits.clone().unwrap_or_default())
        .unwrap_or_else(|_| json!({}));
    if let Some(obj) = limits.as_object_mut() {
        obj.entry("callsPerCell".to_owned())
            .or_insert_with(|| json!(goat2_contracts::CODE_CALLS_PER_CELL_MAX));
        obj.entry("pendingCalls".to_owned())
            .or_insert_with(|| json!(goat2_contracts::CODE_PENDING_CALLS_MAX));
    }

    let code_ctx = CodeCellRunContext {
        lineage_id: lineage_id.clone(),
        port: port.clone(),
        journal: journal.clone(),
        turn_task_count: service.host.turn_code_task_count(caller),
    };

    let outcome = supervisor
        .run(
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
            },
        )
        .await;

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
                let (status, code, message) = if !landed_calls.lock().unwrap().is_empty() {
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

    let possibly_landed: Vec<u64> = landed_calls.lock().unwrap().iter().copied().collect();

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

        let result = SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "Step {step_index} ({failed_path}) in lineage '{lineage_id}' ended with an unknown outcome during a previous abort and cannot be replayed safely. Inspect state and start a fresh cell without lineageId."
            ),
            false,
        );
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
                blocked_line: abort.blocked_line,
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
    if frame["notificationsTruncated"] == true {
        truncated_flags.push("notifications");
    }
    if context_reset {
        truncated_flags.push("context_reset");
    }

    let mut value = json!({
        "runId": caller.run_id,
        "turnId": turn_id,
        "cellId": cell_id,
        "lineageId": lineage_id,
        "status": status,
        "console": frame["console"],
        "possiblyLandedCallIds": possibly_landed,
    });
    if let Some(res_val) = frame.get("value") {
        value["value"] = res_val.clone();
    }
    if !has_progress_sink {
        let notifications = port.notifications.lock().unwrap().clone();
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

    let result = SurfaceResult::ok(value);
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
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn code_run_ordered_progress_queue_preserves_seq_order_and_flushes_before_return() {
        let delivered = Arc::new(std::sync::Mutex::new(Vec::<(u32, String)>::new()));
        let sink = delivered.clone();
        let queue = OrderedProgressQueue::start(move |seq, msg| {
            let sink = sink.clone();
            async move {
                // Reverse delay: earlier items take longer than later ones. With per-call spawn
                // these would arrive out of order; the ordered queue must strictly preserve FIFO.
                let delay_ms = match seq {
                    1 => 40,
                    2 => 20,
                    _ => 0,
                };
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                sink.lock().unwrap().push((seq, msg));
            }
        });

        queue.enqueue(1, "first".to_owned());
        queue.enqueue(2, "second".to_owned());
        queue.enqueue(3, "third".to_owned());
        queue.flush(Duration::from_secs(2)).await;

        assert_eq!(
            *delivered.lock().unwrap(),
            vec![
                (1, "first".to_owned()),
                (2, "second".to_owned()),
                (3, "third".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn code_run_ordered_progress_queue_flush_bounds_wedged_sink() {
        let queue = OrderedProgressQueue::start(|_seq, _msg| async move {
            std::future::pending::<()>().await;
        });
        queue.enqueue(1, "stuck".to_owned());
        let start = Instant::now();
        queue.flush(Duration::from_millis(50)).await;
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn code_run_echo_notification_tail_caps_entries_and_bytes() {
        let many: Vec<String> = (1..=20).map(|i| format!("msg-{i}")).collect();
        let (tail, trimmed) = echo_notification_tail(&many);
        assert!(trimmed);
        assert_eq!(tail.len(), MAX_ECHOED_NOTIFICATIONS);
        assert_eq!(tail.first().map(String::as_str), Some("msg-13"));
        assert_eq!(tail.last().map(String::as_str), Some("msg-20"));

        let large: Vec<String> = (0..5).map(|i| format!("{i}:{}", "x".repeat(800))).collect();
        let (tail, trimmed) = echo_notification_tail(&large);
        assert!(trimmed);
        assert_eq!(tail.len(), 2);
        assert!(tail.iter().map(String::len).sum::<usize>() <= MAX_ECHOED_NOTIFICATION_BYTES);
    }
}
