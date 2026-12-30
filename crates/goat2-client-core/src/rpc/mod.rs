//! Host WebSocket RPC session, stream subscriptions, and epoch-fenced sockets (`M1-B`).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-core/src/rpc/**` and
//! `crates/goat2-client-ffi/src/rpc_ffi.rs` (+ `rpc_ffi/**`).

pub mod codec;
pub mod envelope;
mod host_ws;
mod ingress;
mod jsonrpc2;
pub mod multiplexer;
pub mod remote_gates;
mod remote_gates_tables;
pub mod subscriptions;
pub mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_envelope;
#[cfg(test)]
mod tests_remote_gates;

pub use codec::{
    DecodedIngressFrame, HOST_WS_GIT_ACTION_PROGRESS_TYPE, HOST_WS_UNSUBSCRIBE_TYPE,
    STREAM_EVENT_METHOD, STREAM_SUBSCRIBE_METHOD, STREAM_UNSUBSCRIBE_METHOD, decode_ingress_frame,
    encode_request_frame, encode_subscribe_frame, encode_unsubscribe_frame,
    expected_host_ws_reply_type, validate_cursor, validate_identifier,
};
pub use envelope::{
    RoutedRpcEnvelope, RoutedRpcError, build_routed_rpc_envelope,
    build_routed_rpc_envelope_with_gates,
};
pub use host_ws::{HostErrorDetails, extract_host_error_details};
pub use multiplexer::RpcMultiplexer;
pub use remote_gates::{
    CLIENT_FRAME_BARE_HEADERS, CLIENT_FRAME_LOCAL_ONLY, CLIENT_FRAME_MACHINE_SCOPED_REFUSED,
    CLIENT_FRAME_OPTIONAL_MACHINE_REF, CLIENT_FRAME_REQUEST_NO_CID_HEADERS,
    CLIENT_FRAME_REQUIRED_MACHINE_REF, CLIENT_FRAME_SCREEN_RELAY_MACHINE,
    CLIENT_FRAME_SUBSCRIPTION_HEADERS, ClientFrameMachineSupport, ClientFrameWireHeaderKind,
    REMOTE_BOT_COMMAND_TYPES, REMOTE_PANEL_COMMAND_TYPES, REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
    REMOTE_PROVIDER_SETUP_COMMAND_TYPES, REMOTE_ROUTINE_COMMAND_TYPES,
    REMOTE_SETTINGS_COMMAND_TYPES, REMOTE_SKILLS_MCP_COMMAND_TYPES, RemoteCommandBlock,
    RemoteCommandGateFlags, RemoteGateCategory, RemoteGateCheckError,
    check_remote_command_gate_json, classify_client_frame_machine_support,
    classify_client_frame_wire_header, is_remote_bot_command, is_remote_branching_command,
    is_remote_panel_command, is_remote_provider_flow_command, is_remote_provider_setup_command,
    is_remote_routine_command, is_remote_settings_command, is_remote_skills_mcp_command,
    method_supports_remote_machine, method_supports_remote_machine_with_gates,
    params_has_thread_id, remote_branching_outdated_error, remote_command_capability_block,
    remote_command_capability_block_for_params, remote_machine_label,
    remote_panel_capability_block, remote_panels_outdated_error,
    remote_provider_flows_outdated_error, remote_settings_capability_block,
    remote_settings_outdated_error, remote_storage_outdated_error,
};
pub use subscriptions::{ActiveSubscription, SubscriptionRegistry};
pub use types::{
    DEFAULT_MAX_ACTIVE_SUBSCRIPTIONS, DEFAULT_MAX_PENDING_PER_ENV, DEFAULT_MAX_PENDING_REQUESTS,
    DEFAULT_RPC_TIMEOUT_MS, JSONRPC_VERSION, MAX_RPC_CURSOR_BYTES, MAX_RPC_FRAME_BYTES,
    MAX_RPC_IDENTIFIER_BYTES, MAX_RPC_TIMEOUT_MS, RpcAttachOutcome, RpcAttachedSocket,
    RpcCloseReport, RpcError, RpcFailedRequest, RpcInboundEvent, RpcOutboundFrame,
    RpcSessionConfig, RpcSessionSnapshot, RpcWireProtocol, StreamTopic, WS_CLOSE_REVOKED,
};
