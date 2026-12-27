//! UniFFI megazord export surface for GOAT 2 mobile wire routing, stateless feed/board/request/
//! pagination projections, and real-contract verification (`LANE-RS-9`).
//!
//! All exports are strictly synchronous, panic-free (zero `.unwrap()`/`.expect()` in production
//! paths), and prefixed with `FfiWire*` / `wire_*` to avoid symbol collisions across the crate.

use crate::rpc_ffi::{
    FfiRemoteCommandBlock, FfiRemoteCommandGateFlags, FfiRoutedRpcEnvelope, FfiRoutedRpcError,
};
use goat2_client_core::contract_verify::{
    ContractValidationResult, validate_pen_http_request, validate_phone_client_frame,
    validate_phone_http_route,
};
use goat2_client_core::feed_projection::{
    FeedProjectionError, HistoryPaginationState, PaginationNextAction, ProjectedInboxItem,
    ProjectedLogEvent, ProjectedLogLine, ProjectedMessageRole, ProjectedTurnItem,
    classify_log_line, compute_history_pagination_state, extract_inherited_input_role,
    is_assistant_markdown_stream, is_placeholder_reply, project_board_read_result,
    project_board_update, project_inbox_item, project_thread_caught_up,
};
use goat2_client_core::routing::{
    ExpectedPoolOwnerRef, PairedHostRecord, ParsedRemoteThreadId, PenHttpTarget, PoolOwnerView,
    ResolvedWireThreadTarget, RoutingError, WireMachineRef, encode_remote_thread_id,
    is_valid_host_environment_id, is_valid_pen_node_id, parse_remote_thread_id,
    resolve_expected_pool_owner_for_bot, resolve_pen_http_target, resolve_pen_relays,
    resolve_wire_machine_ref, resolve_wire_thread_target,
};
use goat2_client_core::rpc::{
    ClientFrameMachineSupport, RemoteCommandGateFlags, RemoteGateCheckError,
    build_routed_rpc_envelope, build_routed_rpc_envelope_with_gates,
    check_remote_command_gate_json, classify_client_frame_machine_support,
    method_supports_remote_machine, method_supports_remote_machine_with_gates,
};
use serde_json::Value;

mod thread_page;
mod usage_limit;
pub use thread_page::wire_project_thread_page_json;
pub use usage_limit::{FfiWireUsageLimitRecovery, wire_project_usage_limit_recovery};

/// Redacted error surface for mobile wire routing & projection FFI calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiMobileWireError {
    #[error("invalid host environment id")]
    InvalidHostEnvironmentId,
    #[error("pen transport node id cannot be used where a host environment id is required")]
    ConflatedPenNodeId,
    #[error("invalid pen node id")]
    InvalidPenNodeId,
    #[error("invalid machine display name")]
    InvalidMachineName,
    #[error("invalid pool owner state: {reason}")]
    InvalidPoolOwner { reason: String },
    #[error("pool owner for host is not ready (phase: {phase})")]
    PoolOwnerNotReady { phase: String },
    #[error("invalid HTTP route path")]
    InvalidRoutePath,
    #[error("no directly paired host or fleet hub can reach target environment")]
    NoReachableTransport,
    #[error("route does not support ?machine= peer proxying")]
    RouteNotProxyable,
    #[error("invalid wire JSON: {reason}")]
    InvalidJson { reason: String },
    #[error("missing required field: {field}")]
    MissingField { field: String },
}

impl From<RoutingError> for FfiMobileWireError {
    fn from(err: RoutingError) -> Self {
        match err {
            RoutingError::InvalidHostEnvironmentId => Self::InvalidHostEnvironmentId,
            RoutingError::ConflatedPenNodeId => Self::ConflatedPenNodeId,
            RoutingError::InvalidPenNodeId => Self::InvalidPenNodeId,
            RoutingError::InvalidMachineName => Self::InvalidMachineName,
            RoutingError::InvalidPoolOwner { reason } => Self::InvalidPoolOwner { reason },
            RoutingError::PoolOwnerNotReady { phase } => Self::PoolOwnerNotReady { phase },
            RoutingError::InvalidRoutePath => Self::InvalidRoutePath,
            RoutingError::NoReachableTransport => Self::NoReachableTransport,
            RoutingError::RouteNotProxyable => Self::RouteNotProxyable,
        }
    }
}

