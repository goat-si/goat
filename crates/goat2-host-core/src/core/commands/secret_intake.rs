//! The two sealed secret frames: open_secret_intake and answer_secret_envelope.
//!
//! They have their own way in ([WsHost::sealed_secret_command] and the peer entry), because the sender decides what is
//! allowed and the general command path does not know it. That path refuses both frames. Nothing here enters the
//! dedupe cache, the command lock or a log.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use goat2_contracts::{
    AgentSurfaceErrorCode, MachinePath, MachineRef, RequestOpened, RequestOutcome,
    SealedSecretEnvelope, SecretIntakeOffer, SecretIntakeReply, SecretReceipt,
    SecretReceiptOutcome, SecretRequestAnswer, SecretRouteTrust,
};
use goat2_host_mesh::secret_intake::{
    Ingress, IntakeError, IntakeRequest, SecretIntake, Submission,
};
use goat2_host_mesh::secret_route::{self, Viewer};
use goat2_host_peer::rpc::EnvelopeDevice;

use super::*;
use crate::api::SealedSender;
use crate::core::secret_ledger;

/// The sender of a frame that this machine handles itself.
#[derive(Clone)]
enum Sender {
    Phone {
        id: String,
        noise_pub: String,
    },
    Peer {
        node_id: String,
        device: Box<EnvelopeDevice>,
    },
}

impl Sender {
    fn ingress(&self) -> Ingress<'_> {
        match self {
            Self::Phone { id, noise_pub } => Ingress::PairedDevice { id, noise_pub },
            Self::Peer { node_id, device } => Ingress::Peer {
                node_id,
                proxied_hop: device.proxied_hop,
                device_id: &device.id,
                device_sign_pub: &device.sign_pub,
            },
        }
    }
}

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
    let viewer = match &sender {
        SealedSender::LocalWindow => Viewer::LocalWindow,
        SealedSender::Browser => Viewer::Unknown,
        SealedSender::WebSession | SealedSender::Phone { .. } => Viewer::OtherDevice,
    };
    match (sender, target) {
        (SealedSender::Phone { id, noise_pub }, None) => {
            Box::pin(handle_here(host, Sender::Phone { id, noise_pub }, frame)).await
        }
        (SealedSender::Phone { id, noise_pub }, Some(machine)) => {
            let phones = host.inner.mesh.phones().get();
            match phones.and_then(|phones| phones.sign_pub_for(&id, &noise_pub)) {
                Some(sign_pub) => forward(host, &machine, id, sign_pub, frame).await,
                None => without_offer(host, viewer, Some(&machine), &frame).await,
            }
        }
        (_, target) => without_offer(host, viewer, target.as_ref(), &frame).await,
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
            let locked = path == Some(MachinePath::Relay)
                && secret_route::pen_locked(&host.inner.opts.data_dir).await;
            secret_route::passed_on(viewer, &me, &name, path.as_ref(), locked)
        }
    };
    Ok(intake_reply(None, trust))
}

