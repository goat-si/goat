//! Agent-initiated workspace teleport (`--continue-with` + fail-closed split-brain guard),
//! production MCP split-brain enforcement, and cross-project thread move delegated to
//! `Host::set_thread_project` (`thread.organize` `set_project`).

use std::sync::Mutex;

use futures_util::future::BoxFuture;
use goat2_contracts::{
    KeyedClientRequestId, ProjectId, RuntimeMode, ThreadId, ThreadOrganizeInput,
};
use goat2_host_peer::teleport::{
    TeleportWireOutcome, TeleportWireRequest, classify_post_dispatch_surface_result,
};
use goat2_host_worktree::carry::teleport::{
    ContinueWithNote, DEFAULT_GRACE_SHUTDOWN_SECS, DispatchResult, GraceShutdownOutcome,
    ReconciliationResolution, SourceQueueSnapshot, TeleportDriver, TeleportError,
    TeleportExecutionOutcome, TeleportLedger, TeleportRefusal, TeleportRequest,
    build_continuation_prompt, run_teleport,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, ThreadStatusArgs, ThreadStopArgs};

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
    pub client_request_id: String,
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

/// Narrow host-operation seam needed by agent-initiated teleport and cross-project move,
/// blanket-implemented for every [`McpHost`].
#[async_trait::async_trait]
pub trait TeleportHostOps: Send + Sync {
    fn teleport_data_dir(&self) -> Option<std::path::PathBuf>;
    async fn teleport_thread_status(&self, c: &Caller, a: ThreadStatusArgs) -> SurfaceResult;
    async fn teleport_thread_stop(&self, c: &Caller, a: ThreadStopArgs) -> SurfaceResult;
    async fn teleport_thread_read(
        &self,
        c: &Caller,
        a: crate::api::ThreadReadArgs,
    ) -> SurfaceResult;
    async fn teleport_thread_organize(&self, c: &Caller, a: ThreadOrganizeInput) -> SurfaceResult;
    async fn teleport_thread_launch(
        &self,
        c: &Caller,
        a: crate::api::ThreadLaunchArgs,
    ) -> SurfaceResult;
    async fn teleport_queue_list(&self, c: &Caller, thread_id: &str) -> Option<SurfaceResult>;
}

#[async_trait::async_trait]
impl<T: McpHost + ?Sized> TeleportHostOps for T {
    fn teleport_data_dir(&self) -> Option<std::path::PathBuf> {
        self.data_dir()
    }
    async fn teleport_thread_status(&self, c: &Caller, a: ThreadStatusArgs) -> SurfaceResult {
        self.thread_status(c, a).await
    }
    async fn teleport_thread_stop(&self, c: &Caller, a: ThreadStopArgs) -> SurfaceResult {
        self.thread_stop(c, a).await
    }
    async fn teleport_thread_read(
        &self,
        c: &Caller,
        a: crate::api::ThreadReadArgs,
    ) -> SurfaceResult {
        self.thread_read(c, a).await
    }
    async fn teleport_thread_organize(&self, c: &Caller, a: ThreadOrganizeInput) -> SurfaceResult {
        self.thread_organize(c, a).await
    }
    async fn teleport_thread_launch(
        &self,
        c: &Caller,
        a: crate::api::ThreadLaunchArgs,
    ) -> SurfaceResult {
        self.thread_launch(c, a).await
    }
    async fn teleport_queue_list(&self, c: &Caller, thread_id: &str) -> Option<SurfaceResult> {
        self.dispatch_extra(c, "queue.list", json!({ "threadId": thread_id }))
            .await
    }
}

/// Production MCP router guard invoked from `mcp::handlers::run_handler` BEFORE executing local
/// thread-resuming, message-sending, queue-resuming, workspace-mutating, or unarchiving writes.
/// Refuses fail-closed whenever the durable [`TeleportLedger`] marks a source thread as
/// split-brain guarded (`Dispatched`, `UnknownOutcomeReconciliationRequired`, or `Completed`).
pub fn guard_mcp_write_for_split_brain(
    host: &dyn McpHost,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    guard_mcp_write_in_dir(host.data_dir().as_deref(), caller, path, args)
}

