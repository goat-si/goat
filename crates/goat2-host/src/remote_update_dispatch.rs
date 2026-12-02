//! Authenticated Host WS/HTTP and shared execution dispatcher for remote fleet updates.
//!
//! Enforces fail-closed bearer authentication (host UI owner token only; phone tokens and
//! unauthenticated requests are rejected), role authorization via
//! [crate::remote_update::authorize_remote_update], and atomic rollback guards on restart or
//! post-restart verification failures.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::ErrorCode;
use crate::core::Host;
use crate::remote_update::{
    ApplyOutcome, CanonicalMachineKey, IdentityError, MachineIdentityInput, PreStageOutcome,
    RemoteUpdateCaller, RemoteUpdateCoordinator, RemoteUpdateError, RollbackOutcome,
    RollbackSnapshot, StagedArtifact, TransferMode,
};

/// Authenticated WebSocket endpoint mounted on the local host server.
pub const HOST_REMOTE_UPDATE_WS_PATH: &str = "/ws/remote-update";

/// Authenticated HTTP read endpoint mounted on the local host server.
pub const HOST_REMOTE_UPDATE_STATUS_PATH: &str = "/remote-update/status";

/// Authenticated HTTP action endpoint mounted on the local host server.
pub const HOST_REMOTE_UPDATE_ACTION_PATH: &str = "/remote-update/action";

/// Error message returned fail-closed when no live remote transport executor is configured.
pub const REMOTE_UPDATE_UNAVAILABLE_MSG: &str =
    "remote update execution is unavailable: no remote transport executor is configured";

/// Pluggable execution hooks used by remote-update dispatchers (Host WS/HTTP, Pen peer, MCP).
#[async_trait]
pub trait RemoteUpdateExecutor: Send + Sync + 'static {
    /// Returns `true` when a real remote transport executor is wired and capable of staging,
    /// restarting, verifying, and rolling back remote hosts.
    fn is_configured(&self) -> bool {
        true
    }

    async fn stage(
        &self,
        machine: CanonicalMachineKey,
        version: String,
        transfer_mode: TransferMode,
        staged_path: PathBuf,
        checksum_sha256: String,
    ) -> Result<StagedArtifact, String>;

    async fn restart(
        &self,
        machine: CanonicalMachineKey,
        artifact: StagedArtifact,
    ) -> Result<(), String>;

    async fn verify(
        &self,
        machine: CanonicalMachineKey,
        artifact: StagedArtifact,
    ) -> Result<(), String>;

    async fn rollback(
        &self,
        machine: CanonicalMachineKey,
        snapshot: RollbackSnapshot,
    ) -> Result<(), String>;
}

/// Fail-closed default executor when no remote transport executor is configured on the host.
/// Never fakes `Ok(())` for staging, restarts, verification, or rollbacks.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultRemoteUpdateExecutor;

#[async_trait]
impl RemoteUpdateExecutor for DefaultRemoteUpdateExecutor {
    fn is_configured(&self) -> bool {
        false
    }

    async fn stage(
        &self,
        _machine: CanonicalMachineKey,
        _version: String,
        _transfer_mode: TransferMode,
        _staged_path: PathBuf,
        _checksum_sha256: String,
    ) -> Result<StagedArtifact, String> {
        Err(REMOTE_UPDATE_UNAVAILABLE_MSG.to_owned())
    }

    async fn restart(
        &self,
        _machine: CanonicalMachineKey,
        _artifact: StagedArtifact,
    ) -> Result<(), String> {
        Err(REMOTE_UPDATE_UNAVAILABLE_MSG.to_owned())
    }

    async fn verify(
        &self,
        _machine: CanonicalMachineKey,
        _artifact: StagedArtifact,
    ) -> Result<(), String> {
        Err(REMOTE_UPDATE_UNAVAILABLE_MSG.to_owned())
    }

    async fn rollback(
        &self,
        _machine: CanonicalMachineKey,
        _snapshot: RollbackSnapshot,
    ) -> Result<(), String> {
        Err(REMOTE_UPDATE_UNAVAILABLE_MSG.to_owned())
    }
}

/// Wire request accepted over Host WS, Host HTTP, and Pen `/mesh/remote_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    #[serde(flatten)]
    pub action: RemoteUpdateDispatchAction,
}

