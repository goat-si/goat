//! The machine that has a Vault item answers a request of another machine, once.
//!
//! It takes the place of a phone in the existing intake ([crate::secret_intake]): it checks the offer, seals the value
//! to it and signs with its Pen identity. The other machine opens it like any sealed answer, one time.

#![allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type

use std::path::PathBuf;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    AgentSurfaceErrorCode as Code, ClientFrame, CommandError, CommandValue, HostSecret, RequestId,
    SealedSecretEnvelope, SecretEnvelopeMeta, SecretIntakeOffer, SecretReceipt,
    SecretRequestAnswer, SecretRequestKind, ThreadId,
};
use goat2_host_peer::rpc::EnvelopeDevice;
use goat2_host_secrets::requests::SIGN_IN_SECRET_MIN_LENGTH;
use goat2_host_secrets::{Clock, ManagedSecretsVault, ResolveSecretError, VaultError};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::{self, Expected, SealError, VerifiedOffer};
use zeroize::Zeroizing;

use crate::secret_intake::command::refusal;
use crate::secret_intake::wire;

/// The request an offer must be for.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// Pen node id that the other machine proved in the handshake of the open connection. Never one from a frame.
    pub pen_node_id: &'a str,
    pub thread_id: &'a ThreadId,
    pub request_id: &'a RequestId,
    /// The site the item is saved for.
    pub canonical_origin: &'a str,
    pub now_ms: i64,
}

/// An offer that [check] accepted.
pub struct CheckedOffer {
    verified: VerifiedOffer,
    meta: SecretEnvelopeMeta,
}

/// Accepts only an offer of the proven machine for a request of one value that is filled into exactly this site. A
/// login or card has another kind, and a request for a file has a delivery and no site.
pub fn check(offer: SecretIntakeOffer, target: &Target<'_>) -> Result<CheckedOffer, SealError> {
    let verified = secret_seal::verify_offer(
        wire::plain_offer(&offer)?,
        &Expected {
            host_id: target.pen_node_id,
            thread_id: target.thread_id.as_str(),
            request_id: target.request_id.as_str(),
            kind: SecretRequestKind::Secret.as_str(),
            delivery: None,
            canonical_origin: Some(target.canonical_origin),
            now_ms: target.now_ms,
        },
    )?;
    Ok(CheckedOffer {
        verified,
        meta: offer.meta,
    })
}

/// How this machine names itself as the sender.
pub fn device(me: &PenIdentity) -> Box<EnvelopeDevice> {
    Box::new(EnvelopeDevice {
        id: me.node_id(),
        sign_pub: URL_SAFE_NO_PAD.encode(me.sign_pub()),
        proxied_hop: 0,
    })
}

impl CheckedOffer {
    pub fn seal(
        self,
        me: &PenIdentity,
        value: &HostSecret<Vec<u8>>,
    ) -> Result<SealedSecretEnvelope, SealError> {
        let text = std::str::from_utf8(value.expose()).map_err(|_| SealError::Malformed)?;
        let answer = SecretRequestAnswer::Save {
            secret: text.to_owned(),
        };
        // Room for the escaped text, so that growing the buffer leaves no copy behind.
        let mut plain = Zeroizing::new(Vec::with_capacity(text.len() * 6 + 64));
        serde_json::to_writer(&mut *plain, &answer).map_err(|_| SealError::Malformed)?;
        let sealed =
            secret_seal::seal(&self.verified, &me.node_id(), me.sign_pub(), &plain, |b| {
                Ok(me.sign_ed25519(b)?)
            })?;
        Ok(SealedSecretEnvelope {
            meta: self.meta,
            device_id: sealed.device_id,
            device_key_id: URL_SAFE_NO_PAD.encode(sealed.device_key_id),
            ephemeral_pub: URL_SAFE_NO_PAD.encode(sealed.ephemeral_pub),
            nonce: URL_SAFE_NO_PAD.encode(sealed.nonce),
            ciphertext: URL_SAFE_NO_PAD.encode(&sealed.ciphertext),
            device_sig: URL_SAFE_NO_PAD.encode(sealed.device_sig),
        })
    }
}

/// The open connection to the machine that asked. Both calls of one sending use the same one.
#[async_trait]
pub trait Link: Send {
    /// Pen node id that the other side proved in the handshake.
    fn pen_node_id(&self) -> &str;
    /// Runs one sealed secret frame on the other machine.
    async fn call(
        &mut self,
        frame: ClientFrame,
        device: Box<EnvelopeDevice>,
    ) -> Result<CommandValue, CommandError>;
}

/// One item for one request.
#[derive(Debug, Clone)]
pub struct Order {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub item_id: String,
    pub canonical_origin: String,
}

/// Where this machine keeps its Vault.
#[derive(Clone)]
pub struct VaultPlace {
    pub secrets_dir: PathBuf,
    pub clock: Clock,
}