pub(crate) fn guard_mcp_write_in_dir(
    data_dir: Option<&std::path::Path>,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    if args
        .get("host")
        .and_then(Value::as_str)
        .is_some_and(|h| !h.trim().is_empty())
    {
        return None;
    }
    let guards_path = match path {
        "thread.send"
        | "queued_run.start"
        | "queue.resume"
        | "queue.promote_to_steer"
        | "worktree.handoff"
        | "worktree.restore" => true,
        "thread.organize" => matches!(
            args.get("action").and_then(Value::as_str),
            Some("unarchive" | "set_project")
        ),
        _ => false,
    };
    if !guards_path {
        return None;
    }
    let data_dir = data_dir?;
    let target_thread = args
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| caller.thread_id.as_str());
    let ledger = TeleportLedger::open(data_dir);
    ledger
        .guard_source_execution(target_thread)
        .err()
        .map(map_teleport_error)
}

/// Production [`TeleportDriver`] backed by [`McpHost`] (via [`TeleportHostOps`]): inspects source
/// queue/status, stops active turns/subagents within the grace window, reads portable history,
/// archives source, dispatches continuation with `--continue-with` notes, and classifies
/// post-dispatch replies fail-closed.
pub struct McpHostTeleportDriver<'a> {
    host: &'a dyn TeleportHostOps,
    caller: &'a Caller,
    title: String,
    carried_history: Mutex<String>,
}

impl<'a> McpHostTeleportDriver<'a> {
    pub fn new(
        host: &'a dyn TeleportHostOps,
        caller: &'a Caller,
        title: impl Into<String>,
    ) -> Self {
        Self {
            host,
            caller,
            title: title.into(),
            carried_history: Mutex::new(String::new()),
        }
    }

    async fn read_queue_and_status(
        &self,
        thread_id: &str,
    ) -> Result<SourceQueueSnapshot, TeleportError> {
        let tid = ThreadId::new(thread_id);
        let status = self
            .host
            .teleport_thread_status(
                self.caller,
                ThreadStatusArgs {
                    thread_id: tid,
                    host: None,
                },
            )
            .await;
        let (active_run_id, running_subagents) = match status {
            SurfaceResult::Ok { value, .. } => {
                let active = value
                    .get("activeRunId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let subs = value
                    .get("runningSubagents")
                    .or_else(|| value.pointer("/children/running"))
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0);
                (active, subs)
            }
            SurfaceResult::Error { error } => {
                return Err(TeleportError::new(
                    TeleportRefusal::TransferFailed,
                    format!(
                        "cannot inspect thread status before teleport: {}",
                        error.message
                    ),
                ));
            }
            SurfaceResult::NeedsHuman { handoff, .. } => {
                return Err(TeleportError::new(
                    TeleportRefusal::DestinationRefused,
                    handoff.title,
                ));
            }
        };

        let queue_res = self.host.teleport_queue_list(self.caller, thread_id).await;
        let (queued_messages, held_messages, queue_paused) = match queue_res {
            Some(SurfaceResult::Ok { value, .. }) => {
                let queued = value
                    .get("queuedInputs")
                    .or_else(|| value.get("items"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let held = value
                    .get("heldInputs")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let paused = value.get("held").and_then(Value::as_bool).unwrap_or(false);
                (queued, held, paused)
            }
            Some(SurfaceResult::Error { error }) => {
                return Err(TeleportError::new(
                    TeleportRefusal::TransferFailed,
                    format!(
                        "cannot inspect thread queue before teleport: {}",
                        error.message
                    ),
                ));
            }
            _ => (0, 0, false),
        };
        Ok(SourceQueueSnapshot {
            active_run_id,
            running_subagents,
            queued_messages,
            held_messages,
            queue_paused,
        })
    }
}

impl TeleportDriver for McpHostTeleportDriver<'_> {
    fn inspect_queue<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> BoxFuture<'a, Result<SourceQueueSnapshot, TeleportError>> {
        Box::pin(async move { self.read_queue_and_status(thread_id).await })
    }

