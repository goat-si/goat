//! The `/mesh/rpc` peer RPC wire protocol (requests, operations, responses) and the transport
//! abstraction for opening a peer stream, moved unchanged from goat2-host `mcp/remote_dispatch.rs`
//! (PART_HOT Wave 0b; `goat2_host::mcp::remote_dispatch` re-exports them). The RPC client, the
//! production Pen dialer and the server handlers stay in goat2-host.

use async_trait::async_trait;
use goat2_contracts::{
    InputMode, LaunchLineage, ModelSelection, ProjectId, RunId, RuntimeMode, ThreadId,
    WorkspaceStrategy,
};
use goat2_host_api::{
    ErrorCode, OriginReportStatus, ReportDeliveryMode, SurfaceResult, ThreadListArgs,
    ThreadReadArgs,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::peer::PeerIo;

// ------------------------------------------------------------------ Peer RPC wire protocol

/// Whether a remote launch was initiated via `thread.launch` or `task.create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteWorkKind {
    Launch,
    Task,
}

/// Whether an origin report came from an explicit `origin.report` call or from host run observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginReportSource {
    Agent,
    Runtime,
}

/// One authenticated Pen 2 peer RPC request sent on `/mesh/rpc`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcRequest {
    pub req_id: String,
    pub body: PeerRpcBody,
}

/// Peer RPC operation variants.
/// Wire enum: variants are built once per RPC and serialized, so their size difference is harmless.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PeerRpcBody {
    UiNewThreadOptions {},
    UiListRefs {
        request: UiListRefsRequest,
    },
    UiStartThread {
        request: UiStartRequest,
    },
    UiThreadControl {
        #[serde(deserialize_with = "deserialize_ui_thread_control")]
        frame: goat2_contracts::ClientFrame,
    },
    UiThreadPanel {
        #[serde(deserialize_with = "crate::ws::remote_panel::deserialize_ui_thread_panel")]
        frame: Box<goat2_contracts::ClientFrame>,
    },
    LaunchThread {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        correlation_id: String,
        work_kind: RemoteWorkKind,
        title: String,
        #[serde(default)]
        project_id: Option<ProjectId>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        scratch: Option<bool>,
        #[serde(default)]
        model_selection: Option<ModelSelection>,
        #[serde(default)]
        fallback_model_selection: Option<ModelSelection>,
        #[serde(default)]
        runtime_mode: Option<RuntimeMode>,
        #[serde(default)]
        workspace_strategy: Option<WorkspaceStrategy>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default = "default_true")]
        notify_on_completion: bool,
        #[serde(default)]
        report_delivery: ReportDeliveryMode,
        #[serde(default)]
        client_request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_thread_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launched_by: Option<LaunchLineage>,
    },
    SendThread {
        caller_thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_runtime_mode: Option<RuntimeMode>,
        thread_id: ThreadId,
        text: String,
        #[serde(default)]
        mode: Option<InputMode>,
        #[serde(default)]
        client_request_id: Option<String>,
    },
    ReadThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        #[serde(default)]
        before: Option<u64>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ReadThreadOptions {
        caller_thread_id: ThreadId,
        args: ThreadReadArgs,
    },
    ListThreads {
        caller_thread_id: ThreadId,
        args: ThreadListArgs,
    },
    StatusThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
    },
    DeliverOriginReport {
        correlation_id: String,
        remote_thread_id: ThreadId,
        #[serde(default)]
        run_id: Option<RunId>,
        #[serde(default)]
        sequence: Option<u64>,
        status: OriginReportStatus,
        summary: String,
        source: OriginReportSource,
        #[serde(default)]
        idempotency_key: Option<String>,
    },
}

/// Closed person-origin ref listing payload (remote new-worktree base picker).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiListRefsRequest {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    #[serde(default)]
    pub include_matching_remote_refs: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_kind: Option<goat2_contracts::VcsRefKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Closed person-origin launch payload; it grants no agent-origin authority.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStartRequest {
    pub client_request_id: String,
    pub title: Option<String>,
    pub model_selection: ModelSelection,
    pub runtime_mode: Option<RuntimeMode>,
    pub cwd: Option<String>,
    pub text: Option<String>,
    pub project_id: Option<ProjectId>,
    pub workspace_strategy: Option<WorkspaceStrategy>,
}

