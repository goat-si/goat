//! Bind the peer attachment protocol to the authorized RPC client and the host's upload tasks.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ChatAttachment, ThreadId};
use goat2_host_ports::mcp::remote_attachments as transfer;
pub use transfer::Grant;
pub(crate) use transfer::{
    forward, forward_agent_files, forward_ui_start_attachments, map_ui_start_remote_error,
    prepare_ui_start_command, ui_start_attachments_denied, verify_ui_start_peer_attachments,
};

use super::remote_dispatch::{
    PeerRpcBody, PeerRpcClient, PeerRpcResponse, UiAttachmentMeta, rpc_round_trip,
};
use crate::api::{SurfaceResult, WsHost};
use crate::assets::uploads::AttachmentUploads;
use crate::core::Host;
use crate::ws::peer::Peer;

impl transfer::AttachmentSender for Host {
    type Client = PeerRpcClient;

    fn attachment_timeout(&self) -> Duration {
        self.inner.mesh.remote_dispatch().rpc_timeout()
    }

    async fn close(client: &mut PeerRpcClient) {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    }

    async fn round_trip(
        client: &mut PeerRpcClient,
        body: PeerRpcBody,
        deadline: tokio::time::Instant,
    ) -> Result<PeerRpcResponse, SurfaceResult> {
        rpc_round_trip(client, body, deadline).await
    }
}

/// Only core's authenticated peer handlers can issue or finish live grants.
#[derive(Default)]
pub struct Receiver(transfer::Receiver);

impl Receiver {
    pub(crate) fn issue(&self, grant: Grant) -> Option<String> {
        self.0.issue(grant)
    }

    pub(crate) fn finish(&self, id: &str) {
        self.0.finish(id)
    }

    pub fn grant(&self, peer: &str, id: &str) -> Option<Grant> {
        self.0.grant(peer, id)
    }

    pub fn transfers(&self) -> usize {
        self.0.transfers()
    }

    #[doc(hidden)]
    pub fn set_size_limit_for_tests(&self, bytes: u64) {
        self.0.set_size_limit_for_tests(bytes)
    }

    #[doc(hidden)]
    pub fn age_grants_for_tests(&self, ago: Duration) {
        self.0.age_grants_for_tests(ago)
    }
}

#[derive(Clone)]
struct Owner(Host);

impl transfer::AttachmentOwner for Owner {
    fn receiver(&self) -> &transfer::Receiver {
        &self.0.inner.mesh.remote_dispatch().attachment_receiver().0
    }

    fn uploads(&self) -> &Arc<AttachmentUploads> {
        self.0.inner.files.uploads()
    }

    fn ws_host(&self) -> &dyn WsHost {
        &self.0
    }

    fn track(&self, task: &tokio::task::JoinHandle<()>) {
        self.0.track(task)
    }
}

pub(crate) async fn offer(
    host: &Host,
    peer: &Peer,
    thread_id: Option<ThreadId>,
    source_id: String,
    meta: UiAttachmentMeta,
    sha256: String,
) -> SurfaceResult {
    transfer::offer(
        &Owner(host.clone()),
        peer,
        thread_id,
        source_id,
        meta,
        sha256,
    )
    .await
}

pub(crate) async fn agent_offer(
    host: &Host,
    peer: &Peer,
    grant_id: String,
    index: u32,
    source_id: String,
    meta: UiAttachmentMeta,
    sha256: String,
) -> SurfaceResult {
    transfer::agent_offer(
        &Owner(host.clone()),
        peer,
        grant_id,
        index,
        source_id,
        meta,
        sha256,
    )
    .await
}

pub(crate) async fn agent_chunk(
    host: &Host,
    peer: &Peer,
    grant_id: String,
    attachment_id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    transfer::agent_chunk(
        &Owner(host.clone()),
        peer,
        grant_id,
        attachment_id,
        offset,
        data,
        last,
    )
    .await
}

pub(crate) async fn chunk(
    host: &Host,
    peer: &Peer,
    thread_id: Option<ThreadId>,
    attachment_id: String,
    offset: u64,
    data: String,
    last: bool,
) -> SurfaceResult {
    transfer::chunk(
        &Owner(host.clone()),
        peer,
        thread_id,
        attachment_id,
        offset,
        data,
        last,
    )
    .await
}

pub(crate) fn granted(host: &Host, grant: &Grant, attachments: &[ChatAttachment]) -> bool {
    transfer::granted(&Owner(host.clone()), grant, attachments)
}
