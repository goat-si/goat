//! Sealing a person's secret for the one machine that asked (goat2_pen_proto secret_seal), and the check of that machine
//! with six digits (machine_check), for Swift and Kotlin.
//!
//! The phone checks the offer against the machine it pinned, seals the value, lets the platform sign the bytes behind
//! biometrics and gets the finished envelope. While the prompt is open Rust holds ciphertext only. No signing key and no
//! error with input crosses this boundary.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_client_core::composer_subagent::project_request_secret;
use goat2_contracts::{SealedSecretEnvelope, SecretEnvelopeMeta, SecretIntakeOffer};
use goat2_mobile_transport::pen::identity::node_id;
use goat2_mobile_transport::pen::machine_check::{CheckError, MachineKeys, Opening, PhoneRun};
use goat2_mobile_transport::pen::secret_seal::{
    self, Envelope, Expected, Meta, Offer, PreparedEnvelope, SealError, VerifiedOffer,
};

/// How long a check may take, on the phone's own clock.
pub const MACHINE_CHECK_TTL_MS: i64 = 2 * 60 * 1000;

/// Why nothing was sealed. Constant texts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum SecretSealFfiError {
    #[error("the envelope format is not supported")]
    Unsupported,
    #[error("the offer is from another machine")]
    WrongHost,
    #[error("the offer is for another request")]
    WrongRequest,
    #[error("the offer expired")]
    Expired,
    #[error("the offer is valid for too long")]
    LifetimeTooLong,
    #[error("a public key was refused")]
    BadKey,
    #[error("a signature does not match")]
    BadSignature,
    #[error("the value is too long")]
    TooLong,
    #[error("the content is malformed")]
    Malformed,
    #[error("the system gave no random numbers")]
    Random,
    #[error("this envelope was already finished or discarded")]
    AlreadyFinished,
    #[error("sealing failed")]
    Internal,
}

impl From<SealError> for SecretSealFfiError {
    fn from(error: SealError) -> Self {
        match error {
            SealError::Unsupported => Self::Unsupported,
            SealError::WrongHost => Self::WrongHost,
            SealError::WrongRequest => Self::WrongRequest,
            SealError::Expired => Self::Expired,
            SealError::LifetimeTooLong => Self::LifetimeTooLong,
            SealError::BadKey => Self::BadKey,
            SealError::BadSignature => Self::BadSignature,
            SealError::TooLong => Self::TooLong,
            SealError::Malformed => Self::Malformed,
            SealError::Random => Self::Random,
            SealError::Decrypt | SealError::SigningRefused => Self::Internal,
        }
    }
}

fn guard<T>(f: impl FnOnce() -> Result<T, SecretSealFfiError>) -> Result<T, SecretSealFfiError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(SecretSealFfiError::Internal))
}

fn field<const N: usize>(text: &str) -> Result<[u8; N], SecretSealFfiError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(SecretSealFfiError::Malformed)
}

/// The offer as it came, and the request as this phone shows it to the person.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct SecretOfferCheck {
    /// The offer object of the open_secret_intake reply.
    pub offer_json: String,
    /// Pen node id from this phone's pin of the machine. Never from the offer, a machine list or a hub.
    pub pinned_node_id: String,
    pub thread_id: String,
    pub request_id: String,
    pub kind: String,
    pub delivery: Option<String>,
    pub canonical_origin: Option<String>,
    pub now_ms: i64,
}

/// An offer that passed every check. Only this can seal.
#[derive(uniffi::Object)]
pub struct VerifiedSecretOffer {
    wire: SecretEnvelopeMeta,
    offer: VerifiedOffer,
}

#[uniffi::export]
pub fn verify_secret_offer(
    check: SecretOfferCheck,
) -> Result<Arc<VerifiedSecretOffer>, SecretSealFfiError> {
    guard(|| {
        let wire: SecretIntakeOffer =
            serde_json::from_str(&check.offer_json).map_err(|_| SecretSealFfiError::Malformed)?;
        let meta = &wire.meta;
        let offer = Offer {
            meta: Meta {
                version: meta.version,
                suite: meta.suite.clone(),
                host_id: meta.host_id.clone(),
                thread_id: meta.thread_id.as_str().to_owned(),
                request_id: meta.request_id.as_str().to_owned(),
                kind: meta.kind.as_str().to_owned(),
                delivery: meta.delivery.as_ref().map(|d| d.as_str().to_owned()),
                canonical_origin: meta.canonical_origin.clone(),
                expires_at: meta.expires_at,
                intake_pub: field(&meta.intake_pub)?,
            },
            host_sign_pub: field(&wire.host_sign_pub)?,
            host_sig: field(&wire.host_sig)?,
        };
        let offer = secret_seal::verify_offer(
            offer,
            &Expected {
                host_id: &check.pinned_node_id,
                thread_id: &check.thread_id,
                request_id: &check.request_id,
                kind: &check.kind,
                delivery: check.delivery.as_deref(),
                canonical_origin: check.canonical_origin.as_deref(),
                now_ms: check.now_ms,
            },
        )?;
        Ok(Arc::new(VerifiedSecretOffer {
            wire: wire.meta,
            offer,
        }))
    })
}