/// Supported remote-update actions on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemoteUpdateDispatchAction {
    Status {
        #[serde(default)]
        target: Option<String>,
    },
    Snapshot,
    RegisterTarget {
        #[serde(default, rename = "deviceId")]
        device_id: Option<String>,
        #[serde(default, rename = "penNodeId")]
        pen_node_id: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default, rename = "tailscaleFqdn")]
        tailscale_fqdn: Option<String>,
        #[serde(default)]
        ips: Vec<String>,
        #[serde(default, rename = "sshAliases")]
        ssh_aliases: Vec<String>,
        #[serde(default, rename = "activeVersion")]
        active_version: Option<String>,
    },
    PreStage {
        target: String,
        version: String,
        #[serde(rename = "transferMode")]
        transfer_mode: TransferMode,
        #[serde(rename = "stagedPath")]
        staged_path: PathBuf,
        #[serde(rename = "checksumSha256")]
        checksum_sha256: String,
    },
    ApplyStagedRestart {
        target: String,
        #[serde(rename = "expectedVersion")]
        expected_version: String,
    },
    Rollback {
        target: String,
        #[serde(default)]
        reason: Option<String>,
    },
}

/// Structured error returned inside [RemoteUpdateResponse].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUpdateResponseError {
    pub code: ErrorCode,
    pub reason: String,
    pub message: String,
}

/// Wire response returned by Host WS, Host HTTP, and Pen `/mesh/remote_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUpdateResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RemoteUpdateResponseError>,
}

impl RemoteUpdateResponse {
    pub fn ok(req_id: Option<String>, data: Value) -> Self {
        Self {
            ok: true,
            req_id,
            data: Some(data),
            error: None,
        }
    }

    pub fn err(
        req_id: Option<String>,
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            ok: false,
            req_id,
            data: None,
            error: Some(RemoteUpdateResponseError {
                code,
                reason: reason.into(),
                message: message.into(),
            }),
        }
    }

    pub fn from_error(req_id: Option<String>, err: RemoteUpdateError) -> Self {
        let (code, reason) = map_remote_update_error(&err);
        Self::err(req_id, code, reason, err.to_string())
    }
}

/// Maps [RemoteUpdateError] to canonical [ErrorCode] and domain reason strings.
pub fn map_remote_update_error(err: &RemoteUpdateError) -> (ErrorCode, &'static str) {
    match err {
        RemoteUpdateError::Unauthorized { .. } => (ErrorCode::PermissionDenied, "not_allowed"),
        RemoteUpdateError::Identity(IdentityError::UnknownTarget { .. }) => {
            (ErrorCode::NotFound, "unknown_target")
        }
        RemoteUpdateError::Identity(IdentityError::EmptyIdentifier) => {
            (ErrorCode::InvalidRequest, "invalid_target")
        }
        RemoteUpdateError::Identity(IdentityError::ConflictingDeviceId { .. }) => {
            (ErrorCode::Conflict, "conflicting_device_id")
        }
        RemoteUpdateError::Identity(IdentityError::MergeWhileInFlight { .. }) => {
            (ErrorCode::Conflict, "merge_while_in_flight")
        }
        RemoteUpdateError::InvalidVersion(_) => (ErrorCode::InvalidRequest, "invalid_version"),
        RemoteUpdateError::InvalidArtifact(_) => (ErrorCode::InvalidRequest, "invalid_artifact"),
        RemoteUpdateError::OperationInProgress { .. } => {
            (ErrorCode::Conflict, "operation_in_progress")
        }
        RemoteUpdateError::NotPreStaged { .. } => (ErrorCode::FailedPrecondition, "not_pre_staged"),
        RemoteUpdateError::NothingToRollback { .. } => {
            (ErrorCode::FailedPrecondition, "nothing_to_rollback")
        }
        RemoteUpdateError::VersionMismatch { .. } => {
            (ErrorCode::FailedPrecondition, "version_mismatch")
        }
        RemoteUpdateError::TransferFailed { .. } => (ErrorCode::Unavailable, "transfer_failed"),
        RemoteUpdateError::RestartFailed { .. } => (ErrorCode::Internal, "restart_failed"),
        RemoteUpdateError::RestartRolledBack { .. } => (ErrorCode::Internal, "restart_rolled_back"),
        RemoteUpdateError::RollbackFailed { .. } => (ErrorCode::Internal, "rollback_failed"),
        RemoteUpdateError::Cancelled { .. } => (ErrorCode::Cancelled, "cancelled"),
        RemoteUpdateError::CoordinatorClosed => (ErrorCode::Unavailable, "coordinator_closed"),
    }
}