    fn grace_shutdown<'a>(
        &'a self,
        thread_id: &'a str,
        _grace_secs: u64,
    ) -> BoxFuture<'a, Result<GraceShutdownOutcome, TeleportError>> {
        Box::pin(async move {
            let before = self.read_queue_and_status(thread_id).await?;
            let stop_res = self
                .host
                .teleport_thread_stop(
                    self.caller,
                    ThreadStopArgs {
                        thread_id: ThreadId::new(thread_id),
                        host: None,
                    },
                )
                .await;
            if let SurfaceResult::Error { error } = stop_res {
                return Err(TeleportError::new(
                    TeleportRefusal::GraceShutdownTimedOut,
                    format!("failed to stop active thread work: {}", error.message),
                ));
            }
            let after = self.read_queue_and_status(thread_id).await?;
            Ok(GraceShutdownOutcome {
                had_active_turn: before.active_run_id.is_some(),
                stopped_subagents: before.running_subagents,
                quiesced: !after.needs_grace_shutdown(),
                elapsed_ms: 0,
            })
        })
    }

    fn transfer_workspace<'a>(
        &'a self,
        request: &'a TeleportRequest,
    ) -> BoxFuture<'a, Result<Option<String>, TeleportError>> {
        Box::pin(async move {
            let read_args: crate::api::ThreadReadArgs = serde_json::from_value(json!({
                "threadId": request.thread_id,
                "limit": 50
            }))
            .map_err(|e| TeleportError::new(TeleportRefusal::TransferFailed, e.to_string()))?;
            let history = match self.host.teleport_thread_read(self.caller, read_args).await {
                SurfaceResult::Ok { value, .. } => value
                    .get("summary")
                    .or_else(|| value.get("text"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
                SurfaceResult::Error { error } => {
                    return Err(TeleportError::new(
                        TeleportRefusal::TransferFailed,
                        format!(
                            "failed to read source history for teleport: {}",
                            error.message
                        ),
                    ));
                }
                SurfaceResult::NeedsHuman { handoff, .. } => {
                    return Err(TeleportError::new(
                        TeleportRefusal::DestinationRefused,
                        handoff.title,
                    ));
                }
            };
            if let Ok(mut slot) = self.carried_history.lock() {
                *slot = history;
            }
            Ok(None)
        })
    }

    fn archive_source<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move {
            let key = KeyedClientRequestId::parse(&format!("teleport-archive-{thread_id}"))
                .map_err(|e| TeleportError::new(TeleportRefusal::InvalidRequest, e.to_string()))?;
            let input = ThreadOrganizeInput::Archive {
                thread_id: Some(ThreadId::new(thread_id)),
                client_request_id: Some(key),
                host: None,
            };
            match self.host.teleport_thread_organize(self.caller, input).await {
                SurfaceResult::Ok { .. } => Ok(()),
                SurfaceResult::Error { error } => Err(TeleportError::new(
                    TeleportRefusal::TransferFailed,
                    format!("failed to archive source thread: {}", error.message),
                )),
                SurfaceResult::NeedsHuman { handoff, .. } => Err(TeleportError::new(
                    TeleportRefusal::DestinationRefused,
                    handoff.title,
                )),
            }
        })
    }

    fn unarchive_source<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move {
            let key = KeyedClientRequestId::parse(&format!("teleport-unarchive-{thread_id}"))
                .map_err(|e| TeleportError::new(TeleportRefusal::InvalidRequest, e.to_string()))?;
            let input = ThreadOrganizeInput::Unarchive {
                thread_id: Some(ThreadId::new(thread_id)),
                client_request_id: Some(key),
                host: None,
            };
            match self.host.teleport_thread_organize(self.caller, input).await {
                SurfaceResult::Ok { .. } => Ok(()),
                SurfaceResult::Error { error } => Err(TeleportError::new(
                    TeleportRefusal::TransferFailed,
                    format!("failed to unarchive source thread: {}", error.message),
                )),
                SurfaceResult::NeedsHuman { handoff, .. } => Err(TeleportError::new(
                    TeleportRefusal::DestinationRefused,
                    handoff.title,
                )),
            }
        })
    }

    fn dispatch_destination<'a>(
        &'a self,
        request: &'a TeleportRequest,
        dispatch_request_id: &'a str,
        _destination_worktree: Option<&'a str>,
    ) -> BoxFuture<'a, DispatchResult> {
        Box::pin(async move {
            let wire = TeleportWireRequest {
                teleport_id: request.teleport_id.clone(),
                thread_id: ThreadId::new(&request.thread_id),
                source_node_id: request.source_node_id.clone(),
                target_node_id: request.target_node_id.clone(),
                confirm: request.confirmed,
                continue_with: request
                    .continue_with
                    .as_ref()
                    .map(|n| n.as_str().to_owned()),
                grace_shutdown_secs: Some(request.grace_shutdown_secs),
            };
            if let Err(err) = wire.validate() {
                return DispatchResult::RefusedBeforeStart {
                    reason: err.message,
                };
            }
            let history = self
                .carried_history
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let prompt = build_continuation_prompt(
                &request.source_node_id,
                &history,
                request.continue_with.as_ref(),
            );
            let launch_args: crate::api::ThreadLaunchArgs = match serde_json::from_value(json!({
                "title": self.title,
                "host": request.target_node_id,
                "message": prompt,
                "clientRequestId": dispatch_request_id,
            })) {
                Ok(args) => args,
                Err(err) => {
                    return DispatchResult::RefusedBeforeStart {
                        reason: format!("invalid destination launch payload: {err}"),
                    };
                }
            };
            let reply = self
                .host
                .teleport_thread_launch(self.caller, launch_args)
                .await;
            match classify_post_dispatch_surface_result(dispatch_request_id, &reply) {
                TeleportWireOutcome::Completed {
                    destination_thread_id,
                    destination_worktree,
                } => DispatchResult::Started {
                    destination_thread_id: destination_thread_id.as_str().to_owned(),
                    destination_worktree,
                },
                TeleportWireOutcome::RefusedBeforeStart { message, .. } => {
                    DispatchResult::RefusedBeforeStart { reason: message }
                }
                TeleportWireOutcome::UnknownReconciliationRequired { reason, .. } => {
                    DispatchResult::Unknown { reason }
                }
            }
        })
    }
}

