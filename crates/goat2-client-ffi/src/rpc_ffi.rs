//! UniFFI megazord seam for `M1-B` (`HostRpcClientHandle` & stream subscriptions).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/rpc_ffi.rs` and
//! `crates/goat2-client-ffi/src/rpc_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI calls (no async futures).
//! - Lock is acquired INSIDE `catch_unwind` so a panic poisons the handle fail-closed.
//! - Zero `unwrap()` / `expect()` in production paths.
//! - Redacted fixed-reason error mapping (no Kotlin `message` override collisions).

mod errors;
mod types;

#[cfg(test)]
mod tests;

pub use errors::{FfiRpcError, FfiRpcErrorPayload};
pub use goat2_client_core::rpc::{DEFAULT_RPC_TIMEOUT_MS, RpcError, WS_CLOSE_REVOKED};
pub use types::{
    FfiRpcAttachOutcome, FfiRpcAttachedSocket, FfiRpcCloseReport, FfiRpcFailedRequest,
    FfiRpcInboundEvent, FfiRpcOutboundFrame, FfiRpcRequestSpec, FfiRpcResponseEnvelope,
    FfiRpcSessionConfig, FfiRpcSessionSnapshot, FfiRpcWireProtocol, FfiStreamTopic,
};

use crate::mobile_wire_ffi::FfiWireMachineRef;
use goat2_client_core::rpc::{
    ClientFrameWireHeaderKind, RemoteCommandBlock, RemoteCommandGateFlags, RemoteGateCategory,
    RoutedRpcEnvelope, RoutedRpcError, RpcMultiplexer, RpcSessionConfig,
    build_routed_rpc_envelope as core_build_routed_rpc_envelope,
    build_routed_rpc_envelope_with_gates as core_build_routed_rpc_envelope_with_gates,
};
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

/// UniFFI projection of `RemoteCommandGateFlags` (`host_status` `remote*` capability flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteCommandGateFlags {
    pub remote_panels: bool,
    pub remote_settings: bool,
    pub remote_storage_supported: Option<bool>,
    pub remote_provider_setup: bool,
    pub remote_provider_flows_supported: Option<bool>,
    pub remote_mcp_edit: bool,
    pub remote_source_control: bool,
    pub remote_computer_use: bool,
    pub remote_devices: bool,
    pub remote_secrets: bool,
    pub remote_memory: bool,
    pub remote_fleet_routing: bool,
    pub remote_bots: bool,
    pub remote_skills_mcp: bool,
    /// `host_status.remoteConversationBranching`: rewind, branch switch and checkpoint restore of a thread
    /// on another machine. Defaults to false, so a caller that does not pass it stays refused.
    #[uniffi(default = false)]
    pub remote_conversation_branching: bool,
    /// host_status.multiAccountSettings: the host answers patch_provider_accounts. None before a status.
    /// Defaults to None, so a caller that does not pass it stays refused.
    #[uniffi(default = None)]
    pub multi_account_settings_supported: Option<bool>,
}

impl From<RemoteCommandGateFlags> for FfiRemoteCommandGateFlags {
    fn from(v: RemoteCommandGateFlags) -> Self {
        Self {
            remote_panels: v.remote_panels,
            remote_settings: v.remote_settings,
            remote_storage_supported: v.remote_storage_supported,
            remote_provider_setup: v.remote_provider_setup,
            remote_provider_flows_supported: v.remote_provider_flows_supported,
            remote_mcp_edit: v.remote_mcp_edit,
            remote_source_control: v.remote_source_control,
            remote_computer_use: v.remote_computer_use,
            remote_devices: v.remote_devices,
            remote_secrets: v.remote_secrets,
            remote_memory: v.remote_memory,
            remote_fleet_routing: v.remote_fleet_routing,
            remote_bots: v.remote_bots,
            remote_skills_mcp: v.remote_skills_mcp,
            remote_conversation_branching: v.remote_conversation_branching,
            multi_account_settings_supported: v.multi_account_settings_supported,
        }
    }
}

