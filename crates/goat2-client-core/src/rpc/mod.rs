//! Host WebSocket RPC session, stream subscriptions, and epoch-fenced sockets (`M1-B`).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-core/src/rpc/**` and
//! `crates/goat2-client-ffi/src/rpc_ffi.rs` (+ `rpc_ffi/**`).

pub mod codec;
mod host_ws;
mod ingress;
mod jsonrpc2;
pub mod multiplexer;
pub mod subscriptions;
pub mod types;

#[cfg(test)]
mod tests;

pub use codec::{
    DecodedIngressFrame, HOST_WS_GIT_ACTION_PROGRESS_TYPE, HOST_WS_UNSUBSCRIBE_TYPE,
    STREAM_EVENT_METHOD, STREAM_SUBSCRIBE_METHOD, STREAM_UNSUBSCRIBE_METHOD, decode_ingress_frame,
    encode_request_frame, encode_subscribe_frame, encode_unsubscribe_frame,
    expected_host_ws_reply_type, validate_cursor, validate_identifier,
};
pub use host_ws::{HostErrorDetails, extract_host_error_details};
pub use multiplexer::RpcMultiplexer;
pub use subscriptions::{ActiveSubscription, SubscriptionRegistry};
pub use types::{
    DEFAULT_MAX_ACTIVE_SUBSCRIPTIONS, DEFAULT_MAX_PENDING_PER_ENV, DEFAULT_MAX_PENDING_REQUESTS,
    DEFAULT_RPC_TIMEOUT_MS, JSONRPC_VERSION, MAX_RPC_CURSOR_BYTES, MAX_RPC_FRAME_BYTES,
    MAX_RPC_IDENTIFIER_BYTES, MAX_RPC_TIMEOUT_MS, RpcAttachOutcome, RpcAttachedSocket,
    RpcCloseReport, RpcError, RpcFailedRequest, RpcInboundEvent, RpcOutboundFrame,
    RpcSessionConfig, RpcSessionSnapshot, RpcWireProtocol, StreamTopic, WS_CLOSE_REVOKED,
};