fn intake_reply(offer: Option<SecretIntakeOffer>, route_trust: SecretRouteTrust) -> CommandValue {
    CommandValue {
        secret_intake: Some(Box::new(SecretIntakeReply {
            offer,
            route_trust,
            phone_vault_create: None,
        })),
        ..CommandValue::default()
    }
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
    let intake = host.secret_intake().cloned().ok_or_else(|| {
        refusal(
            AgentSurfaceErrorCode::Unavailable,
            "not_available",
            "sealed answers are not available on this machine",
        )
    })?;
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
            let hub = host.inner.mesh.pen_links().and_then(|links| {
                let members = links.bound_members();
                let hub = members.into_iter().find(|(node, _, _)| node == node_id);
                hub.map(|(_, _, name)| name)
            });
            secret_route::sealed_through(hub, &me)
        }
    };
    let own_phone = matches!(sender, Sender::Phone { .. });
    let offer = tokio::task::spawn_blocking(move || {
        let secret = opened.secret.as_ref().ok_or(IntakeError::NotOpen)?;
        intake.open(
            &IntakeRequest {
                thread_id: &thread_id,
                request_id: &request_id,
                kind: &secret.kind,
                delivery: secret.delivery.as_ref(),
                canonical_origin: secret.site_origin.as_deref(),
                expires_at: secret_ledger::remaining_until_expiry_ms(&opened, now_ms)
                    .and_then(|left| now_ms.checked_add_unsigned(left)),
            },
            &sender.ingress(),
            now_ms,
        )
    })
    .await
    .unwrap_or(Err(IntakeError::NotOpen));
    let offer = match offer {
        Err(IntakeError::UnknownDevice) if own_phone => None,
        offer => Some(offer.map_err(intake_error)?),
    };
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
    let scope = secret_ledger::secret_scope(host, &thread_id).map_err(|error| {
        refusal(
            AgentSurfaceErrorCode::Unavailable,
            "not_available",
            &error.0,
        )
    })?;
    let now_ms = host.secret_now_ms();
    let from_peer = matches!(sender, Sender::Peer { .. });
    let (thread, request) = (thread_id.clone(), request_id.clone());
    let received = tokio::task::spawn_blocking(move || {
        intake.receive(
            &Submission {
                thread_id: &thread,
                request_id: &request,
                scope: &scope,
                envelope: &envelope,
            },
            &sender.ingress(),
            now_ms,
        )
    })
    .await
    .unwrap_or(Err(IntakeError::Unreadable));

    let stored = match received {
        Err(error) if !error.used_up() => return Err(intake_error(error)),
        Err(error) => Err(intake_error(error)),
        Ok(value) => match read_answer(&value, from_peer) {
            Err(error) => Err(error),
            Ok(answer) => {
                let (thread, request) = (thread_id.clone(), request_id.clone());
                secrets::answer_secret_request(host, person, thread, request, answer).await
            }
        },
    };
    match stored {
        Ok(_) => Ok(CommandValue {
            secret_receipt: Some(Box::new(SecretReceipt {
                request_id,
                outcome: SecretReceiptOutcome::Accepted,
            })),
            ..CommandValue::default()
        }),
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

/// A linked machine names its phones itself, so it may bring a typed value and never the choice of a saved item.
fn read_answer(value: &[u8], from_peer: bool) -> Result<SecretRequestAnswer, CommandError> {
    let invalid = |message| {
        refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            message,
        )
    };
    // The parser's own error can quote the value.
    let answer = serde_json::from_slice(value)
        .map_err(|_| invalid("the sealed answer has an unknown format"))?;
    if from_peer && matches!(answer, SecretRequestAnswer::Reference { .. }) {
        return Err(invalid(
            "a saved item cannot be chosen through another machine",
        ));
    }
    Ok(answer)
}

fn pending_request(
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

fn require_request_key(frame: &Command) -> Result<(), CommandError> {
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    Ok(())
}

fn intake_error(error: IntakeError) -> CommandError {
    use AgentSurfaceErrorCode as Code;
    let (code, reason) = match error {
        IntakeError::AlreadyUsed => (Code::Conflict, "already_answered"),
        IntakeError::LedgerUnavailable | IntakeError::NoIdentity | IntakeError::SourceUnknown => {
            (Code::Unavailable, "not_available")
        }
        IntakeError::BurnUncertain | IntakeError::Unreadable => {
            (Code::FailedPrecondition, "secret_request_closed")
        }
        IntakeError::UnknownDevice | IntakeError::Forwarded => {
            (Code::PermissionDenied, "not_allowed")
        }
        IntakeError::NotOpen | IntakeError::Expired => {
            (Code::FailedPrecondition, "secret_request_not_open")
        }
        IntakeError::TooManyOffers => (Code::ResourceExhausted, "resource_exhausted"),
        IntakeError::Envelope(_) => (Code::InvalidRequest, "invalid_request"),
    };
    refusal(code, reason, &error.to_string())
}

fn refusal(code: AgentSurfaceErrorCode, reason: &str, message: &str) -> CommandError {
    CommandError {
        code,
        reason: reason.to_owned(),
        message: message.to_owned(),
        retryable: false,
        details: None,
    }
}