/// Executes a confirmation-gated agent-initiated workspace teleport over a live [`McpHost`]
/// (or any [`TeleportHostOps`]) using [`McpHostTeleportDriver`] and [`TeleportLedger`].
pub async fn execute_agent_teleport_on_host(
    host: &dyn TeleportHostOps,
    caller: &Caller,
    caller_runtime_mode: &RuntimeMode,
    source_node_id: &str,
    title: impl Into<String>,
    args: WorkspaceTeleportArgs,
    now_ms: u64,
) -> SurfaceResult {
    let Some(data_dir) = host.teleport_data_dir() else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "Host data directory is unavailable for durable teleport ledger.",
            false,
        );
    };
    let ledger = TeleportLedger::open(&data_dir);
    let driver = McpHostTeleportDriver::new(host, caller, title);
    execute_workspace_teleport(
        &ledger,
        &driver,
        caller,
        caller_runtime_mode,
        source_node_id,
        args,
        now_ms,
    )
    .await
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

/// Moves an existing thread (and attached side chats) cleanly across projects by delegating
/// directly to the host's fenced `Host::set_thread_project` (`thread.organize` `set_project`),
/// preserving full history, metadata, and workspace locks while refusing split-brain-guarded threads.
pub async fn move_thread_across_projects(
    host: &dyn TeleportHostOps,
    caller: &Caller,
    args: ThreadMoveProjectArgs,
) -> SurfaceResult {
    if !valid_nonblank(&args.client_request_id) || !valid_nonblank(args.thread_id.as_str()) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "threadId and clientRequestId are required.",
            false,
        );
    }
    if let Some(data_dir) = host.teleport_data_dir() {
        let ledger = TeleportLedger::open(&data_dir);
        if let Err(err) = ledger.guard_source_execution(args.thread_id.as_str()) {
            return map_teleport_error(err);
        }
    }
    let key = match KeyedClientRequestId::parse(&args.client_request_id) {
        Ok(k) => k,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            );
        }
    };
    host.teleport_thread_organize(
        caller,
        ThreadOrganizeInput::SetProject {
            thread_id: Some(args.thread_id),
            project_id: args.target_project_id,
            client_request_id: key,
            host: None,
        },
    )
    .await
}

#[cfg(test)]
#[path = "teleport_tests.rs"]
mod tests;