#[uniffi::export]
impl VerifiedSecretOffer {
    /// Unix milliseconds.
    pub fn expires_at_ms(&self) -> i64 {
        self.wire.expires_at
    }

    /// Encrypts now. `device_id` is this phone's id at the machine it is connected to.
    pub fn prepare(
        &self,
        device_id: String,
        device_sign_pub: Vec<u8>,
        plain: &[u8],
    ) -> Result<Arc<PreparedSecretEnvelope>, SecretSealFfiError> {
        guard(|| {
            let sign_pub = <[u8; 32]>::try_from(device_sign_pub.as_slice())
                .map_err(|_| SecretSealFfiError::BadKey)?;
            let prepared = secret_seal::prepare(&self.offer, &device_id, &sign_pub, plain)?;
            Ok(self.prepared(prepared))
        })
    }
}

impl VerifiedSecretOffer {
    fn prepared(&self, envelope: PreparedEnvelope) -> Arc<PreparedSecretEnvelope> {
        Arc::new(PreparedSecretEnvelope {
            wire: self.wire.clone(),
            to_sign: envelope.bytes_to_sign().to_vec(),
            envelope: Mutex::new(Some(envelope)),
        })
    }
}

/// A sealed value that still needs the phone's signature.
#[derive(uniffi::Object)]
pub struct PreparedSecretEnvelope {
    wire: SecretEnvelopeMeta,
    to_sign: Vec<u8>,
    envelope: Mutex<Option<PreparedEnvelope>>,
}

#[uniffi::export]
impl PreparedSecretEnvelope {
    pub fn bytes_to_sign(&self) -> Vec<u8> {
        self.to_sign.clone()
    }

    /// Checks the signature and the expiry, and returns the envelope object for answer_secret_envelope. It works once.
    pub fn finish(&self, signature: Vec<u8>, now_ms: i64) -> Result<String, SecretSealFfiError> {
        guard(|| {
            let prepared = self.take().ok_or(SecretSealFfiError::AlreadyFinished)?;
            let signature = <[u8; 64]>::try_from(signature.as_slice())
                .map_err(|_| SecretSealFfiError::BadSignature)?;
            let envelope = prepared.finish(signature, now_ms)?;
            serde_json::to_string(&to_wire(&self.wire, &envelope))
                .map_err(|_| SecretSealFfiError::Internal)
        })
    }

    /// The person cancelled the prompt.
    pub fn discard(&self) {
        drop(self.take());
    }
}

impl PreparedSecretEnvelope {
    fn take(&self) -> Option<PreparedEnvelope> {
        self.envelope
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

fn to_wire(meta: &SecretEnvelopeMeta, envelope: &Envelope) -> SealedSecretEnvelope {
    SealedSecretEnvelope {
        meta: meta.clone(),
        device_id: envelope.device_id.clone(),
        device_key_id: URL_SAFE_NO_PAD.encode(envelope.device_key_id),
        ephemeral_pub: URL_SAFE_NO_PAD.encode(envelope.ephemeral_pub),
        nonce: URL_SAFE_NO_PAD.encode(envelope.nonce),
        ciphertext: URL_SAFE_NO_PAD.encode(&envelope.ciphertext),
        device_sig: URL_SAFE_NO_PAD.encode(envelope.device_sig),
    }
}

/// A secret request (`secret` of request.opened) with the saved items of the open_secret_intake reply, as JSON: label,
/// reason, itemKind, origin, vaultChoices and cardSummary. Nothing for text that is not such a request.
#[uniffi::export]
pub fn project_secret_request_json(
    secret_json: String,
    intake_json: Option<String>,
) -> Option<String> {
    std::panic::catch_unwind(|| {
        let secret = project_request_secret(&secret_json, intake_json.as_deref())?;
        serde_json::to_string(&secret).ok()
    })
    .unwrap_or_default()
}

/// How this phone came to know a machine's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MachinePinProvenance {
    /// The camera scanned the code on the machine's screen, and pairing completed.
    DirectPaired,
    /// A person compared six digits on both screens.
    SasVerified,
    /// The account named the keys. This never counts as checked.
    AccountAdded,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MachinePin {
    pub environment_id: String,
    pub node_id: String,
    pub noise_pub_b64: String,
    pub provenance: MachinePinProvenance,
}

/// A paired machine as this phone has it now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MachineRecordKeys {
    pub environment_id: String,
    pub node_id: String,
    pub noise_pub_b64: String,
}

/// Whether a value may be sealed for `target`, reached through `hub` when there is one. A hub is never sealed for as if it
/// were the target.
#[uniffi::export]
pub fn machine_pin_is_valid(
    pin: MachinePin,
    target: MachineRecordKeys,
    hub: Option<MachineRecordKeys>,
) -> bool {
    let known = matches!(
        pin.provenance,
        MachinePinProvenance::DirectPaired | MachinePinProvenance::SasVerified
    );
    let complete = [&pin.environment_id, &pin.node_id, &pin.noise_pub_b64]
        .iter()
        .all(|part| !part.is_empty());
    let same = pin.environment_id == target.environment_id
        && pin.node_id == target.node_id
        && pin.noise_pub_b64 == target.noise_pub_b64;
    let is_hub = hub.is_some_and(|hub| {
        hub.environment_id == target.environment_id
            || hub.node_id == target.node_id
            || hub.noise_pub_b64 == target.noise_pub_b64
    });
    known && complete && same && !is_hub
}

/// Why a check of a machine stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum MachineCheckFfiError {
    #[error("this is another machine than the saved one")]
    OtherMachine,
    #[error("the machine changed its number")]
    BadCommit,
    #[error("the check took too long")]
    Expired,
    #[error("the content is malformed")]
    Malformed,
    #[error("the system gave no random numbers")]
    Random,
    #[error("the check failed")]
    Internal,
}