/// Executes one [RemoteUpdateRequest] against `coordinator` with strict role authorization and
/// atomic rollback guard.
pub async fn execute_remote_update_request(
    coordinator: &RemoteUpdateCoordinator,
    executor: Arc<dyn RemoteUpdateExecutor>,
    caller: &RemoteUpdateCaller,
    request: RemoteUpdateRequest,
) -> RemoteUpdateResponse {
    let req_id = request.req_id;
    match request.action {
        RemoteUpdateDispatchAction::Status { target } => match target {
            Some(target) => match coordinator.authorized_status(caller, &target) {
                Ok(status) => RemoteUpdateResponse::ok(req_id, json!({ "status": status })),
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            },
            None => match coordinator.authorized_snapshot(caller) {
                Ok(machines) => RemoteUpdateResponse::ok(req_id, json!({ "machines": machines })),
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            },
        },
        RemoteUpdateDispatchAction::Snapshot => match coordinator.authorized_snapshot(caller) {
            Ok(machines) => RemoteUpdateResponse::ok(req_id, json!({ "machines": machines })),
            Err(err) => RemoteUpdateResponse::from_error(req_id, err),
        },
        RemoteUpdateDispatchAction::RegisterTarget {
            device_id,
            pen_node_id,
            name,
            tailscale_fqdn,
            ips,
            ssh_aliases,
            active_version,
        } => {
            let input = MachineIdentityInput {
                device_id,
                pen_node_id,
                name,
                tailscale_fqdn,
                ips,
                ssh_aliases,
            };
            match coordinator.authorized_register_machine(caller, input) {
                Ok(machine) => {
                    if let Some(active) = active_version
                        && let Err(err) = coordinator.set_active_version(machine.as_str(), &active)
                    {
                        return RemoteUpdateResponse::from_error(req_id, err);
                    }
                    RemoteUpdateResponse::ok(
                        req_id,
                        json!({
                            "machine": machine,
                            "status": coordinator.status(machine.as_str()),
                        }),
                    )
                }
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            }
        }
        RemoteUpdateDispatchAction::PreStage {
            target,
            version,
            transfer_mode,
            staged_path,
            checksum_sha256,
        } => {
            if let Err(err) = crate::remote_update::authorize_remote_update(
                caller,
                crate::remote_update::RemoteUpdateAction::PreStage,
            ) {
                return RemoteUpdateResponse::from_error(req_id, err);
            }
            if !executor.is_configured() {
                return RemoteUpdateResponse::err(
                    req_id,
                    ErrorCode::Unavailable,
                    "not_supported",
                    REMOTE_UPDATE_UNAVAILABLE_MSG,
                );
            }
            let exec = Arc::clone(&executor);
            let version_owned = version.clone();
            match coordinator
                .authorized_pre_stage(caller, &target, &version, transfer_mode, move |machine| {
                    let exec = Arc::clone(&exec);
                    async move {
                        exec.stage(
                            machine,
                            version_owned,
                            transfer_mode,
                            staged_path,
                            checksum_sha256,
                        )
                        .await
                    }
                })
                .await
            {
                Ok(outcome) => {
                    let (machine, artifact, deduplicated) = match outcome {
                        PreStageOutcome::Staged { machine, artifact } => (machine, artifact, false),
                        PreStageOutcome::Deduplicated { machine, artifact } => {
                            (machine, artifact, true)
                        }
                    };
                    RemoteUpdateResponse::ok(
                        req_id,
                        json!({
                            "machine": machine,
                            "artifact": artifact,
                            "deduplicated": deduplicated,
                            "status": coordinator.status(machine.as_str()),
                        }),
                    )
                }
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            }
        }
        RemoteUpdateDispatchAction::ApplyStagedRestart {
            target,
            expected_version,
        } => {
            if let Err(err) = crate::remote_update::authorize_remote_update(
                caller,
                crate::remote_update::RemoteUpdateAction::ApplyStagedRestart,
            ) {
                return RemoteUpdateResponse::from_error(req_id, err);
            }
            if !executor.is_configured() {
                return RemoteUpdateResponse::err(
                    req_id,
                    ErrorCode::Unavailable,
                    "not_supported",
                    REMOTE_UPDATE_UNAVAILABLE_MSG,
                );
            }
            let restart_exec = Arc::clone(&executor);
            let verify_exec = Arc::clone(&executor);
            let rollback_exec = Arc::clone(&executor);
            match coordinator
                .authorized_apply_staged_restart_with_rollback(
                    caller,
                    &target,
                    &expected_version,
                    move |machine, artifact| async move {
                        restart_exec.restart(machine, artifact).await
                    },
                    move |machine, artifact| async move {
                        verify_exec.verify(machine, artifact).await
                    },
                    move |machine, snapshot| async move {
                        rollback_exec.rollback(machine, snapshot).await
                    },
                )
                .await
            {
                Ok(outcome) => {
                    let (machine, version, deduplicated) = match outcome {
                        ApplyOutcome::Applied { machine, version } => (machine, version, false),
                        ApplyOutcome::Deduplicated { machine, version } => (machine, version, true),
                    };
                    RemoteUpdateResponse::ok(
                        req_id,
                        json!({
                            "machine": machine,
                            "version": version,
                            "deduplicated": deduplicated,
                            "status": coordinator.status(machine.as_str()),
                        }),
                    )
                }
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            }
        }
        RemoteUpdateDispatchAction::Rollback { target, reason } => {
            if let Err(err) = crate::remote_update::authorize_remote_update(
                caller,
                crate::remote_update::RemoteUpdateAction::Rollback,
            ) {
                return RemoteUpdateResponse::from_error(req_id, err);
            }
            if !executor.is_configured() {
                return RemoteUpdateResponse::err(
                    req_id,
                    ErrorCode::Unavailable,
                    "not_supported",
                    REMOTE_UPDATE_UNAVAILABLE_MSG,
                );
            }
            let reason = reason.unwrap_or_else(|| "operator requested rollback".to_owned());
            match coordinator
                .authorized_rollback(caller, &target, &reason, move |machine, snapshot| async move {
                    executor.rollback(machine, snapshot).await
                })
                .await
            {
                Ok(RollbackOutcome::RolledBack {
                    machine,
                    restored_version,
                    cleared_version,
                }) => RemoteUpdateResponse::ok(
                    req_id,
                    json!({
                        "machine": machine,
                        "restoredVersion": restored_version,
                        "clearedVersion": cleared_version,
                        "status": coordinator.status(machine.as_str()),
                    }),
                ),
                Err(err) => RemoteUpdateResponse::from_error(req_id, err),
            }
        }
    }
}