/// Why an item was not sent, or may have been.
#[derive(Debug)]
pub struct NotSent {
    /// For the person.
    pub error: CommandError,
    /// The reason of the failure itself, for the audit log.
    pub cause: String,
}

impl From<CommandError> for NotSent {
    fn from(error: CommandError) -> Self {
        Self {
            cause: error.reason.clone(),
            error,
        }
    }
}

/// What the other machine says when it refused the envelope without opening it.
const REFUSED_UNOPENED: [&str; 3] = ["secret_request_not_open", "already_answered", "not_allowed"];

/// Once the envelope is on its way, every other failure leaves open whether it arrived.
fn after_sending(error: CommandError) -> NotSent {
    if REFUSED_UNOPENED.contains(&error.reason.as_str()) {
        return error.into();
    }
    NotSent {
        cause: error.reason,
        error: maybe_sent(),
    }
}

fn maybe_sent() -> CommandError {
    refusal(
        Code::UnknownOutcome,
        "unknown_outcome",
        "The other machine did not say whether it took the item; check the request before trying again",
    )
}

/// Sends the item. The caller has checked that it may be sent. Nothing is read from the Vault before the offer is
/// checked, and a value that the other machine could not use is refused before it uses the request up.
pub async fn send_once(
    link: &mut dyn Link,
    me: &PenIdentity,
    order: &Order,
    vault: VaultPlace,
) -> Result<SecretReceipt, NotSent> {
    let id = || format!("vault-{}", uuid::Uuid::new_v4().simple());
    let reply = link
        .call(
            ClientFrame::OpenSecretIntake {
                req_id: id(),
                client_request_id: id(),
                thread_id: order.thread_id.clone(),
                machine: None,
                request_id: order.request_id.clone(),
            },
            device(me),
        )
        .await?;
    let offer = reply
        .secret_intake
        .and_then(|intake| intake.offer)
        .ok_or_else(request_changed)?;
    let now_ms = (vault.clock)();
    let pen_node_id = link.pen_node_id().to_owned();
    let checked = check(
        offer,
        &Target {
            pen_node_id: &pen_node_id,
            thread_id: &order.thread_id,
            request_id: &order.request_id,
            canonical_origin: &order.canonical_origin,
            now_ms,
        },
    )
    .map_err(|error| {
        tracing::warn!(%error, "an offer for a Vault item was refused");
        request_changed()
    })?;

    let (item, site) = (order.item_id.clone(), order.canonical_origin.clone());
    let thread = order.thread_id.clone();
    let value = tokio::task::spawn_blocking(move || {
        let vault = ManagedSecretsVault::open(vault.secrets_dir, vault.clock)?;
        vault.resolve_for_origin(&item, &site, &thread)
    })
    .await
    .unwrap_or(Err(VaultError::Unavailable.into()))
    .map_err(vault_error)?;
    if !usable(value.expose()) {
        return Err(refusal(
            Code::FailedPrecondition,
            "vault_item_unusable",
            "This Vault item cannot be filled into a sign-in page",
        )
        .into());
    }
    let envelope = checked.seal(me, &value).map_err(|_| {
        refusal(
            Code::FailedPrecondition,
            "vault_item_unusable",
            "This Vault item could not be sealed",
        )
    })?;
    drop(value);

    let reply = link
        .call(
            ClientFrame::AnswerSecretEnvelope {
                req_id: id(),
                client_request_id: id(),
                thread_id: order.thread_id.clone(),
                machine: None,
                request_id: order.request_id.clone(),
                envelope: Box::new(envelope),
            },
            device(me),
        )
        .await
        .map_err(after_sending)?;
    reply
        .secret_receipt
        .map(|receipt| *receipt)
        .ok_or_else(|| maybe_sent().into())
}

/// The rules the other machine applies to a value for a page, so that it cannot fail after the request is used.
fn usable(value: &[u8]) -> bool {
    std::str::from_utf8(value).is_ok_and(|text| {
        text.trim().encode_utf16().count() >= SIGN_IN_SECRET_MIN_LENGTH
            && text.len() <= secret_seal::MAX_PLAIN_BYTES / 6 - 64
    })
}

fn request_changed() -> CommandError {
    refusal(
        Code::FailedPrecondition,
        "secret_request_changed",
        "The secret request changed or is closed, so nothing was sent",
    )
}

fn vault_error(error: ResolveSecretError) -> CommandError {
    match error {
        ResolveSecretError::OriginMismatch | ResolveSecretError::Vault(VaultError::NotFound) => {
            refusal(
                Code::NotFound,
                "vault_item_changed",
                "The Vault item is gone or saved for another site, so nothing was sent",
            )
        }
        ResolveSecretError::Vault(VaultError::Refused) => refusal(
            Code::FailedPrecondition,
            "vault_item_unusable",
            "This Vault item cannot be sent to another machine",
        ),
        ResolveSecretError::Vault(_) => refusal(
            Code::Unavailable,
            "not_available",
            "The Vault of this machine is not available",
        ),
    }
}
