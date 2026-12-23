//! Vault items across machines, over /mesh/rpc: asking the linked machines, answering them, and sending an item once.
//! The rules are in goat2_host_mesh::remote_vault.

use goat2_contracts::{CommandError, RemoteVaultItem, RemoteVaultReply};
use goat2_host_mesh::remote_vault::{
    WithoutPerson, describe,
    peer::{self, command_error_of},
    send::{Order, VaultPlace},
};
use goat2_host_mesh::secret_intake::command::refusal;
use goat2_host_peer::rpc::{VaultAskerProtection, VaultPeerCall};

use super::*;

/// Whether the Vault fence holds for every agent of this machine. No session is fenced yet, so nothing may be sent
/// without a person.
fn vault_fence_enforced() -> bool {
    false
}

async fn connect(host: &Host, machine: &str) -> Result<PeerRpcClient, CommandError> {
    open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), machine)
        .await
        .map_err(command_error_of)
}

/// The items one machine has for a site.
pub(crate) async fn locate_on(
    host: &Host,
    device_id: &str,
    name: &str,
    canonical_origin: &str,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    peer::locate(connect(host, device_id), device_id, name, canonical_origin).await
}

/// Asks every linked machine at once. Nothing is kept, so an item that was removed is not named again.
pub async fn locate_remote_vault_items(host: &Host, canonical_origin: &str) -> RemoteVaultReply {
    let machines = host
        .inner
        .mesh
        .pen_links()
        .map(|links| links.bound_members())
        .unwrap_or_default();
    let asked = machines.iter().map(|(_, device, name)| async move {
        (
            name.clone(),
            locate_on(host, device, name, canonical_origin).await,
        )
    });
    peer::collect(asked).await
}

/// Asks the machine that has the item to send it, without a person there.
pub(crate) async fn ask_to_send(
    host: &Host,
    vault_host: &str,
    order: Order,
) -> Result<(), CommandError> {
    let protection = VaultAskerProtection {
        fence_enforced: vault_fence_enforced(),
        pen_lock_enabled: goat2_host_mesh::secret_route::pen_locked(&host.inner.opts.data_dir)
            .await,
    };
    let call = VaultPeerCall::TransferOnce {
        thread_id: order.thread_id,
        request_id: order.request_id,
        item_id: order.item_id,
        canonical_origin: order.canonical_origin,
        protection,
    };
    peer::vault_call(connect(host, vault_host).await?, vault_host, call)
        .await
        .map(|_| ())
}

/// Answers another machine's Vault call.
pub(super) async fn serve(
    host: &Host,
    from: &Peer,
    access: Option<&Arc<PeerAccess>>,
    call: VaultPeerCall,
) -> SurfaceResult {
    // Checked here too, for callers without the stream gate.
    if !access.is_some_and(|a| a.peer_may(&from.node_id, PeerCapability::ControlThreads))
        || !call.is_well_formed()
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "This machine may not ask about the Vault here",
            false,
        );
    }
    let served = match call {
        VaultPeerCall::Locate { canonical_origin } => own_items(host, canonical_origin)
            .await
            .map(|items| json!(items)),
        VaultPeerCall::TransferOnce {
            thread_id,
            request_id,
            item_id,
            canonical_origin,
            protection,
        } => {
            let order = Order {
                thread_id,
                request_id,
                item_id,
                canonical_origin,
            };
            send_without_person(host, &from.node_id, order, protection)
                .await
                .map(|()| json!({}))
        }
    };
    match served {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceResult::err(error.code, error.reason, error.message, false),
    }
}

async fn own_items(
    host: &Host,
    canonical_origin: String,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    let me = crate::api::WsHost::this_machine(host);
    let (id, name) = me.map_or_else(Default::default, |me| (me.node_id, me.name));
    crate::core::commands::vault_items_for_origin(host, canonical_origin.clone())
        .await
        .map(|entries| describe(entries, &canonical_origin, &id, &name))
}

async fn send_without_person(
    host: &Host,
    asker: &str,
    order: Order,
    protection: VaultAskerProtection,
) -> Result<(), CommandError> {
    let item_allows = own_items(host, order.canonical_origin.clone())
        .await?
        .iter()
        .any(|item| item.item_id == order.item_id && item.allow_cross_machine_auto_transfer);
    let facts = WithoutPerson {
        fence_here: vault_fence_enforced(),
        pen_lock_here: goat2_host_mesh::secret_route::pen_locked(&host.inner.opts.data_dir).await,
        asker: protection,
        item_allows,
        // [send_once] accepts only a request that is filled into a page of one site.
        fill_only: true,
    };
    if !facts.allowed() {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "approve_on_vault_host",
            "A person must approve this on the machine that has the Vault item",
        ));
    }
    send_vault_item(host, asker, order, "without_person").await
}

/// Sends an item of this machine once to a pending request on another one. The caller has checked that it may.
/// asker is the device id or Pen node id of that machine.
pub(crate) async fn send_vault_item(
    host: &Host,
    asker: &str,
    order: Order,
    approved_by: &'static str,
) -> Result<(), CommandError> {
    let me = host
        .secret_intake()
        .and_then(|intake| intake.identity())
        .ok_or_else(|| {
            refusal(
                ErrorCode::Unavailable,
                "not_available",
                "This machine has no Pen identity",
            )
        })?;
    let client = connect(host, asker).await?;
    let clock = host.clone();
    let vault = VaultPlace {
        secrets_dir: host.inner.opts.data_dir.join("secrets"),
        clock: Arc::new(move || clock.secret_now_ms()),
    };
    let access = host.inner.secrets.memory().peer_access();
    peer::check_asker(&client, asker, &me, access.as_deref())?;
    peer::send_and_record(
        client,
        &me,
        &order,
        vault,
        &host.inner.opts.data_dir,
        approved_by,
    )
    .await
}
