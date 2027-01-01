//! remote_vault: what [goat2_host_mesh::remote_vault::host] needs from this host. It comes in like the sealed frames
//! ([super::secret_intake]), because who may approve a sending depends on the connection.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use goat2_contracts::{MachineRef, ManagedSecretEntry, RequestOpened, RequestOutcome};
use goat2_host_mesh::phones::may_operate;
use goat2_host_mesh::remote_vault::host::{self, PenIdentity, VaultHost};
use goat2_host_mesh::secret_intake::command::require_request_key;
use goat2_host_peer::{access::PeerAccess, client::PeerRpcClient};
use goat2_host_secrets::vault_commands::run_vault_op;

use super::secret_intake::pending_request;
use super::*;
use crate::api::{SealedSender, SurfaceResult};
use crate::core::secret_ledger::close_secret_request_with;
use crate::mcp::remote_dispatch;

pub(super) async fn from_connection(
    host: &Host,
    sender: SealedSender,
    frame: Command,
) -> CommandReply {
    require_request_key(&frame)?;
    // A temporary web session is read-only, and no other browser is a paired device.
    let by_person = match &sender {
        SealedSender::LocalWindow => true,
        SealedSender::Phone { id, noise_pub } => (host.inner.mesh.phones().get())
            .and_then(|phones| phones.session_grant(id, noise_pub))
            .is_some_and(|(trust, scopes)| may_operate(&trust, &scopes)),
        SealedSender::WebSession | SealedSender::Browser | SealedSender::AccountBrowser => false,
    };
    let own_device = sender.may_pick_saved_item();
    Box::pin(host::from_connection(host, own_device, by_person, frame)).await
}

/// The rule of [crate::secrets::SavedItems] for this machine's items: a thread that may not use personal vaults is
/// offered nothing and gets nothing.
pub(super) fn may_use_vault(host: &Host, thread_id: &ThreadId) -> Result<(), CommandError> {
    if crate::bot::capabilities::effective_thread_capabilities(host, thread_id).personal_vaults {
        return Ok(());
    }
    let message = "This thread cannot access personal vaults";
    Err(command_error(Reason::NotAllowed, message))
}

#[async_trait::async_trait]
impl VaultHost for Host {
    fn data_dir(&self) -> &std::path::Path {
        &self.inner.opts.data_dir
    }
    fn now_ms(&self) -> i64 {
        self.secret_now_ms()
    }
    fn this_machine(&self) -> Option<MachineRef> {
        crate::api::WsHost::this_machine(self)
    }
    fn linked_machines(&self) -> Vec<(String, String, String)> {
        let links = self.inner.mesh.pen_links();
        links.map(|links| links.bound_members()).unwrap_or_default()
    }
    fn identity(&self) -> Option<PenIdentity> {
        self.secret_intake()?.identity()
    }
    fn access(&self) -> Option<Arc<PeerAccess>> {
        self.inner.secrets.memory().peer_access()
    }
    async fn connect(&self, machine: &str) -> Result<PeerRpcClient, SurfaceResult> {
        let dispatch = self.inner.mesh.remote_dispatch();
        remote_dispatch::open_and_handshake_peer_rpc(dispatch, machine).await
    }
    async fn own_entries(&self, origin: String) -> Result<Vec<ManagedSecretEntry>, CommandError> {
        let place = secrets::vault_place(self)?;
        run_vault_op(place, move |vault| vault.items_for_origin(&origin)).await
    }
    fn pending_request(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<RequestOpened, CommandError> {
        may_use_vault(self, thread_id)?;
        pending_request(self, thread_id, request_id)
    }
    fn close_request(&self, thread_id: &ThreadId, request_id: &RequestId, option: String) -> bool {
        let decided = RequestOutcome::Decided;
        let closed = close_secret_request_with(self, thread_id, request_id, decided, Some(option));
        if closed {
            self.notify_secret_request(thread_id);
        }
        closed
    }
    async fn forward(&self, machine: &MachineRef, frame: Command) -> CommandReply {
        Box::pin(remote_dispatch::ui_thread_control(
            self, machine, frame, false, None,
        ))
        .await
    }
}
