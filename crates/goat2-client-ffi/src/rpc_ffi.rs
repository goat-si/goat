//! UniFFI megazord seam for `M1-B` (`HostRpcClientHandle` & stream subscriptions).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/rpc_ffi.rs` and
//! `crates/goat2-client-ffi/src/rpc_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI calls (no async futures).
//! - Panic-contained via `catch_unwind` + lock poison detection -> [`FfiRpcError::Poisoned`].
//! - Zero `unwrap()` / `expect()` in production paths.
//! - Redacted fixed-reason error mapping so untrusted frame text never leaks into logs.

mod types;

#[cfg(test)]
mod tests;

pub use goat2_client_core::rpc::{DEFAULT_RPC_TIMEOUT_MS, RpcError, WS_CLOSE_REVOKED};
pub use types::{
    FfiRpcAttachedSocket, FfiRpcCloseReport, FfiRpcError, FfiRpcErrorPayload, FfiRpcFailedRequest,
    FfiRpcInboundEvent, FfiRpcOutboundFrame, FfiRpcRequestSpec, FfiRpcResponseEnvelope,
    FfiRpcSessionConfig, FfiRpcSessionSnapshot, FfiStreamTopic,
};

use goat2_client_core::rpc::{RpcMultiplexer, RpcSessionConfig};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

/// Default Host WS JSON-RPC multiplexer configuration exported to Swift and Kotlin.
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
        let mut guard = self.inner.lock().map_err(|_| FfiRpcError::Poisoned)?;
        std::panic::catch_unwind(AssertUnwindSafe(|| op(&mut guard))).unwrap_or(Err(
            FfiRpcError::Internal {
                reason: "unexpected RPC operation panic".into(),
            },
        ))
    }
}

#[uniffi::export]
impl HostRpcClientHandle {
    /// Construct a handle with default bounds (`8 MiB` frame cap, `30s` timeout, `256` pending, `512` subs).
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

    /// Attach `socket_id` as the sole active socket for `environment_id`.
    pub fn attach_socket(
        &self,
        environment_id: String,
        socket_id: String,
    ) -> Result<Option<FfiRpcCloseReport>, FfiRpcError> {
        self.with_mux(|mux| {
            mux.attach_socket(&environment_id, &socket_id)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    /// Clear a `4401` revocation latch after explicit re-authentication or re-pairing.
    pub fn clear_revocation(&self, environment_id: String) -> Result<bool, FfiRpcError> {
        self.with_mux(|mux| mux.clear_revocation(&environment_id).map_err(Into::into))
    }

    /// Allocate a monotonic request ID, register its deadline at `now_ms`, and encode the frame.
    pub fn begin_request(
        &self,
        spec: FfiRpcRequestSpec,
        socket_id: String,
        now_ms: u64,
    ) -> Result<FfiRpcOutboundFrame, FfiRpcError> {
        let core_spec = spec.into();
        self.with_mux(|mux| {
            mux.begin_request(&core_spec, &socket_id, now_ms)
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

    /// Register a stream subscription on the active socket and encode its subscribe frame.
    pub fn subscribe(
        &self,
        scope_id: String,
        socket_id: String,
        topic: FfiStreamTopic,
    ) -> Result<FfiRpcOutboundFrame, FfiRpcError> {
        let core_topic = topic.into();
        self.with_mux(|mux| {
            mux.subscribe(&scope_id, &socket_id, core_topic)
                .map(Into::into)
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

    /// Validate, fence, and route one raw inbound host WebSocket JSON frame.
    pub fn handle_ingress_frame(
        &self,
        environment_id: String,
        socket_id: String,
        raw_json: String,
    ) -> Result<FfiRpcInboundEvent, FfiRpcError> {
        self.with_mux(|mux| {
            mux.handle_ingress_frame(&environment_id, &socket_id, &raw_json)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Handle socket close or teardown; close code `4401` latches revocation.
    pub fn on_socket_closed(
        &self,
        environment_id: String,
        socket_id: String,
        close_code: Option<u16>,
    ) -> Result<FfiRpcCloseReport, FfiRpcError> {
        self.with_mux(|mux| {
            mux.on_socket_closed(&environment_id, &socket_id, close_code)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Snapshot attached sockets, pending counts, and revoked environments.
    pub fn snapshot(&self) -> Result<FfiRpcSessionSnapshot, FfiRpcError> {
        self.with_mux(|mux| Ok(mux.snapshot().into()))
    }
}