impl From<FfiRemoteCommandGateFlags> for RemoteCommandGateFlags {
    fn from(v: FfiRemoteCommandGateFlags) -> Self {
        Self {
            remote_panels: v.remote_panels,
            remote_settings: v.remote_settings,
            remote_storage_supported: v.remote_storage_supported,
            remote_provider_setup: v.remote_provider_setup,
            remote_provider_flows_supported: v.remote_provider_flows_supported,
            remote_mcp_edit: v.remote_mcp_edit,
            remote_source_control: v.remote_source_control,
            remote_computer_use: v.remote_computer_use,
            remote_devices: v.remote_devices,
            remote_secrets: v.remote_secrets,
            remote_memory: v.remote_memory,
            remote_fleet_routing: v.remote_fleet_routing,
            // A phone reaches every machine itself, so it never sends cloud_agent for another one.
            cloud_agents: false,
            remote_bots: v.remote_bots,
            // The same holds for routines: a phone lists and changes them on the machine it is connected to.
            remote_routines: false,
            remote_skills_mcp: v.remote_skills_mcp,
            remote_conversation_branching: v.remote_conversation_branching,
            multi_account_settings_supported: v.multi_account_settings_supported,
        }
    }
}

fn gate_category_label(category: RemoteGateCategory) -> &'static str {
    match category {
        RemoteGateCategory::Panels => "panels",
        RemoteGateCategory::Settings => "settings",
        RemoteGateCategory::ProviderFlows => "provider_flows",
        RemoteGateCategory::Storage => "storage",
        RemoteGateCategory::Branching => "branching",
    }
}

fn wire_header_kind_label(kind: ClientFrameWireHeaderKind) -> &'static str {
    match kind {
        ClientFrameWireHeaderKind::Command => "command",
        ClientFrameWireHeaderKind::RequestNoClientRequestId => "request_no_client_request_id",
        ClientFrameWireHeaderKind::Subscription => "subscription",
        ClientFrameWireHeaderKind::Bare => "bare",
    }
}

/// UniFFI record describing a remote command gate refusal (`R-19A`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteCommandBlock {
    pub category: String,
    pub code: String,
    pub reason: String,
    pub detail_message: String,
    pub retryable: bool,
}

impl From<RemoteCommandBlock> for FfiRemoteCommandBlock {
    fn from(v: RemoteCommandBlock) -> Self {
        Self {
            category: gate_category_label(v.category).to_owned(),
            code: v.code,
            reason: v.reason,
            detail_message: v.message,
            retryable: v.retryable,
        }
    }
}

/// Canonical routed Host WS RPC envelope ready for socket transmission (redacted `Debug`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRoutedRpcEnvelope {
    pub method: String,
    pub target_node_id: String,
    pub transport_env_id: String,
    pub is_remote: bool,
    pub injected_machine: Option<FfiWireMachineRef>,
    /// `"command"`, `"request_no_client_request_id"`, `"subscription"`, or `"bare"`.
    pub wire_header_kind: String,
    pub payload_json: String,
}

impl fmt::Debug for FfiRoutedRpcEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRoutedRpcEnvelope")
            .field("method", &self.method)
            .field("target_node_id", &self.target_node_id)
            .field("transport_env_id", &self.transport_env_id)
            .field("is_remote", &self.is_remote)
            .field("injected_machine", &self.injected_machine)
            .field("wire_header_kind", &self.wire_header_kind)
            .field("payload_json", &"[REDACTED]")
            .finish()
    }
}

impl From<RoutedRpcEnvelope> for FfiRoutedRpcEnvelope {
    fn from(v: RoutedRpcEnvelope) -> Self {
        Self {
            method: v.method,
            target_node_id: v.target_node_id,
            transport_env_id: v.transport_env_id,
            is_remote: v.is_remote,
            injected_machine: v.injected_machine.map(Into::into),
            wire_header_kind: wire_header_kind_label(v.wire_header_kind).to_owned(),
            payload_json: v.payload_json,
        }
    }
}

