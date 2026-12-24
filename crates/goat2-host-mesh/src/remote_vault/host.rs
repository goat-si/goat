//! What a machine does about Vault items of other machines: asking them, answering them, and acting on a person's choice.
//!
//! Who may approve a sending depends on the connection, so the caller says whether a person at this machine asked.
//! Nothing here enters the dedupe cache or a log, and no item name reaches the thread.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, CommandError, CommandValue, MachineRef, ManagedSecretEntry, RemoteVaultAction,
    RemoteVaultItem, RemoteVaultReply, RequestId, RequestOpened, SecretRequestKind, ThreadId,
};
use goat2_host_api::{CommandReply, ErrorCode, Reason, SurfaceResult, command_error};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::client::PeerRpcClient;
use goat2_host_peer::peer::PeerCapability;
use goat2_host_peer::rpc::{VaultAskerProtection, VaultPeerCall};
pub use goat2_pen_proto::identity::PenIdentity;
use serde_json::json;

use super::peer::{self, command_error_of};
use super::send::{Order, VaultPlace};
use super::{WithoutPerson, describe};
use crate::secret_intake::command::{receipt_reply, refusal};

/// What this module needs from the host it runs in.
#[async_trait]
pub trait VaultHost: Clone + Send + Sync + 'static {
    fn data_dir(&self) -> &Path;
    fn now_ms(&self) -> i64;
    fn this_machine(&self) -> Option<MachineRef>;
    /// Pen node id, device id and name of every linked machine.
    fn linked_machines(&self) -> Vec<(String, String, String)>;
    fn identity(&self) -> Option<PenIdentity>;
    fn access(&self) -> Option<Arc<PeerAccess>>;
    async fn connect(&self, machine: &str) -> Result<PeerRpcClient, SurfaceResult>;
    /// The items of this machine's own Vault for a site.
    async fn own_entries(&self, origin: String) -> Result<Vec<ManagedSecretEntry>, CommandError>;
    fn pending_request(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<RequestOpened, CommandError>;
    /// Closes an open request with this option and says whether it was open.
    fn close_request(&self, thread_id: &ThreadId, request_id: &RequestId, option: String) -> bool;
    /// Runs the frame on the machine whose thread asked.
    async fn forward(&self, machine: &MachineRef, frame: ClientFrame) -> CommandReply;
}

const RUN_THERE: &str = "run_there:";

/// The machine a person chose to run the step on, from the option in the log.
pub fn run_there_machine(option_id: Option<&str>) -> Option<&str> {
    option_id?.strip_prefix(RUN_THERE)
}

/// Whether the Vault fence holds for every agent of this machine. No session is fenced yet, so nothing may be sent
/// without a person.
fn vault_fence_enforced() -> bool {
    false
}

fn is_other(host: &impl VaultHost, machine: &MachineRef) -> bool {
    host.this_machine()
        .is_none_or(|me| me.node_id != machine.node_id)
}

/// A remote_vault frame from a connection of this machine. own_device: the window of this computer or a phone paired with
/// it, as for saved items of this machine. by_person: such a device that may also operate this machine.
pub async fn from_connection<H: VaultHost>(
    host: &H,
    own_device: bool,
    by_person: bool,
    frame: ClientFrame,
) -> CommandReply {
    let ClientFrame::RemoteVault {
        thread_id,
        machine,
        request_id,
        action,
        ..
    } = &frame
    else {
        return Err(invalid());
    };
    let asker = machine.clone().filter(|machine| is_other(host, machine));
    if let RemoteVaultAction::TransferOnce {
        vault_host,
        item_id,
        canonical_origin,
    } = action
        && !is_other(host, vault_host)
    {
        // The item is here. This is the one place where a tap counts as a person's approval.
        let asker = asker.ok_or_else(invalid)?.node_id;
        if !by_person {
            return Err(refusal(
                ErrorCode::PermissionDenied,
                "approve_on_vault_host",
                "Approve this in the GOAT window of the machine that has the item, or on a phone paired with it",
            ));
        }
        let order = Order {
            thread_id: thread_id.clone(),
            request_id: request_id.clone(),
            item_id: item_id.clone(),
            canonical_origin: canonical_origin.clone(),
        };
        let (host, request_id) = (host.clone(), request_id.clone());
        // On its own task: a connection that closes must not stop it between the two calls.
        return tokio::spawn(async move { send_item(&host, &asker, order, "person").await })
            .await
            .unwrap_or_else(|_| {
                Err(command_error(
                    Reason::UnknownOutcome,
                    "The item may have been sent; check the request before trying again",
                ))
            })
            .map(|()| receipt_reply(request_id));
    }
    if !own_device {
        return Err(refusal(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only the GOAT window of this computer or a phone paired with it can use items of other machines",
        ));
    }
    match asker {
        Some(machine) => host.forward(&machine, frame).await,
        None => on_asking_machine(host, frame).await,
    }
}

