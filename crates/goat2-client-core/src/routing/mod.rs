//! Canonical mobile routing, ID-space separation, Pool Hub `expectedPoolOwner`,
//! Pen HTTP `?machine=` target resolution, and direct-only safe Pen relay resolution.
//!
//! Shared pure-Rust core consumed by iOS Swift and Android Kotlin via `goat2-client-ffi`
//! (`mobile_wire_ffi.rs`), fixing Blind-Spot Audit #1 findings
//! `P0-01`, `P0-02`, `P0-03`, `P0-04`, `P0-19`, `P1-01`, and `P1-02`.

pub mod id_space;
pub mod pool_and_http;

#[cfg(test)]
mod tests;

pub use id_space::{
    HostEnvironmentId, MAX_HOST_ENV_ID_LEN, MAX_MACHINE_NAME_UTF16, PEN_NODE_ID_LEN,
    PairedHostRecord, ParsedRemoteThreadId, PenNodeId, ResolvedWireThreadTarget, RoutingError,
    WireMachineRef, encode_remote_thread_id, is_canonical_uuid, is_valid_host_environment_id,
    is_valid_machine_wire_id, is_valid_pen_node_id, parse_remote_thread_id,
    resolve_wire_machine_ref, resolve_wire_thread_target,
};
pub use pool_and_http::{
    ExpectedPoolOwnerRef, PenHttpTarget, PoolOwnerView, resolve_expected_pool_owner,
    resolve_expected_pool_owner_for_bot, resolve_pen_http_target, resolve_pen_relays,
    route_supports_machine_proxy,
};