impl From<FeedProjectionError> for FfiMobileWireError {
    fn from(err: FeedProjectionError) -> Self {
        match err {
            FeedProjectionError::InvalidJson(reason) => Self::InvalidJson { reason },
            FeedProjectionError::MissingField(field) => Self::MissingField {
                field: field.to_owned(),
            },
        }
    }
}

/// Decoded `goat2-remote:<nodeId>:<rawThreadId>` pair.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireParsedRemoteThreadId {
    pub machine_node_id: String,
    pub raw_thread_id: String,
}

impl From<ParsedRemoteThreadId> for FfiWireParsedRemoteThreadId {
    fn from(v: ParsedRemoteThreadId) -> Self {
        Self {
            machine_node_id: v.machine_node_id,
            raw_thread_id: v.raw_thread_id,
        }
    }
}

/// Paired host identity record passed from mobile persistence.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWirePairedHost {
    pub environment_id: String,
    pub pen_node_id: Option<String>,
    pub display_name: Option<String>,
}

impl From<FfiWirePairedHost> for PairedHostRecord {
    fn from(v: FfiWirePairedHost) -> Self {
        Self {
            environment_id: v.environment_id,
            pen_node_id: v.pen_node_id,
            display_name: v.display_name,
        }
    }
}

/// Canonical wire `MachineRef`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireMachineRef {
    pub node_id: String,
    pub name: String,
}

impl From<WireMachineRef> for FfiWireMachineRef {
    fn from(v: WireMachineRef) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
        }
    }
}

/// Resolved wire thread target (raw `threadId` + optional remote `MachineRef`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireResolvedThreadTarget {
    pub raw_thread_id: String,
    pub target_env_id: String,
    pub machine: Option<FfiWireMachineRef>,
}

impl From<ResolvedWireThreadTarget> for FfiWireResolvedThreadTarget {
    fn from(v: ResolvedWireThreadTarget) -> Self {
        Self {
            raw_thread_id: v.raw_thread_id,
            target_env_id: v.target_env_id,
            machine: v.machine.map(Into::into),
        }
    }
}

/// Applied `HostStatus.poolOwner` snapshot passed to `wire_resolve_expected_pool_owner`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWirePoolOwnerView {
    pub v: u32,
    pub cluster_id: String,
    pub node_id: String,
    pub generation: u64,
    pub roster_revision: u64,
    pub phase: String,
    pub hub_managed: bool,
    pub roster_bot_ids: Vec<String>,
}

impl From<FfiWirePoolOwnerView> for PoolOwnerView {
    fn from(v: FfiWirePoolOwnerView) -> Self {
        Self {
            v: v.v,
            cluster_id: v.cluster_id,
            node_id: v.node_id,
            generation: v.generation,
            roster_revision: v.roster_revision,
            phase: v.phase,
            hub_managed: v.hub_managed,
            roster_bot_ids: v.roster_bot_ids,
        }
    }
}

/// Wire `ExpectedPoolOwner` record with canonical decimal-string counters and pre-formatted JSON.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireExpectedPoolOwner {
    pub cluster_id: String,
    pub node_id: String,
    pub generation: u64,
    pub roster_revision: u64,
    pub wire_json: String,
}

impl From<ExpectedPoolOwnerRef> for FfiWireExpectedPoolOwner {
    fn from(v: ExpectedPoolOwnerRef) -> Self {
        let wire_json = v.to_wire_json().to_string();
        Self {
            cluster_id: v.cluster_id,
            node_id: v.node_id,
            generation: v.generation,
            roster_revision: v.roster_revision,
            wire_json,
        }
    }
}

/// Resolved Pen HTTP transport target and optional `?machine=` rewritten path.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWirePenHttpTarget {
    pub transport_env_id: String,
    pub resolved_path: String,
    pub machine_query_node_id: Option<String>,
    pub is_relayed: bool,
}

impl From<PenHttpTarget> for FfiWirePenHttpTarget {
    fn from(v: PenHttpTarget) -> Self {
        Self {
            transport_env_id: v.transport_env_id,
            resolved_path: v.resolved_path,
            machine_query_node_id: v.machine_query_node_id,
            is_relayed: v.is_relayed,
        }
    }
}

