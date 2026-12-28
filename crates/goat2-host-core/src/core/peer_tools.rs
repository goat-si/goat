//! The MCP tool surface of this host, for host-core code that runs one of this host's tools itself: a
//! peer's thread read or task start on this machine (remote dispatch) and the Remote MCP tunnel. The
//! MCP effects (`impl McpHost`) live above host-core in goat2-host-mcp-dispatch, and the facade installs
//! that crate's surface through [HostOptions::peer_tools] when it opens the host.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_host_peer::rpc::{PeerRpcRequest, PeerRpcResponse};

use super::{Host, HostOptions};
use crate::api::{ErrorCode, McpHost, RemoteMcpHttpError, SurfaceResult};
use crate::ws::peer::{Peer, PeerAccess};

/// Builds this host's MCP tool surface. One method: everything a caller here needs is an [McpHost]
/// method, the same one the MCP router calls.
pub trait PeerToolSurface: Send + Sync + 'static {
    /// The [McpHost] of `host`, the object the MCP router serves.
    fn tools(&self, host: &Host) -> Arc<dyn McpHost>;

    /// Answers one RPC request of the Pen-authenticated `peer` on `host` (the owner side of remote dispatch).
    /// Without `access` every request that needs a peer role is refused.
    fn peer_rpc<'a>(
        &self,
        host: &'a Host,
        peer: &'a Peer,
        request: PeerRpcRequest,
        access: Option<&'a Arc<PeerAccess>>,
    ) -> BoxFuture<'a, PeerRpcResponse>;
}

/// Why a call that needs the MCP tool surface is refused on a host opened without one.
const NO_TOOL_SURFACE: &str =
    "This host was opened without its MCP tool surface (goat2-host installs it).";

impl Host {
    /// This host's MCP tool surface, or the refusal a call gets when [HostOptions::peer_tools] is empty.
    #[allow(clippy::result_large_err)] // reason: the refusal is the SurfaceResult every caller returns as is
    pub fn mcp_tools(&self) -> Result<Arc<dyn McpHost>, SurfaceResult> {
        match &self.inner.opts.peer_tools {
            Some(surface) => Ok(surface.tools(self)),
            None => Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "unavailable",
                NO_TOOL_SURFACE,
                false,
            )),
        }
    }

    /// [Self::mcp_tools] for the Remote MCP settings route.
    pub(crate) fn mcp_tools_http(&self) -> Result<Arc<dyn McpHost>, RemoteMcpHttpError> {
        self.mcp_tools()
            .map_err(|_| RemoteMcpHttpError::new(503, "unavailable", NO_TOOL_SURFACE))
    }
}

impl Host {
    /// [PeerToolSurface::peer_rpc] on this host, or the refusal of a host opened without the surface.
    pub(crate) async fn answer_peer_rpc(
        &self,
        peer: &Peer,
        request: PeerRpcRequest,
        access: Option<&Arc<PeerAccess>>,
    ) -> PeerRpcResponse {
        match &self.inner.opts.peer_tools {
            Some(surface) => surface.peer_rpc(self, peer, request, access).await,
            None => PeerRpcResponse::err(
                request.req_id,
                ErrorCode::Unavailable,
                "unavailable",
                NO_TOOL_SURFACE,
                false,
            ),
        }
    }
}

impl HostOptions {
    /// Installs the MCP tool surface (the facade does this before it opens the host).
    pub fn with_peer_tools(mut self, surface: Arc<dyn PeerToolSurface>) -> Self {
        self.peer_tools = Some(surface);
        self
    }
}
