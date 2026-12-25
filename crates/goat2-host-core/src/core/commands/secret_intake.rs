//! The two sealed secret frames: open_secret_intake and answer_secret_envelope.
//!
//! They have their own way in ([WsHost::sealed_secret_command] and the peer entry), because the sender decides what is
//! allowed and the general command path does not know it. That path refuses both frames. Nothing here enters the
//! dedupe cache, the command lock or a log.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use goat2_contracts::{MachineRef, RequestOpened, RequestOutcome, SealedSecretEnvelope};
use goat2_host_mesh::secret_intake::command::{
    Sender, Submitted, intake_error, intake_reply, make_offer, receipt_reply, require_request_key,
    take_answer, unavailable, with_saved_items,
};
use goat2_host_mesh::secret_intake::{IntakeError, SecretIntake};
use goat2_host_mesh::secret_route::{self, Viewer};
use goat2_host_peer::rpc::EnvelopeDevice;

use super::*;
use crate::api::SealedSender;
use crate::core::secret_ledger;

/// A frame from a connection of this host. It is handled here, or passed on once to the machine it names.
pub(super) async fn from_connection(
    host: &Host,
    sender: SealedSender,
    frame: Command,
) -> CommandReply {
    require_request_key(&frame)?;
    let target = goat2_host_peer::thread_commands::thread_command_machine(&frame)
        .map(|(machine, _)| machine.clone())
        .filter(|machine| {
            crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_some()
        });
    let viewer = sender.viewer();
    let offer_for = match &frame {
        Command::OpenSecretIntake {
            thread_id,
            request_id,
            ..
        } if target.is_none() && sender.may_pick_saved_item() => {
            Some((thread_id.clone(), request_id.clone()))
        }
        _ => None,
    };
    let reply = match (sender, target) {
        (SealedSender::Phone { id, noise_pub }, None) => {
            Box::pin(handle_here(host, Sender::Phone { id, noise_pub }, frame)).await
        }
        (SealedSender::Phone { id, noise_pub }, Some(machine)) => {
            let phones = host.inner.mesh.phones().get();
            match phones.and_then(|phones| phones.sign_pub_for(&id, &noise_pub)) {
                Some(sign_pub) => {
                    // An older target cannot make an offer. The phone still has to learn how a plain answer travels.
                    let opening =
                        matches!(frame, Command::OpenSecretIntake { .. }).then(|| frame.clone());
                    match (forward(host, &machine, id, sign_pub, frame).await, opening) {
                        (Err(error), Some(frame)) if error.reason == "remote_outdated" => {
                            without_offer(host, viewer, Some(&machine), &frame).await
                        }
                        (reply, _) => reply,
                    }
                }
                None => without_offer(host, viewer, Some(&machine), &frame).await,
            }
        }
        (_, target) => without_offer(host, viewer, target.as_ref(), &frame).await,
    }?;
    match offer_for {
        Some((thread_id, request_id)) => {
            let opened = pending_request(host, &thread_id, &request_id)?;
            let requests = host.secret_requests();
            let items = requests.and_then(|requests| requests.saved_items());
            let (Some(items), Some(secret)) = (items, &opened.secret) else {
                return Ok(reply);
            };
            let site = secret.site_origin.as_deref();
            let offer = items.offer(&thread_id, &secret.kind, site).await;
            Ok(with_saved_items(reply, offer))
        }
        None => Ok(reply),
    }
}

/// The reply to a device without a key. It cannot seal an answer, but it can show how a plain one travels.
async fn without_offer(
    host: &Host,
    viewer: Viewer,
    target: Option<&MachineRef>,
    frame: &Command,
) -> CommandReply {
    let Command::OpenSecretIntake {
        thread_id,
        request_id,
        ..
    } = frame
    else {
        return Err(intake_error(IntakeError::UnknownDevice));
    };
    let me = my_name(host);
    let trust = match target {
        None => {
            pending_request(host, thread_id, request_id)?;
            secret_route::to_this_host(viewer, &me)
        }
        Some(machine) => {
            let links = host.inner.mesh.pen_links();
            let (name, path) = links
                .and_then(|links| links.name_and_path(&machine.node_id))
                .unwrap_or_else(|| (machine.name.clone(), None));
            let locked =
                path.is_some() && secret_route::pen_locked(&host.inner.opts.data_dir).await;
            secret_route::passed_on(viewer, &me, &name, path.as_ref(), locked)
        }
    };
    Ok(intake_reply(None, trust))
}

fn my_name(host: &Host) -> String {
    WsHost::this_machine(host).map_or_else(String::new, |me| me.name)
}

/// A frame that a linked machine passed on for one of its phones. It is never passed on again.
pub(crate) async fn from_peer(
    host: &Host,
    node_id: &str,
    device: Box<EnvelopeDevice>,
    frame: Command,
) -> CommandReply {
    require_request_key(&frame)?;
    let node_id = node_id.to_owned();
    Box::pin(handle_here(host, Sender::Peer { node_id, device }, frame)).await
}