/// Panic-safe, Kotlin-safe fail-closed error taxonomy for `build_routed_rpc_envelope` (`R-19A`).
///
/// No variant carries a field named `message`, preventing Kotlin `Exception.message` collisions.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiRoutedRpcError {
    #[error("invalid identifier `{field}`: {reason}")]
    InvalidIdentifier { field: String, reason: String },
    #[error("invalid host environment id for `{field}`")]
    InvalidHostEnvironmentId { field: String },
    #[error("pen transport node id cannot be used for `{field}`")]
    ConflatedPenNodeId { field: String },
    #[error("invalid params_json: {reason}")]
    InvalidParamsJson { reason: String },
    #[error("params_json must not override reserved wire key `{key}`")]
    ReservedEnvelopeKey { key: String },
    #[error("params_json.threadId must not carry unparsed `goat2-remote:` prefix")]
    UnparsedRemoteThreadId,
    #[error("invalid params_json.machine: {reason}")]
    InvalidMachineRef { reason: String },
    #[error("params_json.machine.nodeId conflicts with target_node_id")]
    ConflictingMachineTarget,
    #[error("method `{method}` is local-only and cannot be routed to a remote peer")]
    LocalOnlyRemoteAttempt { method: String },
    #[error("method `{method}` does not support remote peer execution yet")]
    RemoteUnsupported { method: String },
    #[error("unknown method `{method}` cannot be routed to a remote peer")]
    UnknownRemoteMethod { method: String },
    #[error("method `{method}` requires a non-empty `client_request_id`")]
    MissingClientRequestId { method: String },
    #[error("remote command gate blocked `{method}` ({reason}): {detail}")]
    RemoteCapabilityBlocked {
        method: String,
        category: String,
        code: String,
        reason: String,
        detail: String,
    },
    #[error("routed RPC frame of {bytes} bytes exceeds limit of {limit} bytes")]
    PayloadTooLarge { bytes: u64, limit: u64 },
}

impl From<RoutedRpcError> for FfiRoutedRpcError {
    fn from(err: RoutedRpcError) -> Self {
        match err {
            RoutedRpcError::InvalidIdentifier { field, reason } => {
                Self::InvalidIdentifier { field, reason }
            }
            RoutedRpcError::InvalidHostEnvironmentId { field } => {
                Self::InvalidHostEnvironmentId { field }
            }
            RoutedRpcError::ConflatedPenNodeId { field } => Self::ConflatedPenNodeId { field },
            RoutedRpcError::InvalidParamsJson { reason } => Self::InvalidParamsJson { reason },
            RoutedRpcError::ReservedEnvelopeKey { key } => Self::ReservedEnvelopeKey { key },
            RoutedRpcError::UnparsedRemoteThreadId => Self::UnparsedRemoteThreadId,
            RoutedRpcError::InvalidMachineRef { reason } => Self::InvalidMachineRef { reason },
            RoutedRpcError::ConflictingMachineTarget => Self::ConflictingMachineTarget,
            RoutedRpcError::LocalOnlyRemoteAttempt { method } => {
                Self::LocalOnlyRemoteAttempt { method }
            }
            RoutedRpcError::RemoteUnsupported { method } => Self::RemoteUnsupported { method },
            RoutedRpcError::UnknownRemoteMethod { method } => Self::UnknownRemoteMethod { method },
            RoutedRpcError::MissingClientRequestId { method } => {
                Self::MissingClientRequestId { method }
            }
            RoutedRpcError::RemoteCapabilityBlocked { method, block } => {
                Self::RemoteCapabilityBlocked {
                    method,
                    category: gate_category_label(block.category).to_owned(),
                    code: block.code,
                    reason: block.reason,
                    detail: block.message,
                }
            }
            RoutedRpcError::PayloadTooLarge { bytes, limit } => {
                Self::PayloadTooLarge { bytes, limit }
            }
        }
    }
}

/// Fail-closed baseline remote command gate flags (no capabilities advertised yet).
#[uniffi::export]
pub fn default_remote_command_gate_flags() -> FfiRemoteCommandGateFlags {
    RemoteCommandGateFlags::none().into()
}

/// Convenience flags with every remote command gate enabled.
#[uniffi::export]
pub fn all_supported_remote_command_gate_flags() -> FfiRemoteCommandGateFlags {
    RemoteCommandGateFlags::all_supported().into()
}

/// Single canonical routed Host WS RPC envelope builder (`R-19A`).
///
/// Validates `remote_gates`, auto-injects `machine` for remote peers (`target_node_id !=
/// transport_env_id`), and fails closed on local-only, refused, or unknown remote attempts.
#[uniffi::export]
pub fn build_routed_rpc_envelope(
    method: String,
    params_json: String,
    target_node_id: String,
    transport_env_id: String,
    req_id: String,
    client_request_id: Option<String>,
) -> Result<FfiRoutedRpcEnvelope, FfiRoutedRpcError> {
    core_build_routed_rpc_envelope(
        &method,
        &params_json,
        &target_node_id,
        &transport_env_id,
        &req_id,
        client_request_id.as_deref(),
    )
    .map(Into::into)
    .map_err(Into::into)
}

