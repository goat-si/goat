//! What the two sealed secret commands share and that needs no host: who sent the frame, the replies and the errors.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use std::sync::Arc;

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, RequestId, RequestOpened,
    SealedSecretEnvelope, SecretIntakeOffer, SecretIntakeReply, SecretReceipt,
    SecretReceiptOutcome, SecretRequestAnswer, SecretRouteTrust, ThreadId,
};
use goat2_host_peer::rpc::EnvelopeDevice;
use goat2_host_secrets::SecretRequestError;

use super::{Ingress, IntakeError, IntakeRequest, SecretIntake, Submission};

/// The sender of a frame that this machine handles itself.
#[derive(Clone)]
pub enum Sender {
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
    /// The linked machine sent this itself, from its Vault, and not for one of its phones.
    pub fn is_machine_itself(&self) -> bool {
        matches!(self, Self::Peer { node_id, device } if device.id == *node_id)
    }

    pub fn ingress(&self) -> Ingress<'_> {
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

pub fn intake_reply(
    offer: Option<SecretIntakeOffer>,
    route_trust: SecretRouteTrust,
) -> CommandValue {
    CommandValue {
        secret_intake: Some(Box::new(SecretIntakeReply {
            offer,
            route_trust,
            phone_vault_create: None,
            vault_choices: None,
            vault_skip: None,
        })),
        ..CommandValue::default()
    }
}

/// Adds the saved items that the person who asked can pick.
pub fn with_saved_items(mut reply: CommandValue, items: goat2_host_secrets::Offer) -> CommandValue {
    if let Some(intake) = reply.secret_intake.as_deref_mut() {
        intake.vault_choices = (!items.choices.is_empty()).then_some(items.choices);
        intake.vault_skip = items.skip;
    }
    reply
}

pub fn receipt_reply(request_id: RequestId) -> CommandValue {
    CommandValue {
        secret_receipt: Some(Box::new(SecretReceipt {
            request_id,
            outcome: SecretReceiptOutcome::Accepted,
        })),
        ..CommandValue::default()
    }
}

/// The offer for this sender. None when it cannot send a sealed answer here, but may still learn how a plain one travels.
pub async fn make_offer(
    intake: Arc<SecretIntake>,
    sender: Sender,
    thread_id: ThreadId,
    opened: RequestOpened,
    left_ms: Option<u64>,
    now_ms: i64,
) -> Result<Option<SecretIntakeOffer>, CommandError> {
    let own_phone = matches!(sender, Sender::Phone { .. });
    let offer = tokio::task::spawn_blocking(move || {
        let secret = opened.secret.as_ref().ok_or(IntakeError::NotOpen)?;
        intake.open(
            &IntakeRequest {
                thread_id: &thread_id,
                request_id: &opened.request_id,
                kind: &secret.kind,
                delivery: secret.delivery.as_ref(),
                canonical_origin: secret.site_origin.as_deref(),
                expires_at: left_ms.and_then(|left| now_ms.checked_add_unsigned(left)),
            },
            &sender.ingress(),
            now_ms,
        )
    })
    .await
    .unwrap_or(Err(IntakeError::NotOpen));
    match offer {
        Err(IntakeError::UnknownDevice) if own_phone => Ok(None),
        // This host cannot take a sealed answer at all now. The route is still known.
        Err(IntakeError::LedgerUnavailable | IntakeError::NoIdentity) => Ok(None),
        offer => offer.map(Some).map_err(intake_error),
    }
}

/// A sealed answer with the request its frame names, and the scope its value will be stored under.
pub struct Submitted {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub scope: String,
    pub envelope: Box<SealedSecretEnvelope>,
}

/// Why no answer came out of an envelope.
pub struct Refused {
    pub error: CommandError,
    /// This call used the request up, so nobody can answer it any more.
    pub used_up: bool,
}

/// Opens the envelope. That uses the request up, also when the answer in it turns out to be unusable.
pub async fn take_answer(
    intake: Arc<SecretIntake>,
    sender: Sender,
    submitted: Submitted,
    now_ms: i64,
) -> Result<SecretRequestAnswer, Refused> {
    let from_peer = matches!(sender, Sender::Peer { .. });
    let received = tokio::task::spawn_blocking(move || {
        intake.receive(
            &Submission {
                thread_id: &submitted.thread_id,
                request_id: &submitted.request_id,
                scope: &submitted.scope,
                envelope: &submitted.envelope,
            },
            &sender.ingress(),
            now_ms,
        )
    })
    .await
    .unwrap_or(Err(IntakeError::Unreadable));
    let value = received.map_err(|error| Refused {
        used_up: error.used_up(),
        error: intake_error(error),
    })?;
    read_answer(&value, from_peer).map_err(|error| Refused {
        error,
        used_up: true,
    })
}

/// A linked machine names its phones itself, so it may bring a typed value and never the choice of a saved item.
pub fn read_answer(value: &[u8], from_peer: bool) -> Result<SecretRequestAnswer, CommandError> {
    let invalid = |message| {
        refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            message,
        )
    };
    // The parser's own error can quote the value.
    let answer: SecretRequestAnswer = serde_json::from_slice(value)
        .map_err(|_| invalid("the sealed answer has an unknown format"))?;
    if from_peer
        && (answer.picks_saved_item() || matches!(answer, SecretRequestAnswer::Reference { .. }))
    {
        return Err(invalid(
            "a saved item cannot be chosen through another machine",
        ));
    }
    Ok(answer)
}

