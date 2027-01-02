//! [McpSurface]: a [Host] as the MCP router sees it ([McpHost], in `core::mcp_ops`), and [McpDispatch], the
//! [PeerToolSurface] goat2-host installs so host-core reaches the same surface.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_host_core::core::{Host, PeerToolSurface};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::Peer;
use goat2_host_peer::rpc::{PeerRpcRequest, PeerRpcResponse};
use goat2_host_ports::api::McpHost;
use ref_cast::RefCast;

use crate::mcp::remote_dispatch::handle_peer_rpc_with_access;

/// A [Host] with its MCP effects. Cheap to clone; it derefs to the [Host] it wraps, and
/// [McpSurface::of] views a `&Host` as one without a clone.
#[derive(Clone, RefCast)]
#[repr(transparent)]
pub struct McpSurface(pub Host);

impl McpSurface {
    /// `host` as an [McpSurface].
    pub fn of(host: &Host) -> &Self {
        Self::ref_cast(host)
    }

    /// Starts a generation-fenced sequential tool batch on `thread_id` for this host.
    pub fn start_sequential_tool_batch(
        &self,
        thread_id: &goat2_contracts::ThreadId,
        batch_id: impl Into<String>,
        run_id: Option<goat2_contracts::RunId>,
        calls: Vec<crate::tool_batch::ToolBatchCallSpec>,
    ) -> Result<u64, crate::tool_batch::ToolBatchError> {
        crate::tool_batch::global_registry().start_batch_for_thread(
            self.0.options().host_generation,
            thread_id,
            batch_id,
            run_id,
            calls,
        )
    }

    /// Interrupts `thread_id`'s active sequential tool batch only if `expected_generation` matches.
    pub fn interrupt_sequential_tool_batch(
        &self,
        thread_id: &goat2_contracts::ThreadId,
        expected_generation: u64,
        reason: impl Into<String>,
    ) -> Result<Option<crate::tool_batch::InterruptBatchOutcome>, crate::tool_batch::ToolBatchError>
    {
        crate::tool_batch::global_registry().interrupt_for_thread_if_generation(
            self.0.options().host_generation,
            thread_id,
            expected_generation,
            reason,
        )
    }

    /// Validates and applies a generation-fenced steer on `thread_id`.
    pub fn steer_sequential_tool_batch(
        &self,
        thread_id: &goat2_contracts::ThreadId,
        expected_generation: u64,
        interrupt_active: bool,
        reason: impl Into<String>,
    ) -> Result<crate::tool_batch::SteerBatchOutcome, crate::tool_batch::ToolBatchError> {
        crate::tool_batch::global_registry().steer_for_thread(
            self.0.options().host_generation,
            thread_id,
            expected_generation,
            interrupt_active,
            reason,
        )
    }
}

impl std::ops::Deref for McpSurface {
    type Target = Host;

    fn deref(&self) -> &Host {
        &self.0
    }
}

/// The [PeerToolSurface] of every host: its [McpSurface].
pub struct McpDispatch;

impl PeerToolSurface for McpDispatch {
    fn tools(&self, host: &Host) -> Arc<dyn McpHost> {
        crate::chrome_authorizer::install(host);
        crate::app_page_control::install(host);
        crate::mcp_thread_prompts::install(host);
        Arc::new(McpSurface(host.clone()))
    }

    fn peer_rpc<'a>(
        &self,
        host: &'a Host,
        peer: &'a Peer,
        request: PeerRpcRequest,
        access: Option<&'a Arc<PeerAccess>>,
    ) -> BoxFuture<'a, PeerRpcResponse> {
        Box::pin(handle_peer_rpc_with_access(host, peer, request, access))
    }
}

/// `host.mcp()`: the MCP surface of a [Host], for tests that call [McpHost] methods on a host they built.
#[cfg(any(test, feature = "test-support"))]
pub trait HostMcp {
    fn mcp(&self) -> &McpSurface;
}

#[cfg(any(test, feature = "test-support"))]
impl HostMcp for Host {
    fn mcp(&self) -> &McpSurface {
        McpSurface::of(self)
    }
}