/// Canonical routed Host WS RPC envelope builder with optional human-readable `target_machine_name`
/// and connected-host `FfiRemoteCommandGateFlags` enforcement (`R-19A`).
#[allow(clippy::too_many_arguments)] // -- UniFFI export keeps explicit target/transport/gate parameters
#[uniffi::export]
pub fn build_routed_rpc_envelope_with_gates(
    method: String,
    params_json: String,
    target_node_id: String,
    target_machine_name: Option<String>,
    transport_env_id: String,
    req_id: String,
    client_request_id: Option<String>,
    gate_flags: Option<FfiRemoteCommandGateFlags>,
) -> Result<FfiRoutedRpcEnvelope, FfiRoutedRpcError> {
    let core_flags: Option<RemoteCommandGateFlags> = gate_flags.map(Into::into);
    core_build_routed_rpc_envelope_with_gates(
        &method,
        &params_json,
        &target_node_id,
        target_machine_name.as_deref(),
        &transport_env_id,
        &req_id,
        client_request_id.as_deref(),
        core_flags.as_ref(),
    )
    .map(Into::into)
    .map_err(Into::into)
}

/// Default Host WS RPC multiplexer configuration exported to Swift and Kotlin.
#[uniffi::export]
pub fn default_rpc_session_config() -> FfiRpcSessionConfig {
    RpcSessionConfig::default().into()
}

/// Thread-safe, synchronous UniFFI handle wrapping [`RpcMultiplexer`].
#[derive(uniffi::Object)]
pub struct HostRpcClientHandle {
    inner: Mutex<RpcMultiplexer>,
}

impl HostRpcClientHandle {
    fn with_mux<T, F>(&self, op: F) -> Result<T, FfiRpcError>
    where
        F: FnOnce(&mut RpcMultiplexer) -> Result<T, FfiRpcError>,
    {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = self.inner.lock().map_err(|_| FfiRpcError::Poisoned)?;
            op(&mut guard)
        }))
        .unwrap_or(Err(FfiRpcError::Poisoned))
    }

    /// Zero-allocation authoritative attachment fencing check against `RpcMultiplexer`.
    /// Fails closed (`false`) on empty/whitespace identifiers, detached/mismatched sockets, or a
    /// poisoned RPC mutex.
    pub(crate) fn is_attachment_active(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> bool {
        if environment_id.trim().is_empty() || socket_id.trim().is_empty() {
            return false;
        }
        self.with_mux(|mux| {
            Ok(mux.is_attachment_active(environment_id, socket_id, attachment_epoch))
        })
        .unwrap_or(false)
    }

    /// [Self::on_socket_closed] with the node's authenticated refusal reason. Not exported: only the
    /// native client's Pen pipeline knows the reason.
    pub(crate) fn on_socket_closed_with_refusal(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        close_code: Option<u16>,
        refusal_reason: Option<&str>,
    ) -> Result<FfiRpcCloseReport, FfiRpcError> {
        self.with_mux(|mux| {
            mux.on_socket_closed_with_refusal(
                environment_id,
                socket_id,
                attachment_epoch,
                close_code,
                refusal_reason,
            )
            .map(Into::into)
            .map_err(Into::into)
        })
    }
}