impl From<CheckError> for MachineCheckFfiError {
    fn from(error: CheckError) -> Self {
        match error {
            CheckError::OtherMachine => Self::OtherMachine,
            CheckError::BadCommit => Self::BadCommit,
            CheckError::Malformed => Self::Malformed,
            CheckError::Random => Self::Random,
        }
    }
}

/// The host's answer to the start of a check.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MachineCheckOpening {
    pub run_id: String,
    pub host_sign_pub_b64: String,
    pub host_noise_pub_b64: String,
    pub commit_b64: String,
}

/// The phone's side of one check. The keys to pin are fixed when it starts.
#[derive(uniffi::Object)]
pub struct MachineCheckRun {
    run: PhoneRun,
    saved: MachineRecordKeys,
    started_ms: i64,
}

fn check_guard<T>(
    f: impl FnOnce() -> Result<T, MachineCheckFfiError>,
) -> Result<T, MachineCheckFfiError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(MachineCheckFfiError::Internal))
}

fn check_field(text: &str) -> Result<[u8; 32], MachineCheckFfiError> {
    field(text).map_err(|_| MachineCheckFfiError::Malformed)
}

/// `session_noise_pub_b64` is the key of the connection in use. It must be the saved one too.
#[uniffi::export]
pub fn start_machine_check(
    opening: MachineCheckOpening,
    saved: MachineRecordKeys,
    session_noise_pub_b64: String,
    phone_noise_pub_b64: String,
    now_ms: i64,
) -> Result<Arc<MachineCheckRun>, MachineCheckFfiError> {
    check_guard(|| {
        let saved_noise = check_field(&saved.noise_pub_b64)?;
        if check_field(&session_noise_pub_b64)? != saved_noise {
            return Err(MachineCheckFfiError::OtherMachine);
        }
        let run = PhoneRun::accept(
            Opening {
                run_id: opening.run_id,
                keys: MachineKeys {
                    sign_pub: check_field(&opening.host_sign_pub_b64)?,
                    noise_pub: check_field(&opening.host_noise_pub_b64)?,
                },
                commit: check_field(&opening.commit_b64)?,
            },
            &saved.node_id,
            &saved_noise,
            check_field(&phone_noise_pub_b64)?,
        )?;
        Ok(Arc::new(MachineCheckRun {
            run,
            saved,
            started_ms: now_ms,
        }))
    })
}

#[uniffi::export]
impl MachineCheckRun {
    pub fn run_id(&self) -> String {
        self.run.run_id().to_owned()
    }

    /// This phone's number, for the host.
    pub fn phone_nonce_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.run.nonce())
    }

    /// The six digits to compare.
    pub fn code(
        &self,
        host_nonce_b64: String,
        now_ms: i64,
    ) -> Result<String, MachineCheckFfiError> {
        check_guard(|| {
            self.in_time(now_ms)?;
            Ok(self.run.reveal(&check_field(&host_nonce_b64)?)?)
        })
    }

    /// The pin, after the person said that the digits match.
    pub fn confirmed(
        &self,
        host_nonce_b64: String,
        now_ms: i64,
    ) -> Result<MachinePin, MachineCheckFfiError> {
        self.code(host_nonce_b64, now_ms)?;
        Ok(MachinePin {
            environment_id: self.saved.environment_id.clone(),
            node_id: self.saved.node_id.clone(),
            noise_pub_b64: self.saved.noise_pub_b64.clone(),
            provenance: MachinePinProvenance::SasVerified,
        })
    }
}

impl MachineCheckRun {
    /// A clock that was set back ends the run as well.
    fn in_time(&self, now_ms: i64) -> Result<(), MachineCheckFfiError> {
        let age = now_ms.saturating_sub(self.started_ms);
        if (0..=MACHINE_CHECK_TTL_MS).contains(&age) {
            Ok(())
        } else {
            Err(MachineCheckFfiError::Expired)
        }
    }
}

/// The Pen node id of a signing key, for the comparison with a scanned code.
pub fn pen_node_id_of_sign_pub(sign_pub: Vec<u8>) -> Option<String> {
    <[u8; 32]>::try_from(sign_pub.as_slice())
        .ok()
        .map(|key| node_id(&key))
}

#[cfg(test)]
#[path = "secret_seal_ffi_tests.rs"]
mod tests;
