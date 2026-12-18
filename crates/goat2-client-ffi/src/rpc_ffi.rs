//! UniFFI megazord seam for `M1-B` (`HostRpcClientHandle` & stream subscriptions).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/rpc_ffi.rs`.
//! Re-exported at the crate root via `pub use rpc_ffi::*;` in `lib.rs`.

pub use goat2_client_core::rpc::{DEFAULT_RPC_TIMEOUT_MS, RpcError, WS_CLOSE_REVOKED};