/// Compact typed summary of a classified `LogLine`, alongside full JSON in `projected_json`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireLogLineProjection {
    pub seq: Option<u64>,
    pub raw_type: String,
    pub event_kind: String,
    pub role: Option<String>,
    pub is_human: bool,
    pub clears_assistant_streaming: bool,
    pub suppressed_placeholder: bool,
    pub mirror_dedup_key: Option<String>,
    pub projected_json: String,
}

fn role_label(role: ProjectedMessageRole) -> &'static str {
    match role {
        ProjectedMessageRole::Human => "human",
        ProjectedMessageRole::Assistant => "assistant",
        ProjectedMessageRole::Agent => "agent",
        ProjectedMessageRole::System => "system",
        ProjectedMessageRole::Tool => "tool",
    }
}

fn summarize_log_line(
    projected: &ProjectedLogLine,
) -> Result<FfiWireLogLineProjection, FfiMobileWireError> {
    let projected_json =
        serde_json::to_string(projected).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })?;
    let (event_kind, role, is_human, suppressed_placeholder, mirror_dedup_key) =
        match &projected.event {
            ProjectedLogEvent::UserNotified {
                role,
                suppressed_placeholder,
                mirror_dedup_key,
                ..
            } => (
                "user_notified",
                Some(role_label(*role).to_owned()),
                false,
                *suppressed_placeholder,
                mirror_dedup_key.clone(),
            ),
            ProjectedLogEvent::InputAccepted { role, is_human, .. } => (
                "input_accepted",
                Some(role_label(*role).to_owned()),
                *is_human,
                false,
                None,
            ),
            ProjectedLogEvent::ItemCompleted { item, .. } => match item {
                ProjectedTurnItem::UserMessage { role, is_human, .. } => (
                    "item_completed:user_message",
                    Some(role_label(*role).to_owned()),
                    *is_human,
                    false,
                    None,
                ),
                ProjectedTurnItem::AssistantMessage {
                    suppressed_placeholder,
                    mirror_dedup_key,
                    ..
                } => (
                    "item_completed:assistant_message",
                    Some("assistant".to_owned()),
                    false,
                    *suppressed_placeholder,
                    mirror_dedup_key.clone(),
                ),
                ProjectedTurnItem::Error { .. } => (
                    "item_completed:error",
                    Some("system".to_owned()),
                    false,
                    false,
                    None,
                ),
                ProjectedTurnItem::SystemNotice { .. } => (
                    "item_completed:system_notice",
                    Some("system".to_owned()),
                    false,
                    false,
                    None,
                ),
                ProjectedTurnItem::WorkspacePreparation { .. } => (
                    "item_completed:workspace_preparation",
                    Some("system".to_owned()),
                    false,
                    false,
                    None,
                ),
                ProjectedTurnItem::DynamicTool { .. } => (
                    "item_completed:dynamic_tool",
                    Some("tool".to_owned()),
                    false,
                    false,
                    None,
                ),
                _ => (
                    "item_completed",
                    Some("assistant".to_owned()),
                    false,
                    false,
                    None,
                ),
            },
            ProjectedLogEvent::RequestOpened { .. } => (
                "request_opened",
                Some("system".to_owned()),
                false,
                false,
                None,
            ),
            ProjectedLogEvent::RequestResolved { .. } => (
                "request_resolved",
                Some("system".to_owned()),
                false,
                false,
                None,
            ),
            ProjectedLogEvent::RunLifecycle { .. } => (
                "run_lifecycle",
                Some("system".to_owned()),
                false,
                false,
                None,
            ),
            ProjectedLogEvent::ChildLifecycle { .. } => (
                "child_lifecycle",
                Some("agent".to_owned()),
                false,
                false,
                None,
            ),
            ProjectedLogEvent::Other { .. } => ("other", None, false, false, None),
        };

    Ok(FfiWireLogLineProjection {
        seq: projected.seq,
        raw_type: projected.raw_type.clone(),
        event_kind: event_kind.to_owned(),
        role,
        is_human,
        clears_assistant_streaming: projected.clears_assistant_streaming,
        suppressed_placeholder,
        mirror_dedup_key,
        projected_json,
    })
}

