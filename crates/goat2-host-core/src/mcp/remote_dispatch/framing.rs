//! The production Pen 2 peer dialer, untrusted remote text framing and keyed origin report receipts.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Peer RPC wire protocol and dialer abstraction

// The /mesh/rpc wire types and the PeerDialer transport abstraction live in goat2-host-peer
// (PART_HOT Wave 0b); the goat2-host-ports glob above re-exports them at this path (McpHost names them).

/// Production Pen 2 dialer backed by the host's live [`PenLinks`] mesh snapshot.
pub struct PenPeerDialer {
    pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>,
}

impl PenPeerDialer {
    pub fn new(pen_links: Arc<Mutex<Option<Arc<PenLinks>>>>) -> Self {
        Self { pen_links }
    }

    fn links(&self) -> Option<Arc<PenLinks>> {
        self.pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[async_trait]
impl PeerDialer for PenPeerDialer {
    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        self.links()?
            .bound_members()
            .into_iter()
            .find_map(|(node, device, name)| (node == node_id).then_some((device, name)))
    }
    fn bound_peers(&self) -> Vec<String> {
        self.links()
            .map(|links| {
                links
                    .bound_members()
                    .into_iter()
                    .map(|(node, _, _)| node)
                    .collect()
            })
            .unwrap_or_default()
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        self.links()
            .is_some_and(|links| links.is_authorized_bound_peer(node_id))
    }
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.links()?.resolve_bound_device(device_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.open_rpc_stream_with_path(host)
            .await
            .map(|(opened, _)| opened)
    }
    async fn open_rpc_stream_with_path(
        &self,
        host: &str,
    ) -> Result<(OpenedPeerStream, Option<goat2_mesh::pen::PathWatch>), RemoteDialError> {
        let links = self
            .links()
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.to_owned()))?;
        links.open_peer_stream(host).await
    }
    async fn open_rpc_stream_direct(
        &self,
        host: &str,
    ) -> Option<(OpenedPeerStream, goat2_mesh::pen::PathWatch)> {
        self.links()?.open_peer_stream_direct(host).await
    }
    fn direct_path_hint(&self, host: &str) -> Option<tokio::sync::watch::Receiver<DirectPathHint>> {
        self.links()?.peer_direct_path_hint(host)
    }
}

// ------------------------------------------------------------------ Untrusted remote report framing

pub use goat2_host_peer::framing::{frame_literal, quote_remote_text};

/// Frame one remote report inside `<remote_reports>...</remote_reports>` as untrusted quoted data
/// that grants no authority. Lifted from GOAT v1 `apps/server/src/remoteReports/reportFrame.ts`.
pub fn frame_remote_report_block(
    host: &str,
    correlation_id: &str,
    remote_thread_id: &str,
    sequence: Option<u64>,
    status: OriginReportStatus,
    summary: &str,
    source: OriginReportSource,
) -> String {
    goat2_host_peer::framing::frame_remote_report_with_notice(
        host,
        correlation_id,
        remote_thread_id,
        sequence,
        status.as_str(),
        summary,
        matches!(source, OriginReportSource::Runtime),
        REMOTE_DATA_NOTICE,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginReportReceipt {
    pub status: OriginReportStatus,
    pub summary: String,
    pub sequence: u64,
    pub correlation_id: String,
    pub delivery: String,
    /// The attachment paths the report was first sent with (lane AT): a keyed retry with others
    /// is a mismatch, and the first answer is given again without reading the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
    /// Reserved before the report was delivered, not yet answered (lane AT PR 3 review r1): a
    /// retry with the same report finishes it under the same sequence, any other is a mismatch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// The answer a keyed `origin.report` already has: a mismatch when the status, summary or
/// attachment paths differ, else its first receipt again; `None` for a reservation of the same
/// report (the retry finishes it).
pub(super) fn report_replay(
    receipt: &OriginReportReceipt,
    status: OriginReportStatus,
    summary: &str,
    paths: &Option<Vec<String>>,
) -> Option<SurfaceResult> {
    if receipt.status != status || receipt.summary != summary || &receipt.attachments != paths {
        return Some(SurfaceResult::err(
            ErrorCode::Conflict,
            "idempotency_mismatch",
            "clientRequestId already used with a different origin report",
            false,
        ));
    }
    if receipt.pending {
        return None;
    }
    Some(SurfaceResult::ok(json!({
        "recorded": true,
        "delivered": true,
        "deduplicated": true,
        "delivery": receipt.delivery,
        "correlationId": receipt.correlation_id,
        "sequence": receipt.sequence,
        "status": receipt.status,
    })))
}

/// The id a launched card's `launched_by.environment_id` names its launching machine by: the device id this host has
/// bound to that peer's Pen-authenticated node (trust on first use, the `pen_links` bindings), which is the id every
/// client holds the launcher's cards by (`MachineRef.node_id`), so a third machine viewing a launch between two others
/// finds the launcher. None without a binding (the caller keeps the Pen node id). Only lineage display reads it:
/// routing and authorization use `RemoteOriginBinding::origin_peer_node_id`, and launch identity checks the Pen node.
/// Also overlaid on stored cards when they are served (`Inner::with_fence`), for launches recorded before.
pub(crate) fn bound_origin_environment_id(
    pen_links: &Mutex<Option<Arc<PenLinks>>>,
    peer_node_id: &str,
) -> Option<ProjectText> {
    let links = pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()?;
    let device = links.bound_device_for_node(peer_node_id)?;
    ProjectText::parse(&device).ok()
}