// The UI operation is closed independently of ClientFrame, whose other variants are not
// authorized on the peer surface. The target is always local at the receiving host.
fn deserialize_ui_thread_control<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goat2_contracts::ClientFrame, D::Error> {
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI command"))?;
    let allowed: &[&str] = match object.get("type").and_then(Value::as_str) {
        Some("send_input") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "text",
            "mode",
            "attachments",
            "workspaceStrategy",
        ],
        Some("stop_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("mark_read") => &["type", "reqId", "clientRequestId", "threadId", "seq"],
        Some("resolve_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "outcome",
            "text",
            "answers",
            "optionId",
        ],
        _ => return Err(D::Error::custom("unsupported UI command")),
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(D::Error::custom("unknown UI command field"));
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}

fn default_true() -> bool {
    true
}

/// Structured error returned inside a `PeerRpcResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcError {
    pub code: ErrorCode,
    pub reason: String,
    pub message: String,
    pub retryable: bool,
}

/// One Pen 2 peer RPC response sent back on `/mesh/rpc`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcResponse {
    pub req_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PeerRpcError>,
}

impl PeerRpcResponse {
    pub fn ok(req_id: String, value: Value) -> Self {
        Self {
            req_id,
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    pub fn err(
        req_id: String,
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            req_id,
            ok: false,
            value: None,
            error: Some(PeerRpcError {
                code,
                reason: reason.into(),
                message: message.into(),
                retryable,
            }),
        }
    }

    pub fn from_surface(req_id: String, result: SurfaceResult) -> Self {
        match result {
            SurfaceResult::Ok { value, .. } => Self::ok(req_id, value),
            SurfaceResult::Error { error } => Self::err(
                req_id,
                error.code,
                error.reason,
                error.message,
                error.retryable,
            ),
            SurfaceResult::NeedsHuman { handoff, .. } => Self::err(
                req_id,
                ErrorCode::FailedPrecondition,
                "needs_human",
                format!("Remote operation requires human action: {}", handoff.title),
                false,
            ),
        }
    }

    pub fn into_surface(self) -> SurfaceResult {
        if self.ok {
            SurfaceResult::ok(self.value.unwrap_or_else(|| json!({})))
        } else if let Some(err) = self.error {
            SurfaceResult::err(err.code, err.reason, err.message, err.retryable)
        } else {
            SurfaceResult::err(
                ErrorCode::Internal,
                "remote_error",
                "Remote peer returned an empty error",
                true,
            )
        }
    }
}

// ------------------------------------------------------------------ Peer dialer abstraction

/// An opened raw transport stream to a peer's `ws::peer::peer_router`.
pub struct OpenedPeerStream {
    pub stream: PeerIo,
    pub peer_node_id: String,
    pub peer_name: String,
    pub expect_device: Option<String>,
}

/// Why dialing a peer failed (always pre-send: nothing ran on the remote peer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteDialError {
    UnknownPeer(String),
    Unreachable(String),
}

impl RemoteDialError {
    pub fn into_surface(self) -> SurfaceResult {
        let message = match self {
            Self::UnknownPeer(host) => format!("Peer host '{host}' is unknown or offline"),
            Self::Unreachable(msg) => msg,
        };
        // Pre-send failure: classified as `before(Unavailable)` in `failure_classes.rs` so keyed
        // retries cleanly release `clientRequestId` instead of poisoning it as `outcome_unknown`.
        SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", message, true)
    }
}

/// Transport abstraction for opening a Pen 2 peer stream to another `goat2-host`.
///
/// Production uses [`PenPeerDialer`] over `goat2_mesh::pen::open_service`. Integration tests can
/// inject an in-process/loopback dialer wired directly to another `Host`'s `ws::peer::peer_router`.
#[async_trait]
pub trait PeerDialer: Send + Sync + 'static {
    /// Resolve a UI device ID without accepting names or unbound identities.
    fn resolve_ui_device(&self, _device_id: &str) -> Option<String> {
        None
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError>;
    /// Whether this authenticated Pen node has a trusted device binding.
    fn is_bound_peer(&self, _node_id: &str) -> bool {
        false
    }
    fn bound_peers(&self) -> Vec<String> {
        Vec::new()
    }
    /// The device id and display name bound to an authenticated Pen node.
    fn bound_peer_identity(&self, _node_id: &str) -> Option<(String, String)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_control_wire_rejects_other_commands_extra_fields_and_forwarding() {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"stop_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}}});
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        }
        let mut invalid = valid;
        invalid["body"]["frame"]["type"] = json!("archive_thread");
        assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        // A read mark is accepted for this host's own thread only: no machine, no other fields.
        let read = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"mark_read", "reqId":"r", "clientRequestId":"c", "threadId":"t", "seq": 4}}});
        assert!(serde_json::from_value::<PeerRpcRequest>(read.clone()).is_ok());
        for field in ["machine", "text"] {
            let mut invalid = read.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        }
    }
}