async fn forward(
    host: &Host,
    machine: &MachineRef,
    id: String,
    sign_pub: String,
    frame: Command,
) -> CommandReply {
    let device = Box::new(EnvelopeDevice {
        id,
        sign_pub,
        proxied_hop: 0,
    });
    Box::pin(crate::mcp::remote_dispatch::ui_thread_control(
        host,
        machine,
        frame,
        false,
        Some(device),
    ))
    .await
}

async fn handle_here(host: &Host, sender: Sender, frame: Command) -> CommandReply {
    let intake = host
        .secret_intake()
        .cloned()
        .ok_or_else(|| unavailable("sealed answers are not available on this machine"))?;
    match frame {
        Command::OpenSecretIntake {
            thread_id,
            request_id,
            ..
        } => open(host, intake, sender, thread_id, request_id).await,
        Command::AnswerSecretEnvelope {
            thread_id,
            request_id,
            envelope,
            ..
        } => {
            // On its own task: a connection that closes must not stop it between the burn and the stored answer.
            let host = host.clone();
            tokio::spawn(async move {
                answer(&host, intake, sender, thread_id, request_id, envelope).await
            })
            .await
            .unwrap_or_else(|_| Err(intake_error(IntakeError::Unreadable)))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "not a sealed secret command",
        )),
    }
}

async fn open(
    host: &Host,
    intake: Arc<SecretIntake>,
    sender: Sender,
    thread_id: ThreadId,
    request_id: RequestId,
) -> CommandReply {
    let opened = pending_request(host, &thread_id, &request_id)?;
    let now_ms = host.secret_now_ms();
    let me = my_name(host);
    let trust = match &sender {
        Sender::Phone { .. } => secret_route::to_this_host(Viewer::OtherDevice, &me),
        Sender::Peer { node_id, .. } => {
            let links = host.inner.mesh.pen_links();
            let hub = links.and_then(|links| links.name_of_node(node_id));
            secret_route::sealed_through(hub, &me)
        }
    };
    let left_ms = secret_ledger::remaining_until_expiry_ms(&opened, now_ms);
    let offer = make_offer(intake, sender, thread_id, opened, left_ms, now_ms).await?;
    Ok(intake_reply(offer, trust))
}

async fn answer(
    host: &Host,
    intake: Arc<SecretIntake>,
    sender: Sender,
    thread_id: ThreadId,
    request_id: RequestId,
    envelope: Box<SealedSecretEnvelope>,
) -> CommandReply {
    // Only connections of people and linked machines come this way.
    let person = secrets::NotFromRun::check(None)?;
    // Everything that can refuse without the value comes before the burn.
    secrets::ready_for_answer(host, &thread_id)?;
    pending_request(host, &thread_id, &request_id)?;
    let other_vault = sender.is_machine_itself();
    let scope = if other_vault {
        super::remote_vault::may_use_vault(host, &thread_id)?;
        secret_ledger::other_vault_scope(host, &thread_id)
    } else {
        secret_ledger::secret_scope(host, &thread_id)
    };
    let scope = scope.map_err(|error| unavailable(&error.0))?;
    let now_ms = host.secret_now_ms();
    // From before the request is used up until its answer is stored, a revoke must not take the answer for gone.
    let in_progress = host.begin_secret_answer(&thread_id, &request_id);
    let (thread, request) = (thread_id.clone(), request_id.clone());
    let submitted = Submitted {
        thread_id: thread.clone(),
        request_id: request.clone(),
        scope,
        envelope,
    };
    let stored = match take_answer(intake, sender, submitted, now_ms).await {
        Err(refused) if !refused.used_up => return Err(refused.error),
        Err(refused) => Err(refused.error),
        Ok(answer) => {
            secrets::store_answer(host, person, thread, request, answer, other_vault).await
        }
    };
    drop(in_progress);
    match stored {
        Ok(_) => Ok(receipt_reply(request_id)),
        Err(error) => {
            close_used_up(host, &thread_id, &request_id);
            Err(error)
        }
    }
}

/// Closes a request that this call used up without storing an answer, so that the agent can ask again. An answer that
/// another call is storing right now keeps the request.
fn close_used_up(host: &Host, thread_id: &ThreadId, request_id: &RequestId) {
    if host.has_in_flight_secret_answer(thread_id, request_id) {
        return;
    }
    if secret_ledger::close_secret_request_if_open(
        host,
        thread_id,
        request_id,
        RequestOutcome::Cancel,
    ) {
        host.notify_secret_request(thread_id);
    } else {
        tracing::warn!(%thread_id, %request_id, "a used secret request was not closed here");
    }
}

pub(super) fn pending_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &RequestId,
) -> Result<RequestOpened, CommandError> {
    let fold = host
        .inner
        .store
        .fold_checked(thread_id)
        .map_err(|_| command_error(Reason::Internal, "could not read thread state"))?
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    fold.open_requests
        .iter()
        .find(|open| open.request_id == *request_id && open.secret.is_some())
        .filter(|open| !secret_ledger::is_expired_at(open, host.secret_now_ms()))
        .cloned()
        .ok_or_else(|| intake_error(IntakeError::NotOpen))
}