/// Predicate identifying non-owner tokens (such as MCP or phone bearer tokens) that must be
/// rejected by host remote-update endpoints.
pub type NonOwnerTokenCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Dynamic provider for the active [RemoteUpdateExecutor], so updating the host's executor after
/// router mount takes effect immediately for HTTP and WebSocket endpoints.
pub type ExecutorProvider = Arc<dyn Fn() -> Arc<dyn RemoteUpdateExecutor> + Send + Sync>;

#[derive(Clone)]
struct DispatchState {
    ui_token: String,
    coordinator: Arc<RemoteUpdateCoordinator>,
    executor_provider: ExecutorProvider,
    non_owner_token_check: Option<NonOwnerTokenCheck>,
}

/// Mounts the authenticated local Host HTTP/WS remote-update endpoints on the host server.
pub fn router(host: Host) -> Router {
    let ui_token = host.options().ui_token.clone();
    let coordinator = host.remote_update();
    let host_for_exec = host.clone();
    let executor_provider: ExecutorProvider =
        Arc::new(move || host_for_exec.remote_update_executor());
    let host_for_check = host.clone();
    let non_owner_token_check: NonOwnerTokenCheck = Arc::new(move |token: &str| {
        host_for_check
            .inner
            .tokens
            .lock()
            .expect("tokens")
            .contains_key(token)
    });
    router_with_executor_provider(
        ui_token,
        coordinator,
        executor_provider,
        Some(non_owner_token_check),
    )
}

/// Builds the authenticated Host HTTP/WS remote-update router with a custom executor (used by tests).
pub fn router_with_executor(
    ui_token: String,
    coordinator: Arc<RemoteUpdateCoordinator>,
    executor: Arc<dyn RemoteUpdateExecutor>,
    non_owner_token_check: Option<NonOwnerTokenCheck>,
) -> Router {
    let provider: ExecutorProvider = Arc::new(move || Arc::clone(&executor));
    router_with_executor_provider(ui_token, coordinator, provider, non_owner_token_check)
}

fn router_with_executor_provider(
    ui_token: String,
    coordinator: Arc<RemoteUpdateCoordinator>,
    executor_provider: ExecutorProvider,
    non_owner_token_check: Option<NonOwnerTokenCheck>,
) -> Router {
    Router::new()
        .route(HOST_REMOTE_UPDATE_STATUS_PATH, get(handle_status_http))
        .route(HOST_REMOTE_UPDATE_ACTION_PATH, post(handle_action_http))
        .route(HOST_REMOTE_UPDATE_WS_PATH, get(handle_ws_upgrade))
        .with_state(DispatchState {
            ui_token,
            coordinator,
            executor_provider,
            non_owner_token_check,
        })
}

fn authenticate_host_owner(
    state: &DispatchState,
    headers: &HeaderMap,
) -> Result<RemoteUpdateCaller, StatusCode> {
    if headers
        .get("x-goat-client-role")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|role| role.trim().eq_ignore_ascii_case("phone"))
        || headers.contains_key("x-goat-phone-id")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if state
        .non_owner_token_check
        .as_ref()
        .is_some_and(|check| check(token))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !crate::http_guard::constant_time_token_eq(token, &state.ui_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(RemoteUpdateCaller::host_owner("host-ui-owner"))
}

fn http_status_for_error(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
        ErrorCode::Unauthenticated => StatusCode::UNAUTHORIZED,
        ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Conflict | ErrorCode::FailedPrecondition => StatusCode::CONFLICT,
        ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Timeout => StatusCode::GATEWAY_TIMEOUT,
        ErrorCode::ResourceExhausted => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Debug, Deserialize)]
struct StatusQuery {
    target: Option<String>,
}

