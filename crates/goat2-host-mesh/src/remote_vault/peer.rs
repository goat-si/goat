//! The calls between two machines about Vault items, on an open peer connection.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ClientFrame, CommandError, CommandValue, RemoteVaultItem, RemoteVaultReply};
use goat2_host_api::{CommandReply, ErrorCode, Reason, SurfaceResult, command_error};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::client::{PeerRpcClient, rpc_round_trip, send_peer_rpc};
use goat2_host_peer::peer::{MESH_CAP_REMOTE_VAULT, MESH_CAP_UI_SECRET_ENVELOPES, PeerCapability};
use goat2_host_peer::rpc::{EnvelopeDevice, PeerRpcBody, VaultPeerCall};
use goat2_pen_proto::identity::PenIdentity;
use serde_json::Value;

use super::accept;
use super::send::{Link, Order, VaultPlace, send_once};
use crate::secret_intake::command::refusal;

/// A machine that is asleep must not hold up the others for long.
const LOCATE_WAIT: Duration = Duration::from_secs(4);

pub fn command_error_of(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        },
        _ => command_error(Reason::Internal, "Invalid peer answer"),
    }
}

/// One Vault call to the machine with this device id, on a connection that proved it is that machine.
pub async fn vault_call(
    client: PeerRpcClient,
    device_id: &str,
    call: VaultPeerCall,
) -> Result<Value, CommandError> {
    if client.peer_device_id != device_id || !client.supports(MESH_CAP_REMOTE_VAULT) {
        return Err(outdated(&client));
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
pub async fn locate(
    connect: impl Future<Output = Result<PeerRpcClient, CommandError>>,
    device_id: &str,
    name: &str,
    canonical_origin: &str,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    let call = VaultPeerCall::Locate {
        canonical_origin: canonical_origin.to_owned(),
    };
    let value = tokio::time::timeout(LOCATE_WAIT, async {
        vault_call(connect.await?, device_id, call).await
    })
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

/// Puts the answers of all machines together. A machine that failed is named, never taken for one that has nothing.
pub async fn collect<F>(asked: impl Iterator<Item = F>) -> RemoteVaultReply
where
    F: Future<Output = (String, Result<Vec<RemoteVaultItem>, CommandError>)>,
{
    let mut reply = RemoteVaultReply {
        items: Vec::new(),
        not_reached: Vec::new(),
    };
    for (name, answer) in futures_util::future::join_all(asked).await {
        match answer {
            Ok(items) => reply.items.extend(items),
            Err(_) => reply.not_reached.push(name),
        }
    }
    reply
}

fn outdated(client: &PeerRpcClient) -> CommandError {
    refusal(
        ErrorCode::FailedPrecondition,
        "remote_outdated",
        &format!("Update GOAT 2 on {}", client.peer_name),
    )
}

/// Whether an item may go over this connection. asker is the device id or Pen node id the sending was approved for.
pub fn check_asker(
    client: &PeerRpcClient,
    asker: &str,
    me: &PenIdentity,
    access: Option<&PeerAccess>,
) -> Result<(), CommandError> {
    if asker != client.peer_device_id && asker != client.peer_node_id {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "identity_changed",
            "The other machine's identity changed, so nothing was sent",
        ));
    }
    if !client.supports(MESH_CAP_UI_SECRET_ENVELOPES) || !client.supports(MESH_CAP_REMOTE_VAULT) {
        return Err(outdated(client));
    }
    // The asker takes a value for a phone's answer unless this identity is the one of the running Pen session.
    let trusted = access.is_some_and(|access| {
        access.self_id() == me.node_id()
            && access.peer_may(&client.peer_node_id, PeerCapability::ControlThreads)
    });
    if !trusted {
        return Err(refusal(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "This machine may not send Vault items to that machine, so nothing was sent",
        ));
    }
    Ok(())
}

/// Sends the item over a connection that [check_asker] accepted, and records it on this machine either way.
pub async fn send_and_record(
    client: PeerRpcClient,
    me: &PenIdentity,
    order: &Order,
    vault: VaultPlace,
    data_dir: &Path,
    approved_by: &'static str,
) -> Result<(), CommandError> {
    let node = client.peer_node_id.clone();
    let sent = send_once(&mut PeerLink(client), me, order, vault).await;
    goat2_host_peer::audit::record_vault_transfer_async(
        data_dir.to_path_buf(),
        &node,
        order.thread_id.as_str(),
        approved_by,
        sent.as_ref().err().map(|failed| failed.cause.as_str()),
    )
    .await;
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
            SurfaceResult::Ok { value, .. } => serde_json::from_value::<CommandReply>(value)
                .unwrap_or_else(|_| {
                    Err(command_error(
                        Reason::UnknownOutcome,
                        "The other machine gave an invalid answer",
                    ))
                }),
            other => Err(command_error_of(other)),
        }
    }
}
