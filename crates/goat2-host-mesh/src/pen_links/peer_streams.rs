//! Opening a peer stream to a resolved member for the host's Pen dialer: with the path its session won, or over a
//! direct LAN or Tailscale path only, and the member's direct-path hint (P15-9: a relayed remote thread view moves onto
//! the direct path its card link already runs on).

use super::*;
use goat2_host_peer::rpc::{DirectPathHint, OpenedPeerStream, RemoteDialError};

impl PenLinks {
    /// A stream to `host` (a Pen node id, a bound device id or a member name, as [PenLinks::resolve_peer]) with the
    /// path its session won when the transport can tell.
    pub async fn open_peer_stream(
        self: &Arc<Self>,
        host: &str,
    ) -> Result<(OpenedPeerStream, Option<PathWatch>), RemoteDialError> {
        let resolved = self
            .resolve_peer(host)
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.to_owned()))?;
        let (stream, path) = resolved
            .transport
            .open_with_path(resolved.target.clone())
            .await
            .map_err(|_| {
                RemoteDialError::Unreachable(format!(
                    "Could not reach peer '{}' over Pen 2",
                    resolved.peer_name
                ))
            })?;
        Ok((opened(resolved, stream), path))
    }

    /// The same over a direct path only (Pen `service.dial.direct`): None when no direct path answers; never a
    /// relayed stream.
    pub async fn open_peer_stream_direct(
        self: &Arc<Self>,
        host: &str,
    ) -> Option<(OpenedPeerStream, PathWatch)> {
        let resolved = self.resolve_peer(host)?;
        let (stream, path) = resolved
            .transport
            .open_direct(resolved.target.clone())
            .await?;
        Some((opened(resolved, stream), path))
    }

    /// The direct-path hint of `host`'s card link.
    pub fn peer_direct_path_hint(
        self: &Arc<Self>,
        host: &str,
    ) -> Option<watch::Receiver<DirectPathHint>> {
        let node = self.resolve_peer(host)?.target.node_id;
        Some(self.direct_path_hint(&node))
    }
}

fn opened(resolved: ResolvedPenPeer, stream: PeerIo) -> OpenedPeerStream {
    OpenedPeerStream {
        stream,
        peer_node_id: resolved.target.node_id,
        peer_name: resolved.peer_name,
        expect_device: resolved.expect_device,
    }
}
