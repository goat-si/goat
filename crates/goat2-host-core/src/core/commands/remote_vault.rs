//! remote_vault: what a person does with a secret request whose Vault item is on another machine.
//!
//! It comes in like the sealed frames ([super::secret_intake]), because who may approve a sending depends on the
//! connection. Nothing here enters the dedupe cache or a log, and no item name reaches the thread.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use goat2_contracts::{
    AgentSurfaceErrorCode, ManagedSecretEntry, RemoteVaultAction, RemoteVaultReply, RequestOpened,
    RequestOutcome, SecretRequestKind,
};
use goat2_host_mesh::phones::may_operate;
use goat2_host_mesh::remote_vault::send::Order;
use goat2_host_mesh::secret_intake::command::{receipt_reply, refusal};

use super::secret_intake::{pending_request, require_request_key};
use super::*;
use crate::api::SealedSender;
use crate::core::secret_ledger;
use crate::mcp::remote_dispatch::{self, resolve_target_machine};

pub(super) async fn from_connection(
    host: &Host,
    sender: SealedSender,
    frame: Command,
) -> CommandReply {
    require_request_key(&frame)?;
    let Command::RemoteVault {
        thread_id,
        machine,
        request_id,
        action,
        ..
    } = &frame
    else {
        return Err(invalid());
    };
    let asker = machine
        .as_ref()
        .filter(|machine| resolve_target_machine(host, machine).is_some());
    if let RemoteVaultAction::TransferOnce {
        vault_host,
        item_id,
        canonical_origin,
    } = action
        && resolve_target_machine(host, vault_host).is_none()
    {
        // The item is here. This is the one place where a tap counts as a person's approval.
        let asker = asker.ok_or_else(invalid)?.node_id.clone();
        require_person_here(host, &sender)?;
        let order = Order {
            thread_id: thread_id.clone(),
            request_id: request_id.clone(),
            item_id: item_id.clone(),
            canonical_origin: canonical_origin.clone(),
        };
        let (host, request_id) = (host.clone(), request_id.clone());
        // On its own task: a connection that closes must not stop it between the two calls.
        return tokio::spawn(async move {
            Box::pin(remote_dispatch::send_vault_item(
                &host, &asker, order, "person",
            ))
            .await
        })
        .await
        .unwrap_or_else(|_| {
            Err(command_error(
                Reason::UnknownOutcome,
                "The item may have been sent; check the request before trying again",
            ))
        })
        .map(|()| receipt_reply(request_id));
    }
    match asker.cloned() {
        Some(machine) => {
            Box::pin(remote_dispatch::ui_thread_control(
                host, &machine, frame, false, None,
            ))
            .await
        }
        None => Box::pin(on_asking_machine(host, frame)).await,
    }
}

/// Runs on the machine whose thread asked, for its own window or for another machine's.
pub(crate) async fn on_asking_machine(host: &Host, frame: Command) -> CommandReply {
    let Command::RemoteVault {
        thread_id,
        request_id,
        action,
        ..
    } = frame
    else {
        return Err(invalid());
    };
    let opened = pending_request(host, &thread_id, &request_id)?;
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
        RemoteVaultAction::Locate {} => Ok(located(
            remote_dispatch::locate_remote_vault_items(host, &site).await,
        )),
        RemoteVaultAction::RunThere {
            vault_host,
            item_id,
        } => {
            let items =
                remote_dispatch::locate_on(host, &vault_host.node_id, &vault_host.name, &site)
                    .await?;
            if !items.iter().any(|item| item.item_id == item_id) {
                return Err(refusal(
                    AgentSurfaceErrorCode::NotFound,
                    "vault_item_changed",
                    "That machine no longer has this Vault item",
                ));
            }
            let closed = secret_ledger::close_secret_request_with(
                host,
                &thread_id,
                &request_id,
                RequestOutcome::Decided,
                Some(secret_ledger::run_there_option(&vault_host.node_id)),
            );
            if !closed {
                return Err(refusal(
                    AgentSurfaceErrorCode::Conflict,
                    "already_answered",
                    "This secret request is already closed",
                ));
            }
            host.notify_secret_request(&thread_id);
            Ok(CommandValue::default())
        }
        RemoteVaultAction::TransferOnce {
            vault_host,
            item_id,
            canonical_origin,
        } => {
            // An item of this machine needs no sending, and a site that is not the request's own is refused.
            if resolve_target_machine(host, &vault_host).is_none() || canonical_origin != site {
                return Err(invalid());
            }
            let order = Order {
                thread_id,
                request_id: request_id.clone(),
                item_id,
                canonical_origin,
            };
            remote_dispatch::ask_to_send(host, &vault_host.node_id, order).await?;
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

/// The window of this computer, or a phone paired with this machine that may operate it. A temporary web session is
/// read-only, and this machine cannot place other browsers.
fn require_person_here(host: &Host, sender: &SealedSender) -> Result<(), CommandError> {
    let allowed = match sender {
        SealedSender::LocalWindow => true,
        SealedSender::Phone { id, noise_pub } => host
            .inner
            .mesh
            .phones()
            .get()
            .and_then(|phones| phones.session_grant(id, noise_pub))
            .is_some_and(|(trust, scopes)| may_operate(&trust, &scopes)),
        SealedSender::WebSession | SealedSender::Browser => false,
    };
    if allowed {
        return Ok(());
    }
    Err(refusal(
        AgentSurfaceErrorCode::PermissionDenied,
        "approve_on_vault_host",
        "Approve this in the GOAT window of the machine that has the item, or on a phone paired with it",
    ))
}

pub(crate) async fn vault_items_for_origin(
    host: &Host,
    canonical_origin: String,
) -> Result<Vec<ManagedSecretEntry>, CommandError> {
    secrets::run_vault_op(host, move |vault| vault.items_for_origin(&canonical_origin)).await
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