/// Runs on the machine whose thread asked, for its own window or for another machine's.
pub async fn on_asking_machine<H: VaultHost>(host: &H, frame: ClientFrame) -> CommandReply {
    let ClientFrame::RemoteVault {
        thread_id,
        request_id,
        action,
        ..
    } = frame
    else {
        return Err(invalid());
    };
    let opened = host.pending_request(&thread_id, &request_id)?;
    let Some(site) = site_with_vault_items(&opened) else {
        return match action {
            RemoteVaultAction::Locate {} => Ok(located(RemoteVaultReply {
                items: Vec::new(),
                not_reached: Vec::new(),
            })),
            _ => Err(invalid()),
        };
    };
    match action {
        RemoteVaultAction::Locate {} => Ok(located(locate_everywhere(host, &site).await)),
        RemoteVaultAction::RunThere {
            vault_host,
            item_id,
        } => {
            let items = locate_on(host, &vault_host.node_id, &vault_host.name, &site).await?;
            if !items.iter().any(|item| item.item_id == item_id) {
                return Err(refusal(
                    ErrorCode::NotFound,
                    "vault_item_changed",
                    "That machine no longer has this Vault item",
                ));
            }
            let option = format!("{RUN_THERE}{}", vault_host.node_id);
            if !host.close_request(&thread_id, &request_id, option) {
                return Err(refusal(
                    ErrorCode::Conflict,
                    "already_answered",
                    "This secret request is already closed",
                ));
            }
            Ok(CommandValue::default())
        }
        RemoteVaultAction::TransferOnce {
            vault_host,
            item_id,
            canonical_origin,
        } => {
            // An item of this machine needs no sending, and a site that is not the request's own is refused.
            if !is_other(host, &vault_host) || canonical_origin != site {
                return Err(invalid());
            }
            let call = VaultPeerCall::TransferOnce {
                thread_id,
                request_id: request_id.clone(),
                item_id,
                canonical_origin,
                protection: VaultAskerProtection {
                    fence_enforced: vault_fence_enforced(),
                    pen_lock_enabled: crate::secret_route::pen_locked(host.data_dir()).await,
                },
            };
            let client = connect(host, &vault_host.node_id).await?;
            peer::vault_call(client, &vault_host.node_id, call).await?;
            Ok(receipt_reply(request_id))
        }
    }
}

/// The site of a request that a Vault item can help with. A code or a card is never one, and neither is a value that
/// goes to a file.
fn site_with_vault_items(opened: &RequestOpened) -> Option<String> {
    let secret = opened.secret.as_ref()?;
    let fits = matches!(
        secret.kind,
        SecretRequestKind::Secret | SecretRequestKind::Login
    );
    (fits && secret.delivery.is_none())
        .then(|| secret.site_origin.clone())
        .flatten()
}

async fn connect(host: &impl VaultHost, machine: &str) -> Result<PeerRpcClient, CommandError> {
    host.connect(machine).await.map_err(command_error_of)
}

/// The items one machine has for a site.
async fn locate_on(
    host: &impl VaultHost,
    device_id: &str,
    name: &str,
    canonical_origin: &str,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    peer::locate(connect(host, device_id), device_id, name, canonical_origin).await
}

/// Asks every linked machine at once. Nothing is kept, so an item that was removed is not named again.
pub async fn locate_everywhere(host: &impl VaultHost, canonical_origin: &str) -> RemoteVaultReply {
    let machines = host.linked_machines();
    let asked = machines.iter().map(|(_, device, name)| async move {
        (
            name.clone(),
            locate_on(host, device, name, canonical_origin).await,
        )
    });
    peer::collect(asked).await
}

/// Answers a Vault call of the machine with this Pen node id.
pub async fn serve(
    host: &impl VaultHost,
    from: &str,
    access: Option<&PeerAccess>,
    call: VaultPeerCall,
) -> SurfaceResult {
    // Checked here too, for callers without the stream gate.
    if !access.is_some_and(|a| a.peer_may(from, PeerCapability::ControlThreads))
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
            send_without_person(host, from, order, protection)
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
    host: &impl VaultHost,
    canonical_origin: String,
) -> Result<Vec<RemoteVaultItem>, CommandError> {
    let (id, name) = host
        .this_machine()
        .map_or_else(Default::default, |me| (me.node_id, me.name));
    let entries = host.own_entries(canonical_origin.clone()).await?;
    Ok(describe(entries, &canonical_origin, &id, &name))
}

async fn send_without_person(
    host: &impl VaultHost,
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
        pen_lock_here: crate::secret_route::pen_locked(host.data_dir()).await,
        asker: protection,
        item_allows,
        // [super::send::send_once] accepts only a request that is filled into a page of one site.
        fill_only: true,
    };
    if !facts.allowed() {
        return Err(refusal(
            ErrorCode::FailedPrecondition,
            "approve_on_vault_host",
            "A person must approve this on the machine that has the Vault item",
        ));
    }
    send_item(host, asker, order, "without_person").await
}

/// Sends an item of this machine once to a pending request on another one. The caller has checked that it may.
/// asker is the device id or Pen node id of that machine.
async fn send_item(
    host: &impl VaultHost,
    asker: &str,
    order: Order,
    approved_by: &'static str,
) -> Result<(), CommandError> {
    let me = host.identity().ok_or_else(|| {
        refusal(
            ErrorCode::Unavailable,
            "not_available",
            "This machine has no Pen identity",
        )
    })?;
    let client = connect(host, asker).await?;
    peer::check_asker(&client, asker, &me, host.access().as_deref())?;
    let clock = host.clone();
    let vault = VaultPlace {
        secrets_dir: host.data_dir().join("secrets"),
        clock: Arc::new(move || clock.now_ms()),
    };
    peer::send_and_record(client, &me, &order, vault, host.data_dir(), approved_by).await
}

fn located(reply: RemoteVaultReply) -> CommandValue {
    CommandValue {
        remote_vault: Some(Box::new(reply)),
        ..CommandValue::default()
    }
}

fn invalid() -> CommandError {
    command_error(
        Reason::InvalidRequest,
        "this does not fit the secret request",
    )
}
