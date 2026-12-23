//! What the two sealed secret commands share and that needs no host: who sent the frame, the replies and the errors.
#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, CommandValue, RequestId, SecretIntakeOffer,
    SecretIntakeReply, SecretReceipt, SecretReceiptOutcome, SecretRequestAnswer, SecretRouteTrust,
};
use goat2_host_peer::rpc::EnvelopeDevice;

use super::{Ingress, IntakeError};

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
    let answer = serde_json::from_slice(value)
        .map_err(|_| invalid("the sealed answer has an unknown format"))?;
    if from_peer && matches!(answer, SecretRequestAnswer::Reference { .. }) {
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
        IntakeError::Envelope(_) => (Code::InvalidRequest, "invalid_request"),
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