/// Projected Inbox decision item (`P1-11`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireInboxItem {
    pub id: String,
    pub thread_id: Option<String>,
    pub request_id: Option<String>,
    pub kind: String,
    pub is_live_answerable: bool,
    pub should_open_thread_instead: bool,
    pub supports_accept_always: bool,
    pub allow_custom_answer: bool,
    pub handoff_target_kind: Option<String>,
    pub summary: String,
    #[uniffi(default = false)]
    pub exact: bool,
}

impl From<ProjectedInboxItem> for FfiWireInboxItem {
    fn from(v: ProjectedInboxItem) -> Self {
        Self {
            id: v.id,
            thread_id: v.thread_id,
            request_id: v.request_id,
            kind: v.kind.as_wire().to_owned(),
            is_live_answerable: v.is_live_answerable,
            should_open_thread_instead: v.should_open_thread_instead,
            supports_accept_always: v.supports_accept_always,
            allow_custom_answer: v.allow_custom_answer,
            handoff_target_kind: v.handoff_target_kind,
            summary: v.summary,
            exact: v.exact,
        }
    }
}

/// History pagination state spanning local seqs and pre-fork `inheritedHistory` cursors (`P0-10`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireHistoryPaginationState {
    pub has_more: bool,
    pub has_more_local: bool,
    pub has_more_inherited: bool,
    pub next_local_before_seq: Option<u64>,
    pub next_inherited_cursor_json: Option<String>,
    pub inherited_status: Option<String>,
    /// `"read_local_before"`, `"read_inherited_cursor"`, `"read_inherited_pending"`, or `"exhausted"`.
    pub next_action: String,
}

impl From<HistoryPaginationState> for FfiWireHistoryPaginationState {
    fn from(v: HistoryPaginationState) -> Self {
        let next_action = match v.next_action {
            PaginationNextAction::ReadLocalBefore { .. } => "read_local_before",
            PaginationNextAction::ReadInheritedCursor { .. } => "read_inherited_cursor",
            PaginationNextAction::ReadInheritedPending => "read_inherited_pending",
            PaginationNextAction::Exhausted => "exhausted",
        }
        .to_owned();
        Self {
            has_more: v.has_more,
            has_more_local: v.has_more_local,
            has_more_inherited: v.has_more_inherited,
            next_local_before_seq: v.next_local_before_seq,
            next_inherited_cursor_json: v.next_inherited_cursor_json,
            inherited_status: v.inherited_status,
            next_action,
        }
    }
}

/// Structured contract verification result for mobile test doubles (`P0-26`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireContractValidation {
    pub valid: bool,
    pub error_code: Option<String>,
    pub reason: Option<String>,
    pub required_scopes: Vec<String>,
}