async fn handle_status_http(
    State(state): State<DispatchState>,
    headers: HeaderMap,
    Query(query): Query<StatusQuery>,
) -> Response {
    let caller = match authenticate_host_owner(&state, &headers) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let resp = execute_remote_update_request(
        &state.coordinator,
        (state.executor_provider)(),
        &caller,
        RemoteUpdateRequest {
            req_id: None,
            action: RemoteUpdateDispatchAction::Status {
                target: query.target,
            },
        },
    )
    .await;
    let status = resp
        .error
        .as_ref()
        .map_or(StatusCode::OK, |err| http_status_for_error(err.code));
    (status, Json(resp)).into_response()
}

async fn handle_action_http(
    State(state): State<DispatchState>,
    headers: HeaderMap,
    Json(request): Json<RemoteUpdateRequest>,
) -> Response {
    let caller = match authenticate_host_owner(&state, &headers) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let resp = execute_remote_update_request(
        &state.coordinator,
        (state.executor_provider)(),
        &caller,
        request,
    )
    .await;
    let status = resp
        .error
        .as_ref()
        .map_or(StatusCode::OK, |err| http_status_for_error(err.code));
    (status, Json(resp)).into_response()
}

async fn handle_ws_upgrade(
    State(state): State<DispatchState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let caller = match authenticate_host_owner(&state, &headers) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| serve_host_ws(socket, state, caller))
}