pub fn intake_error(error: IntakeError) -> CommandError {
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
        IntakeError::RouteRefused => (Code::PermissionDenied, "route_refused"),
        IntakeError::OutcomeUnknown => (Code::UnknownOutcome, "unknown_outcome"),
        IntakeError::PeerDowngraded => (Code::FailedPrecondition, "peer_downgraded"),
        IntakeError::PeerOutdated => (Code::FailedPrecondition, "remote_outdated"),
        IntakeError::Envelope(_) | IntakeError::InvalidBinding => {
            (Code::InvalidRequest, "invalid_request")
        }
    };
    refusal(code, reason, &error.to_string())
}

pub fn refusal(code: AgentSurfaceErrorCode, reason: &str, message: &str) -> CommandError {
    CommandError {
        code,
        reason: reason.to_owned(),
        message: message.to_owned(),
        retryable: false,
        details: None,
    }
}

/// This machine cannot do it now.
pub fn unavailable(message: &str) -> CommandError {
    refusal(AgentSurfaceErrorCode::Unavailable, "not_available", message)
}

pub fn require_request_key(frame: &ClientFrame) -> Result<(), CommandError> {
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(refusal(
            AgentSurfaceErrorCode::InvalidRequest,
            "invalid_request",
            "clientRequestId is empty",
        ));
    }
    Ok(())
}

/// Maps [SecretRequestError] to a value-free [CommandError] whose `reason` is the canonical
/// [SecretRequestFailureReason] literal and whose `message` is v1's fixed copy.
pub fn secret_request_command_error(error: SecretRequestError) -> CommandError {
    use goat2_contracts::SecretRequestFailureReason as R;
    let code = match &error.reason {
        R::AnswerMismatch
        | R::LoginRef
        | R::CardRef
        | R::InvalidCard
        | R::InvalidAuthenticatorSetupKey
        | R::InvalidRef
        | R::TooShortForSignIn => AgentSurfaceErrorCode::InvalidRequest,
        R::NotFound | R::RefUnavailable => AgentSurfaceErrorCode::NotFound,
        R::AlreadyAnswered => AgentSurfaceErrorCode::Conflict,
        R::AgentStopped => AgentSurfaceErrorCode::Cancelled,
        R::RefExpired => AgentSurfaceErrorCode::Expired,
        R::ReferenceUnreadable
        | R::NotAFileRequest
        | R::OriginRequired
        | R::OriginMismatch
        | R::OriginBound => AgentSurfaceErrorCode::FailedPrecondition,
        R::LoadFailed
        | R::StoreFailed
        | R::RecordFailed
        | R::ReadFailed
        | R::ConsumeFailed
        | R::Unknown(_) => AgentSurfaceErrorCode::Internal,
    };
    let retryable = matches!(error.reason, R::ReferenceUnreadable | R::ConsumeFailed);
    CommandError {
        code,
        reason: error.reason.as_str().to_owned(),
        message: error.to_string(),
        retryable,
        details: None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_linked_machine_never_chooses_a_saved_item() {
        let reads = |answer: &str, peer| super::read_answer(answer.as_bytes(), peer).is_ok();
        let reference = |provider: &str| {
            format!(
                r#"{{"type":"reference","reference":{{"provider":"{provider}","reference":"x"}}}}"#
            )
        };
        let card = r#"{"type":"use_saved_card","vaultItemId":"sec_1","cvc":"123"}"#.to_owned();
        for pick in [card, reference("local_vault"), reference("1password")] {
            assert!(reads(&pick, false) && !reads(&pick, true), "{pick}");
        }
        assert!(reads(r#"{"type":"save","secret":"typed"}"#, true));
    }
}
