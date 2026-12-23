//! Vault items across machines, over /mesh/rpc: asking the linked machines, answering them, and sending an item once.
//! The rules are in goat2_host_mesh::remote_vault.

use goat2_contracts::{ClientFrame, CommandError, CommandValue, RemoteVaultItem, RemoteVaultReply};
use goat2_host_mesh::remote_vault::{
    WithoutPerson, accept, describe,
    send::{Link, Order, VaultPlace, send_once},
};
use goat2_host_mesh::secret_intake::command::refusal;
use goat2_host_peer::peer::{MESH_CAP_REMOTE_VAULT, MESH_CAP_UI_SECRET_ENVELOPES};
use goat2_host_peer::rpc::{EnvelopeDevice, VaultAskerProtection, VaultPeerCall};

use super::*;

/// A machine that is asleep must not hold up the others for long.
const LOCATE_WAIT: Duration = Duration::from_secs(4);

/// Whether the Vault fence holds for every agent of this machine. No session is fenced yet, so nothing may be sent
/// without a person.
fn vault_fence_enforced() -> bool {
    false
}

fn command_error_of(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        },
        _ => crate::api::command_error(crate::api::Reason::Internal, "Invalid peer answer"),
    }
}

/// One Vault call to the machine with this device id, on a connection that proved it is that machine.
async fn vault_call(
    host: &Host,
    device_id: &str,
    call: VaultPeerCall,
) -> Result<Value, CommandError> {
    let client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id)
        .await
        .map_err(command_error_of)?;
    if client.peer_device_id != device_id || !client.supports(MESH_CAP_REMOTE_VAULT) {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            &format!("Update GOAT 2 on {}", client.peer_name),
        ));
    }
    let (response, _, _) = send_peer_rpc(client, PeerRpcBody::VaultPeer { call })
        .await
        .map_err(command_error_of)?;
    match response.into_surface() {
        SurfaceResult::Ok { value, .. } => Ok(value),
        other => Err(command_error_of(other)),
    }
}

/// The items one machine has for a site.
pub(crate) async fn locate_on(
    host: &Host,
    device_id: &str,
    name: &str,
    canonical_origin: &str,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    let call = VaultPeerCall::Locate {
        canonical_origin: canonical_origin.to_owned(),
    };
    let value = tokio::time::timeout(LOCATE_WAIT, vault_call(host, device_id, call))
        .await
        .map_err(|_| {
            refusal(
                ErrorCode::Unavailable,
                "peer_unreachable",
                &format!("{name} did not answer in time"),
            )
        })??;
    let items: Vec<RemoteVaultItem> = serde_json::from_value(value)
        .map_err(|_| refusal(ErrorCode::Internal, "remote_error", "Invalid Vault answer"))?;
    Ok(accept(items, canonical_origin, device_id, name))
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
        (name, locate_on(host, device, name, canonical_origin).await)
    });
    let mut reply = RemoteVaultReply {
        items: Vec::new(),
        not_reached: Vec::new(),
    };
    for (name, answer) in futures_util::future::join_all(asked).await {
        match answer {
            Ok(items) => reply.items.extend(items),
            Err(_) => reply.not_reached.push(name.clone()),
        }
    }
    reply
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
    vault_call(host, vault_host, call).await.map(|_| ())
}

/// Answers another machine's Vault call.
pub(super) async fn serve(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    call: VaultPeerCall,
) -> SurfaceResult {
    // Checked here too, for callers without the stream gate.
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads))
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
            send_without_person(host, &peer.node_id, order, protection)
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
    let client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), asker)
        .await
        .map_err(command_error_of)?;
    if asker != client.peer_device_id && asker != client.peer_node_id {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "identity_changed",
            "The other machine's identity changed, so nothing was sent",
        ));
    }
    if !client.supports(MESH_CAP_UI_SECRET_ENVELOPES) || !client.supports(MESH_CAP_REMOTE_VAULT) {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            &format!("Update GOAT 2 on {}", client.peer_name),
        ));
    }
    let node = client.peer_node_id.clone();
    // The asker takes a value for a phone's answer unless this identity is the one of the running Pen session.
    let trusted = host
        .inner
        .secrets
        .memory()
        .peer_access()
        .is_some_and(|access| {
            access.self_id() == me.node_id()
                && access.peer_may(&node, goat2_host_peer::peer::PeerCapability::ControlThreads)
        });
    if !trusted {
        return Err(refusal(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "This machine may not send Vault items to that machine, so nothing was sent",
        ));
    }
    let clock = host.clone();
    let vault = VaultPlace {
        secrets_dir: host.inner.opts.data_dir.join("secrets"),
        clock: Arc::new(move || clock.secret_now_ms()),
    };
    let sent = send_once(&mut PeerLink(client), &me, &order, vault).await;
    goat2_host_peer::audit::record_vault_transfer(
        &host.inner.opts.data_dir,
        &node,
        order.thread_id.as_str(),
        approved_by,
        sent.as_ref().err().map(|failed| failed.cause.as_str()),
    );
    sent.map(|_| ()).map_err(|failed| failed.error)
}

struct PeerLink(PeerRpcClient);

#[async_trait]
impl Link for PeerLink {
    fn pen_node_id(&self) -> &str {
        &self.0.peer_node_id
    }

    async fn call(
        &mut self,
        frame: ClientFrame,
        device: Box<EnvelopeDevice>,
    ) -> Result<CommandValue, CommandError> {
        let body = PeerRpcBody::UiThreadControl {
            frame,
            from_phone: false,
            device: Some(device),
        };
        let deadline = self.0.deadline;
        let response = rpc_round_trip(&mut self.0, body, deadline)
            .await
            .map_err(command_error_of)?;
        match response.into_surface() {
            SurfaceResult::Ok { value, .. } => {
                serde_json::from_value::<crate::api::CommandReply>(value).unwrap_or_else(|_| {
                    Err(crate::api::command_error(
                        crate::api::Reason::UnknownOutcome,
                        "The other machine gave an invalid answer",
                    ))
                })
            }
            other => Err(command_error_of(other)),
        }
    }
}