async fn serve_host_ws(socket: WebSocket, state: DispatchState, caller: RemoteUpdateCaller) {
    let (mut sink, mut stream) = socket.split();
    while let Some(Ok(msg)) = stream.next().await {
        match msg {
            Message::Text(text) => {
                let response = match serde_json::from_str::<RemoteUpdateRequest>(&text) {
                    Ok(request) => {
                        execute_remote_update_request(
                            &state.coordinator,
                            (state.executor_provider)(),
                            &caller,
                            request,
                        )
                        .await
                    }
                    Err(err) => RemoteUpdateResponse::err(
                        None,
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        format!("invalid remote update request: {err}"),
                    ),
                };
                let Ok(encoded) = serde_json::to_string(&response) else {
                    break;
                };
                if sink.send(Message::Text(encoded.into())).await.is_err() {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    let _ = sink.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_update::{RemoteUpdateAction, UpdatePhase, authorize_remote_update};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio_tungstenite::tungstenite::Message as ClientMessage;

    struct RecordingTestExecutor;

    #[async_trait]
    impl RemoteUpdateExecutor for RecordingTestExecutor {
        async fn stage(
            &self,
            _machine: CanonicalMachineKey,
            version: String,
            _transfer_mode: TransferMode,
            staged_path: PathBuf,
            checksum_sha256: String,
        ) -> Result<StagedArtifact, String> {
            let artifact = StagedArtifact {
                version: version.clone(),
                staged_path,
                checksum_sha256,
            };
            artifact.validate(&version)?;
            Ok(artifact)
        }

        async fn restart(
            &self,
            _machine: CanonicalMachineKey,
            _artifact: StagedArtifact,
        ) -> Result<(), String> {
            Ok(())
        }

        async fn verify(
            &self,
            _machine: CanonicalMachineKey,
            _artifact: StagedArtifact,
        ) -> Result<(), String> {
            Ok(())
        }

        async fn rollback(
            &self,
            _machine: CanonicalMachineKey,
            _snapshot: RollbackSnapshot,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    struct FailingVerifyExecutor {
        verify_fails: bool,
        rollback_fails: bool,
        rollback_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl RemoteUpdateExecutor for FailingVerifyExecutor {
        async fn stage(
            &self,
            _machine: CanonicalMachineKey,
            version: String,
            _transfer_mode: TransferMode,
            staged_path: PathBuf,
            checksum_sha256: String,
        ) -> Result<StagedArtifact, String> {
            let artifact = StagedArtifact {
                version: version.clone(),
                staged_path,
                checksum_sha256,
            };
            artifact.validate(&version)?;
            Ok(artifact)
        }

        async fn restart(
            &self,
            _machine: CanonicalMachineKey,
            _artifact: StagedArtifact,
        ) -> Result<(), String> {
            Ok(())
        }

        async fn verify(
            &self,
            _machine: CanonicalMachineKey,
            _artifact: StagedArtifact,
        ) -> Result<(), String> {
            if self.verify_fails {
                Err("health probe did not report new version".to_owned())
            } else {
                Ok(())
            }
        }

        async fn rollback(
            &self,
            _machine: CanonicalMachineKey,
            _snapshot: RollbackSnapshot,
        ) -> Result<(), String> {
            self.rollback_calls.fetch_add(1, Ordering::SeqCst);
            if self.rollback_fails {
                Err("rollback launcher restore failed".to_owned())
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn default_unconfigured_executor_fails_closed_without_faking_state_transitions() {
        let coordinator = Arc::new(RemoteUpdateCoordinator::default());
        let caller = RemoteUpdateCaller::host_owner("owner");
        coordinator
            .authorized_register_machine(
                &caller,
                MachineIdentityInput {
                    device_id: Some("dev-unconfigured".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        coordinator
            .set_active_version("dev-unconfigured", "1.0.0")
            .unwrap();

        let default_exec: Arc<dyn RemoteUpdateExecutor> = Arc::new(DefaultRemoteUpdateExecutor);
        assert!(!default_exec.is_configured());

        let stage = execute_remote_update_request(
            &coordinator,
            Arc::clone(&default_exec),
            &caller,
            RemoteUpdateRequest {
                req_id: Some("u1".into()),
                action: RemoteUpdateDispatchAction::PreStage {
                    target: "dev-unconfigured".into(),
                    version: "1.1.0".into(),
                    transfer_mode: TransferMode::RemoteSelfDownload,
                    staged_path: PathBuf::from("/opt/goat2/versions/1.1.0"),
                    checksum_sha256: "a".repeat(64),
                },
            },
        )
        .await;
        assert!(!stage.ok);
        assert_eq!(stage.error.as_ref().unwrap().code, ErrorCode::Unavailable);
        assert_eq!(stage.error.as_ref().unwrap().reason, "not_supported");

        let apply = execute_remote_update_request(
            &coordinator,
            Arc::clone(&default_exec),
            &caller,
            RemoteUpdateRequest {
                req_id: Some("u2".into()),
                action: RemoteUpdateDispatchAction::ApplyStagedRestart {
                    target: "dev-unconfigured".into(),
                    expected_version: "1.1.0".into(),
                },
            },
        )
        .await;
        assert!(!apply.ok);
        assert_eq!(apply.error.as_ref().unwrap().code, ErrorCode::Unavailable);

        let rb = execute_remote_update_request(
            &coordinator,
            default_exec,
            &caller,
            RemoteUpdateRequest {
                req_id: Some("u3".into()),
                action: RemoteUpdateDispatchAction::Rollback {
                    target: "dev-unconfigured".into(),
                    reason: Some("test".into()),
                },
            },
        )
        .await;
        assert!(!rb.ok);
        assert_eq!(rb.error.as_ref().unwrap().code, ErrorCode::Unavailable);

        // Status was NEVER faked into PreStaged / Applied / RolledBack.
        let status = coordinator.status("dev-unconfigured").unwrap();
        assert_eq!(status.phase, UpdatePhase::Idle);
        assert_eq!(status.active_version.as_deref(), Some("1.0.0"));
        assert!(status.staged.is_none());
    }

    async fn spawn_router(router: Router) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (port, handle)
    }

    #[tokio::test]
    async fn host_http_and_ws_require_ui_token_and_reject_phone_or_unauthenticated() {
        let phone_or_worker_token = "phone-bearer-token-secret";
        let coordinator = Arc::new(RemoteUpdateCoordinator::default());
        let app = router_with_executor(
            "host-ui-owner-token".to_owned(),
            coordinator,
            Arc::new(RecordingTestExecutor),
            Some(Arc::new(move |tok: &str| tok == phone_or_worker_token)),
        );
        let (port, handle) = spawn_router(app).await;
        let client = reqwest::Client::new();

        // Missing auth -> 401
        let status = client
            .get(format!(
                "http://127.0.0.1:{port}{HOST_REMOTE_UPDATE_STATUS_PATH}"
            ))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Wrong token -> 401
        let status = client
            .get(format!(
                "http://127.0.0.1:{port}{HOST_REMOTE_UPDATE_STATUS_PATH}"
            ))
            .bearer_auth("wrong-token")
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Non-owner / phone token -> 403 Forbidden
        let status = client
            .get(format!(
                "http://127.0.0.1:{port}{HOST_REMOTE_UPDATE_STATUS_PATH}"
            ))
            .bearer_auth(phone_or_worker_token)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Explicit phone role header even with UI token -> 403 Forbidden
        let status = client
            .get(format!(
                "http://127.0.0.1:{port}{HOST_REMOTE_UPDATE_STATUS_PATH}"
            ))
            .bearer_auth("host-ui-owner-token")
            .header("x-goat-client-role", "phone")
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Valid UI owner token -> 200 OK
        let resp = client
            .get(format!(
                "http://127.0.0.1:{port}{HOST_REMOTE_UPDATE_STATUS_PATH}"
            ))
            .bearer_auth("host-ui-owner-token")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: RemoteUpdateResponse = resp.json().await.unwrap();
        assert!(body.ok);

        // WS without token fails handshake
        let ws_unauth = tokio_tungstenite::connect_async(format!(
            "ws://127.0.0.1:{port}{HOST_REMOTE_UPDATE_WS_PATH}"
        ))
        .await;
        assert!(ws_unauth.is_err());

        // WS with valid UI owner token succeeds and runs register -> pre_stage -> apply -> rollback
        let req = tokio_tungstenite::tungstenite::http::Request::builder()
            .uri(format!("ws://127.0.0.1:{port}{HOST_REMOTE_UPDATE_WS_PATH}"))
            .header("Authorization", "Bearer host-ui-owner-token")
            .header("Host", format!("127.0.0.1:{port}"))
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap();
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();

        let register = json!({
            "reqId": "r1",
            "action": "register_target",
            "deviceId": "dev-linux-1",
            "name": "linux-box",
            "activeVersion": "1.0.0"
        });
        ws.send(ClientMessage::Text(register.to_string().into()))
            .await
            .unwrap();
        let reply: RemoteUpdateResponse = match ws.next().await.unwrap().unwrap() {
            ClientMessage::Text(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("unexpected ws message: {other:?}"),
        };
        assert!(reply.ok, "{reply:?}");
        assert_eq!(reply.req_id.as_deref(), Some("r1"));

        let stage = json!({
            "reqId": "r2",
            "action": "pre_stage",
            "target": "linux-box",
            "version": "1.1.0",
            "transferMode": "remote_self_download",
            "stagedPath": "/opt/goat2/versions/1.1.0",
            "checksumSha256": "a".repeat(64)
        });
        ws.send(ClientMessage::Text(stage.to_string().into()))
            .await
            .unwrap();
        let reply: RemoteUpdateResponse = match ws.next().await.unwrap().unwrap() {
            ClientMessage::Text(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("unexpected ws message: {other:?}"),
        };
        assert!(reply.ok, "{reply:?}");

        let apply = json!({
            "reqId": "r3",
            "action": "apply_staged_restart",
            "target": "dev-linux-1",
            "expectedVersion": "1.1.0"
        });
        ws.send(ClientMessage::Text(apply.to_string().into()))
            .await
            .unwrap();
        let reply: RemoteUpdateResponse = match ws.next().await.unwrap().unwrap() {
            ClientMessage::Text(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("unexpected ws message: {other:?}"),
        };
        assert!(reply.ok, "{reply:?}");
        assert_eq!(
            reply.data.as_ref().unwrap()["status"]["activeVersion"],
            "1.1.0"
        );
        assert_eq!(
            reply.data.as_ref().unwrap()["status"]["previousVersion"],
            "1.0.0"
        );

        let rollback = json!({
            "reqId": "r4",
            "action": "rollback",
            "target": "linux-box",
            "reason": "regression detected"
        });
        ws.send(ClientMessage::Text(rollback.to_string().into()))
            .await
            .unwrap();
        let reply: RemoteUpdateResponse = match ws.next().await.unwrap().unwrap() {
            ClientMessage::Text(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("unexpected ws message: {other:?}"),
        };
        assert!(reply.ok, "{reply:?}");
        assert_eq!(reply.data.as_ref().unwrap()["restoredVersion"], "1.0.0");
        assert_eq!(
            reply.data.as_ref().unwrap()["status"]["activeVersion"],
            "1.0.0"
        );
        assert_eq!(
            reply.data.as_ref().unwrap()["status"]["phase"]["state"],
            "rolled_back"
        );

        handle.abort();
    }

    #[tokio::test]
    async fn host_dispatch_atomic_rollback_on_verify_failure_and_surfaces_rollback_failure() {
        let coordinator = Arc::new(RemoteUpdateCoordinator::default());
        let caller = RemoteUpdateCaller::host_owner("owner");
        coordinator
            .authorized_register_machine(
                &caller,
                MachineIdentityInput {
                    device_id: Some("dev-rb-1".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        coordinator.set_active_version("dev-rb-1", "1.0.0").unwrap();

        let rollback_calls = Arc::new(AtomicUsize::new(0));
        let exec = Arc::new(FailingVerifyExecutor {
            verify_fails: true,
            rollback_fails: false,
            rollback_calls: Arc::clone(&rollback_calls),
        });

        let staged = execute_remote_update_request(
            &coordinator,
            exec.clone(),
            &caller,
            RemoteUpdateRequest {
                req_id: Some("s1".into()),
                action: RemoteUpdateDispatchAction::PreStage {
                    target: "dev-rb-1".into(),
                    version: "1.2.0".into(),
                    transfer_mode: TransferMode::HostPush,
                    staged_path: PathBuf::from("/opt/goat2/versions/1.2.0"),
                    checksum_sha256: "b".repeat(64),
                },
            },
        )
        .await;
        assert!(staged.ok);

        // Apply fails post-restart verification -> atomic rollback restores 1.0.0 and marks RolledBack
        let applied = execute_remote_update_request(
            &coordinator,
            exec,
            &caller,
            RemoteUpdateRequest {
                req_id: Some("a1".into()),
                action: RemoteUpdateDispatchAction::ApplyStagedRestart {
                    target: "dev-rb-1".into(),
                    expected_version: "1.2.0".into(),
                },
            },
        )
        .await;
        assert!(!applied.ok);
        assert_eq!(
            applied.error.as_ref().unwrap().reason,
            "restart_rolled_back"
        );
        assert_eq!(rollback_calls.load(Ordering::SeqCst), 1);
        let status = coordinator.status("dev-rb-1").unwrap();
        assert_eq!(status.active_version.as_deref(), Some("1.0.0"));
        assert!(matches!(
            status.phase,
            UpdatePhase::RolledBack {
                restored_version: Some(ref v),
                ..
            } if v == "1.0.0"
        ));
        assert!(status.last_rollback.is_some());

        // When rollback hook itself fails, surface rollback_failed explicitly
        let fail_exec = Arc::new(FailingVerifyExecutor {
            verify_fails: true,
            rollback_fails: true,
            rollback_calls: Arc::clone(&rollback_calls),
        });
        let applied2 = execute_remote_update_request(
            &coordinator,
            fail_exec,
            &caller,
            RemoteUpdateRequest {
                req_id: Some("a2".into()),
                action: RemoteUpdateDispatchAction::ApplyStagedRestart {
                    target: "dev-rb-1".into(),
                    expected_version: "1.2.0".into(),
                },
            },
        )
        .await;
        assert!(!applied2.ok);
        assert_eq!(applied2.error.as_ref().unwrap().reason, "rollback_failed");
        assert!(matches!(
            coordinator.status("dev-rb-1").unwrap().phase,
            UpdatePhase::Failed { .. }
        ));
    }

    #[test]
    fn authorization_matrix_is_fail_closed() {
        let owner = RemoteUpdateCaller::host_owner("ui-owner");
        let peer_ok = RemoteUpdateCaller::mesh_peer("node-b", true, false, false, false);
        let peer_no_cap = RemoteUpdateCaller::mesh_peer("node-b", false, false, false, false);
        let peer_self = RemoteUpdateCaller::mesh_peer("node-a", true, true, false, false);
        let peer_phone = RemoteUpdateCaller::mesh_peer("node-p", true, false, true, false);
        let peer_revoked = RemoteUpdateCaller::mesh_peer("node-r", true, false, false, true);
        let mcp_root = RemoteUpdateCaller::mcp_caller("thr_root", true, false);
        let mcp_child = RemoteUpdateCaller::mcp_caller("thr_child", false, true);
        let mcp_worker = RemoteUpdateCaller::mcp_caller("thr_worker", true, true);
        let phone = RemoteUpdateCaller::phone_client("phone-1");
        let anon = RemoteUpdateCaller::unauthenticated();

        for action in [
            RemoteUpdateAction::ReadStatus,
            RemoteUpdateAction::RegisterTarget,
            RemoteUpdateAction::PreStage,
            RemoteUpdateAction::ApplyStagedRestart,
            RemoteUpdateAction::Rollback,
        ] {
            assert!(authorize_remote_update(&owner, action).is_ok());
            assert!(authorize_remote_update(&peer_ok, action).is_ok());
            assert!(authorize_remote_update(&peer_no_cap, action).is_err());
            assert!(authorize_remote_update(&peer_self, action).is_err());
            assert!(authorize_remote_update(&peer_phone, action).is_err());
            assert!(authorize_remote_update(&peer_revoked, action).is_err());
            assert!(authorize_remote_update(&phone, action).is_err());
            assert!(authorize_remote_update(&anon, action).is_err());
        }

        // Root MCP caller can read and mutate; child/worker MCP callers can read status but NEVER mutate
        assert!(authorize_remote_update(&mcp_root, RemoteUpdateAction::ReadStatus).is_ok());
        assert!(authorize_remote_update(&mcp_root, RemoteUpdateAction::PreStage).is_ok());
        assert!(authorize_remote_update(&mcp_root, RemoteUpdateAction::ApplyStagedRestart).is_ok());
        assert!(authorize_remote_update(&mcp_root, RemoteUpdateAction::Rollback).is_ok());

        assert!(authorize_remote_update(&mcp_child, RemoteUpdateAction::ReadStatus).is_ok());
        assert!(authorize_remote_update(&mcp_child, RemoteUpdateAction::PreStage).is_err());
        assert!(
            authorize_remote_update(&mcp_child, RemoteUpdateAction::ApplyStagedRestart).is_err()
        );
        assert!(authorize_remote_update(&mcp_child, RemoteUpdateAction::Rollback).is_err());
        assert!(authorize_remote_update(&mcp_worker, RemoteUpdateAction::PreStage).is_err());
    }
}