#[uniffi::export]
impl HostRpcClientHandle {
    /// Construct a handle with default bounds (`HostWs` protocol, `8 MiB` cap, `30s` timeout).
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RpcMultiplexer::with_defaults()),
        })
    }

    /// Construct a handle with caller-supplied bounded configuration.
    #[uniffi::constructor]
    pub fn with_config(config: FfiRpcSessionConfig) -> Result<Arc<Self>, FfiRpcError> {
        let core_cfg = RpcSessionConfig::try_from(config)?;
        let mux = RpcMultiplexer::new(core_cfg).map_err(FfiRpcError::from)?;
        Ok(Arc::new(Self {
            inner: Mutex::new(mux),
        }))
    }

    /// Attach `socket_id` as the sole active socket for `environment_id`, returning its fresh
    /// monotonic `attachment_epoch`.
    pub fn attach_socket(
        &self,
        environment_id: String,
        socket_id: String,
    ) -> Result<FfiRpcAttachOutcome, FfiRpcError> {
        self.with_mux(|mux| {
            mux.attach_socket(&environment_id, &socket_id)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Clear a `4401` revocation latch after explicit re-authentication or re-pairing.
    pub fn clear_revocation(&self, environment_id: String) -> Result<bool, FfiRpcError> {
        self.with_mux(|mux| mux.clear_revocation(&environment_id).map_err(Into::into))
    }

    /// Allocate a monotonic correlation ID, register its deadline at `now_ms`, and encode the
    /// outbound frame while keeping `client_request_id` (idempotency) separate from correlation.
    pub fn begin_request(
        &self,
        spec: FfiRpcRequestSpec,
        socket_id: String,
        attachment_epoch: u64,
        client_request_id: Option<String>,
        now_ms: u64,
    ) -> Result<FfiRpcOutboundFrame, FfiRpcError> {
        let core_spec = spec.into();
        self.with_mux(|mux| {
            mux.begin_request(
                &core_spec,
                &socket_id,
                attachment_epoch,
                client_request_id.as_deref(),
                now_ms,
            )
            .map(Into::into)
            .map_err(Into::into)
        })
    }

    /// Cancel an in-flight request by ID.
    pub fn cancel_request(
        &self,
        request_id: String,
    ) -> Result<Option<FfiRpcFailedRequest>, FfiRpcError> {
        self.with_mux(|mux| Ok(mux.cancel_request(&request_id).map(Into::into)))
    }

    /// Register a stream subscription on the active attachment and encode its subscribe frame.
    pub fn subscribe(
        &self,
        scope_id: String,
        socket_id: String,
        attachment_epoch: u64,
        topic: FfiStreamTopic,
        params_json: Option<String>,
    ) -> Result<FfiRpcOutboundFrame, FfiRpcError> {
        let core_topic = topic.into();
        self.with_mux(|mux| {
            mux.subscribe(
                &scope_id,
                &socket_id,
                attachment_epoch,
                core_topic,
                params_json.as_deref(),
            )
            .map(Into::into)
            .map_err(Into::into)
        })
    }

    /// Replay retained desired stream subscriptions for `environment_id` onto the active
    /// `(socket_id, attachment_epoch)` attachment using each subscription's latest cursor.
    pub fn replay_subscriptions_for_environment(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
    ) -> Result<Vec<FfiRpcOutboundFrame>, FfiRpcError> {
        self.with_mux(|mux| {
            mux.replay_subscriptions_for_environment(&environment_id, &socket_id, attachment_epoch)
                .map(|list| list.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    /// Unsubscribe one stream subscription by ID.
    pub fn unsubscribe(
        &self,
        subscription_id: String,
    ) -> Result<Option<FfiRpcOutboundFrame>, FfiRpcError> {
        self.with_mux(|mux| {
            mux.unsubscribe(&subscription_id)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    /// Remove every subscription owned by `scope_id` and emit outbound unsubscribe frames.
    pub fn remove_scope(&self, scope_id: String) -> Result<Vec<FfiRpcOutboundFrame>, FfiRpcError> {
        self.with_mux(|mux| {
            mux.remove_scope(&scope_id)
                .map(|list| list.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    /// Handle socket close or teardown. Never latches revocation: a close without the node's
    /// refusal reason cannot tell a removed device from a GOAT that restarts.
    pub fn on_socket_closed(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        close_code: Option<u16>,
    ) -> Result<FfiRpcCloseReport, FfiRpcError> {
        self.with_mux(|mux| {
            mux.on_socket_closed(&environment_id, &socket_id, attachment_epoch, close_code)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Snapshot attached sockets, pending counts, and revoked environments.
    pub fn snapshot(&self) -> Result<FfiRpcSessionSnapshot, FfiRpcError> {
        self.with_mux(|mux| Ok(mux.snapshot().into()))
    }
}

/// Not called by an app today, so not exported.
impl HostRpcClientHandle {
    /// Fail all in-flight requests whose deadline is `<= now_ms`.
    pub fn expire_deadlines(&self, now_ms: u64) -> Result<Vec<FfiRpcFailedRequest>, FfiRpcError> {
        self.with_mux(|mux| {
            Ok(mux
                .expire_deadlines(now_ms)
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    /// Validate, epoch-fence, and route one raw inbound host WebSocket JSON frame.
    pub fn handle_ingress_frame(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        raw_json: String,
    ) -> Result<FfiRpcInboundEvent, FfiRpcError> {
        self.with_mux(|mux| {
            mux.handle_ingress_frame(&environment_id, &socket_id, attachment_epoch, &raw_json)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    #[cfg(test)]
    pub(crate) fn poison_for_test(&self) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = self.inner.lock().expect("lock before test poison");
            panic!("intentional test poison");
        }));
    }
}