impl From<ContractValidationResult> for FfiWireContractValidation {
    fn from(v: ContractValidationResult) -> Self {
        Self {
            valid: v.valid,
            error_code: v.error_code,
            reason: v.reason,
            required_scopes: v.required_scopes,
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Routing & ID-Space UniFFI Exports
// ---------------------------------------------------------------------------

#[uniffi::export]
pub fn wire_is_valid_host_environment_id(raw: String) -> bool {
    is_valid_host_environment_id(&raw)
}

#[uniffi::export]
pub fn wire_is_valid_pen_node_id(raw: String) -> bool {
    is_valid_pen_node_id(&raw)
}

#[uniffi::export]
pub fn wire_parse_remote_thread_id(thread_id: String) -> Option<FfiWireParsedRemoteThreadId> {
    parse_remote_thread_id(&thread_id).map(Into::into)
}

#[uniffi::export]
pub fn wire_encode_remote_thread_id(
    machine_node_id: String,
    raw_thread_id: String,
) -> Result<String, FfiMobileWireError> {
    encode_remote_thread_id(&machine_node_id, &raw_thread_id).map_err(Into::into)
}

#[uniffi::export]
pub fn wire_resolve_machine_ref(
    target_env_id: String,
    paired_hosts: Vec<FfiWirePairedHost>,
) -> Result<FfiWireMachineRef, FfiMobileWireError> {
    let hosts: Vec<PairedHostRecord> = paired_hosts.into_iter().map(Into::into).collect();
    resolve_wire_machine_ref(&target_env_id, &hosts)
        .map(Into::into)
        .map_err(Into::into)
}

pub fn wire_resolve_thread_target(
    ui_thread_id: String,
    connected_env_id: String,
    paired_hosts: Vec<FfiWirePairedHost>,
) -> Result<FfiWireResolvedThreadTarget, FfiMobileWireError> {
    let hosts: Vec<PairedHostRecord> = paired_hosts.into_iter().map(Into::into).collect();
    resolve_wire_thread_target(&ui_thread_id, &connected_env_id, &hosts)
        .map(Into::into)
        .map_err(Into::into)
}

#[uniffi::export]
pub fn wire_resolve_expected_pool_owner(
    target_env_id: String,
    thread_kind: String,
    bot_id: Option<String>,
    pool_owner: Option<FfiWirePoolOwnerView>,
) -> Result<Option<FfiWireExpectedPoolOwner>, FfiMobileWireError> {
    let view: Option<PoolOwnerView> = pool_owner.map(Into::into);
    resolve_expected_pool_owner_for_bot(
        &target_env_id,
        &thread_kind,
        bot_id.as_deref(),
        view.as_ref(),
    )
    .map(|opt| opt.map(Into::into))
    .map_err(Into::into)
}

#[uniffi::export]
pub fn wire_resolve_pen_http_target(
    target_env_id: String,
    route_path: String,
    paired_hosts: Vec<FfiWirePairedHost>,
    fleet_hub: Option<String>,
) -> Result<FfiWirePenHttpTarget, FfiMobileWireError> {
    let hosts: Vec<PairedHostRecord> = paired_hosts.into_iter().map(Into::into).collect();
    resolve_pen_http_target(&target_env_id, &route_path, &hosts, fleet_hub.as_deref())
        .map(Into::into)
        .map_err(Into::into)
}

#[uniffi::export]
pub fn wire_resolve_pen_relays(
    relays: Vec<String>,
    direct_endpoints: Vec<String>,
    default_relays: Vec<String>,
) -> Vec<String> {
    resolve_pen_relays(&relays, &direct_endpoints, &default_relays)
}

// ---------------------------------------------------------------------------
// 2. Stateless Feed / Board / Request / Pagination UniFFI Exports
// ---------------------------------------------------------------------------

#[uniffi::export]
pub fn wire_is_assistant_markdown_stream(stream_kind: Option<String>) -> bool {
    is_assistant_markdown_stream(stream_kind.as_deref())
}

pub fn wire_is_placeholder_reply(text: String) -> bool {
    is_placeholder_reply(&text)
}

#[uniffi::export]
pub fn wire_extract_inherited_input_role_json(line_json: String) -> Option<String> {
    let (id, role) = extract_inherited_input_role(&line_json)?;
    serde_json::to_string(&serde_json::json!({ "inputId": id, "role": role })).ok()
}

#[uniffi::export]
pub fn wire_classify_log_line(
    line_json: String,
    inherited_input_roles_json: Option<String>,
) -> Result<FfiWireLogLineProjection, FfiMobileWireError> {
    let projected = classify_log_line(&line_json, inherited_input_roles_json.as_deref())?;
    summarize_log_line(&projected)
}

#[uniffi::export]
pub fn wire_project_inbox_item(item_json: String) -> Result<FfiWireInboxItem, FfiMobileWireError> {
    project_inbox_item(&item_json)
        .map(Into::into)
        .map_err(Into::into)
}

#[uniffi::export]
pub fn wire_project_board_read_result_json(json: String) -> Result<String, FfiMobileWireError> {
    let projected = project_board_read_result(&json)?;
    serde_json::to_string(&projected).map_err(|e| FfiMobileWireError::InvalidJson {
        reason: e.to_string(),
    })
}

#[uniffi::export]
pub fn wire_project_board_update_json(json: String) -> Result<String, FfiMobileWireError> {
    let projected = project_board_update(&json)?;
    serde_json::to_string(&projected).map_err(|e| FfiMobileWireError::InvalidJson {
        reason: e.to_string(),
    })
}

#[uniffi::export]
pub fn wire_project_thread_caught_up_json(json: String) -> Result<String, FfiMobileWireError> {
    let projected = project_thread_caught_up(&json)?;
    serde_json::to_string(&projected).map_err(|e| FfiMobileWireError::InvalidJson {
        reason: e.to_string(),
    })
}

#[uniffi::export]
pub fn wire_compute_history_pagination_state(
    oldest_seq: Option<u64>,
    inherited_history_json: Option<String>,
) -> Result<FfiWireHistoryPaginationState, FfiMobileWireError> {
    compute_history_pagination_state(oldest_seq, inherited_history_json.as_deref())
        .map(Into::into)
        .map_err(Into::into)
}

// ---------------------------------------------------------------------------
// 3. Real-Contract Verification Harness UniFFI Exports (Core + goat2_contracts)
// ---------------------------------------------------------------------------

fn validate_against_real_contracts_schema(method: &str, params_json: &str) -> Result<(), String> {
    let base = match serde_json::from_str::<Value>(params_json) {
        Ok(Value::Object(m)) => m,
        Ok(_) => return Err("params_json must be a JSON object".into()),
        Err(e) => return Err(format!("invalid JSON: {e}")),
    };

    // Order candidate outer Host WS envelopes by method class so schema error diagnostics point
    // to actual payload errors instead of misleading envelope-key mismatches (`P2` #11).
    let is_sub_frame = (method.starts_with("subscribe_") && method != "subscribe_board")
        || method == "unsubscribe";
    let is_bare_frame = matches!(method, "pong" | "set_push" | "set_client_presence");
    let envelopes: [&[(&str, &str)]; 4] = if is_sub_frame {
        [
            &[("subId", "sub-verify-1")],
            &[("reqId", "req-verify-1")],
            &[
                ("reqId", "req-verify-1"),
                ("clientRequestId", "cli-verify-1"),
            ],
            &[],
        ]
    } else if is_bare_frame {
        [
            &[],
            &[("reqId", "req-verify-1")],
            &[
                ("reqId", "req-verify-1"),
                ("clientRequestId", "cli-verify-1"),
            ],
            &[("subId", "sub-verify-1")],
        ]
    } else {
        [
            &[
                ("reqId", "req-verify-1"),
                ("clientRequestId", "cli-verify-1"),
            ],
            &[("reqId", "req-verify-1")],
            &[("subId", "sub-verify-1")],
            &[],
        ]
    };

    let mut last_err = String::new();
    for headers in envelopes {
        let mut candidate = base.clone();
        candidate.insert("type".into(), Value::String(method.to_owned()));
        for &(k, v) in headers {
            candidate.insert(k.to_owned(), Value::String(v.to_owned()));
        }
        match serde_json::from_value::<goat2_contracts::ClientFrame>(Value::Object(candidate)) {
            Ok(_) => return Ok(()),
            Err(err) => {
                if last_err.is_empty() {
                    last_err = err.to_string();
                }
            }
        }
    }
    Err(last_err)
}

/// Validate a phone outbound `ClientFrame` against BOTH `goat2-client-core` phone policy rules
/// AND real `goat2_contracts::ClientFrame` closed-schema deserialization (`P0-26`).
#[uniffi::export]
pub fn wire_validate_phone_client_frame(
    method: String,
    params_json: String,
) -> FfiWireContractValidation {
    let policy_check = validate_phone_client_frame(&method, &params_json);
    if !policy_check.valid {
        return policy_check.into();
    }
    if let Err(schema_err) = validate_against_real_contracts_schema(&method, &params_json) {
        return ContractValidationResult::fail(
            "contract_schema_rejected",
            format!("goat2_contracts::ClientFrame rejected '{method}': {schema_err}"),
        )
        .into();
    }
    policy_check.into()
}

/// Validate a phone HTTP `(method, path)` against the mounted `phone_router` route table (`P0-26`).
pub fn wire_validate_phone_http_route(method: String, path: String) -> FfiWireContractValidation {
    validate_phone_http_route(&method, &path).into()
}

/// Validate a `PenHttpMedia` FFI request JSON (`P0-13`, `P0-14`, `P0-26`).
pub fn wire_validate_pen_http_request(request_json: String) -> FfiWireContractValidation {
    validate_pen_http_request(&request_json).into()
}

// ---------------------------------------------------------------------------
// 4. Remote Command Gates & Routed RPC Envelope UniFFI Exports (`R-19A`)
// ---------------------------------------------------------------------------

/// Build the canonical routed Host WS RPC envelope via the `wire_*` namespace (`R-19A`).
#[uniffi::export]
pub fn wire_build_routed_rpc_envelope(
    method: String,
    params_json: String,
    target_node_id: String,
    transport_env_id: String,
    req_id: String,
    client_request_id: Option<String>,
) -> Result<FfiRoutedRpcEnvelope, FfiRoutedRpcError> {
    build_routed_rpc_envelope(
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

/// Build the canonical routed Host WS RPC envelope with optional machine display name and
/// connected-host `host_status` capability gates (`R-19A`).
#[allow(clippy::too_many_arguments)] // -- UniFFI export keeps explicit target/transport/gate parameters
#[uniffi::export]
pub fn wire_build_routed_rpc_envelope_with_gates(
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
    build_routed_rpc_envelope_with_gates(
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

/// Evaluate `remoteCommandCapabilityBlock` (1:1 with TS `remoteCommandGates.ts`) before sending.
#[uniffi::export]
pub fn wire_check_remote_command_gate(
    method: String,
    params_json: String,
    machine: Option<FfiWireMachineRef>,
    gate_flags: FfiRemoteCommandGateFlags,
) -> Result<Option<FfiRemoteCommandBlock>, FfiMobileWireError> {
    let core_machine = machine.map(|m| WireMachineRef {
        node_id: m.node_id,
        name: m.name,
    });
    let core_flags: RemoteCommandGateFlags = gate_flags.into();
    check_remote_command_gate_json(&method, &params_json, core_machine.as_ref(), &core_flags)
        .map(|opt| opt.map(Into::into))
        .map_err(|err| match err {
            RemoteGateCheckError::Routing(routing) => routing.into(),
            RemoteGateCheckError::InvalidJson(reason) => FfiMobileWireError::InvalidJson {
                reason: reason.to_owned(),
            },
        })
}

/// Extract `FfiRemoteCommandGateFlags` from a raw `HostFrame::HostStatus` JSON frame (`R-19A`).
#[uniffi::export]
pub fn wire_parse_remote_gate_flags_json(
    host_status_json: String,
) -> Result<FfiRemoteCommandGateFlags, FfiMobileWireError> {
    RemoteCommandGateFlags::from_host_status_json(&host_status_json)
        .map(Into::into)
        .map_err(|reason| FfiMobileWireError::InvalidJson {
            reason: reason.to_owned(),
        })
}

/// Returns `true` iff `method` is a known `ClientFrame` supporting remote `MachineRef` routing.
#[uniffi::export]
pub fn wire_method_supports_remote_machine(method: String) -> bool {
    method_supports_remote_machine(&method)
}

/// [wire_method_supports_remote_machine] for a host with these flags: rewind, branch switch and checkpoint
/// restore also count once the host advertises `remoteConversationBranching`.
#[uniffi::export]
pub fn wire_method_supports_remote_machine_with_gates(
    method: String,
    flags: FfiRemoteCommandGateFlags,
) -> bool {
    method_supports_remote_machine_with_gates(&method, &flags.into())
}

/// Classify a `ClientFrame` method's remote machine support (`"optional_machine_ref"`,
/// `"required_machine_ref"`, `"machine_scoped_but_refused"`, `"screen_relay_machine"`,
/// `"local_only"`, or `None` for unknown methods).
#[uniffi::export]
pub fn wire_classify_client_frame_machine_support(method: String) -> Option<String> {
    classify_client_frame_machine_support(&method).map(|support| {
        match support {
            ClientFrameMachineSupport::OptionalMachineRef => "optional_machine_ref",
            ClientFrameMachineSupport::RequiredMachineRef => "required_machine_ref",
            ClientFrameMachineSupport::MachineScopedButRefused => "machine_scoped_but_refused",
            ClientFrameMachineSupport::ScreenRelayMachine => "screen_relay_machine",
            ClientFrameMachineSupport::LocalOnly => "local_only",
        }
        .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HUB_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
    const HUB_PEN: &str = "gr2q7gf5lh6pzfdnurnkvputhm";

    #[test]
    fn ffi_routing_exports_enforce_id_space_and_expected_pool_owner() {
        assert!(wire_is_valid_host_environment_id(HUB_UUID.into()));
        assert!(!wire_is_valid_host_environment_id(HUB_PEN.into()));
        assert!(wire_is_valid_pen_node_id(HUB_PEN.into()));
        assert!(!wire_is_valid_pen_node_id(HUB_UUID.into()));

        let hosts = vec![FfiWirePairedHost {
            environment_id: HUB_UUID.into(),
            pen_node_id: Some(HUB_PEN.into()),
            display_name: Some("Hub".into()),
        }];
        let resolved = wire_resolve_machine_ref(HUB_UUID.into(), hosts.clone()).unwrap();
        assert_eq!(resolved.node_id, HUB_UUID);
        assert_eq!(
            wire_resolve_machine_ref(HUB_PEN.into(), hosts.clone()),
            Err(FfiMobileWireError::ConflatedPenNodeId)
        );

        let owner = FfiWirePoolOwnerView {
            v: 1,
            cluster_id: "cluster-1".into(),
            node_id: HUB_UUID.into(),
            generation: 2,
            roster_revision: 9,
            phase: "ready".into(),
            hub_managed: true,
            roster_bot_ids: vec!["goat".into()],
        };
        let expected = wire_resolve_expected_pool_owner(
            HUB_UUID.into(),
            "bot".into(),
            Some("goat".into()),
            Some(owner),
        )
        .unwrap()
        .expect("expected pool owner");
        assert_eq!(expected.node_id, HUB_UUID);
        assert!(expected.wire_json.contains("\"generation\":\"2\""));

        assert!(
            wire_resolve_pen_relays(
                vec![],
                vec!["10.0.0.2:4433".into()],
                vec!["https://relay.goat.si".into()],
            )
            .is_empty()
        );
    }

    #[test]
    fn ffi_validate_phone_client_frame_enforces_real_goat2_contracts_closed_schemas() {
        // Real closed frame `fleet_update_check` with valid `hosts: ["local"]` passes BOTH policy + real serde schema
        let ok = wire_validate_phone_client_frame(
            "fleet_update_check".into(),
            json!({ "hosts": ["local"] }).to_string(),
        );
        assert!(ok.valid, "expected valid: {ok:?}");

        // Real closed frame `update_scheduled_task` with unknown key rejected
        let bad_unknown = wire_validate_phone_client_frame(
            "update_scheduled_task".into(),
            json!({ "scheduledTaskId": "st-1", "projectId": "proj-1" }).to_string(),
        );
        assert!(!bad_unknown.valid);

        // Missing required fields on a real `ClientFrame` caught by real `goat2_contracts::ClientFrame`!
        let missing_required = wire_validate_phone_client_frame(
            "send_input".into(),
            json!({ "threadId": "thr_1" }).to_string(),
        );
        assert!(!missing_required.valid);
        assert_eq!(
            missing_required.error_code.as_deref(),
            Some("contract_schema_rejected")
        );

        // Valid `subscribe_cards` with real cursor shape passes
        let sub_ok = wire_validate_phone_client_frame(
            "subscribe_cards".into(),
            json!({ "after": null }).to_string(),
        );
        assert!(sub_ok.valid, "expected valid subscribe_cards: {sub_ok:?}");
    }

    #[test]
    fn ffi_feed_board_pagination_exports_round_trip() {
        assert!(wire_is_assistant_markdown_stream(Some(
            "assistant_text".into()
        )));
        assert!(!wire_is_assistant_markdown_stream(Some(
            "command_output".into()
        )));
        assert!(wire_is_placeholder_reply("[SILENT]".into()));

        let line = json!({
            "seq": 5,
            "type": "user.notified",
            "runId": "r1",
            "kind": "ack",
            "text": "On it"
        })
        .to_string();
        let projected = wire_classify_log_line(line, None).unwrap();
        assert_eq!(projected.role.as_deref(), Some("assistant"));
        assert!(!projected.is_human);
        assert!(!projected.clears_assistant_streaming);

        let page = wire_compute_history_pagination_state(
            Some(1),
            Some(
                json!({
                    "status": "resolved",
                    "segments": [],
                    "nextCursor": {
                        "v": 1,
                        "threadId": "thr_parent",
                        "epoch": "ep-1",
                        "lineageHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "segment": 0,
                        "through": 10
                    }
                })
                .to_string(),
            ),
        )
        .unwrap();
        assert!(page.has_more);
        assert_eq!(page.next_action, "read_inherited_cursor");
    }
}
