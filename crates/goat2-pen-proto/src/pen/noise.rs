//! Pen 2 Noise handshakes (`Noise_IK_25519_ChaChaPoly_BLAKE2s`, `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`),
//! ML-KEM-768 hybrid key exchange (v1.14), negotiated 65536 rekeying, explained refusals (v1.8/v1.15),
//! and invite/pairing key derivations.

mod cipher;
mod handshake;
mod kdf;
mod payload;

use crate::pen::identity::IdentityError;
use crate::pen::wire::close_code;
use thiserror::Error;

pub use cipher::CipherState;
pub use handshake::{
    InitiatorHandshake, NoiseSession, PendingInitiatorSession, PendingResponderSession,
    ResponderHandshake,
};
pub(crate) use kdf::hkdf_sha256;
pub use kdf::{
    derive_hybrid_keys, invite_id, join_psk, pair_code, pair_sas, prologue, service_invite_id,
    service_psk,
};
pub use payload::{
    ClientCredential, ConflictingCredentials, SessionPayload, encode_payload_line,
    encode_payload_with_offer, parse_explained_refusal, parse_pq_accept, parse_rekey_interval,
    validate_json_line,
};

pub const KIND_SESSION: u8 = 0x01;
pub const KIND_JOIN: u8 = 0x03;
pub const KIND_ACCOUNT: u8 = 0x04;

pub const MAX_PLAINTEXT: usize = 65_519;
pub const MAX_FIRST_MESSAGE: usize = 4_096;
pub const MAX_PAYLOAD: usize = 2_048;
pub const LEGACY_REKEY_INTERVAL: u64 = 1 << 20;
pub const NEGOTIATED_REKEY_INTERVAL: u64 = 1 << 16;

pub const PQ_KEM_NAME: &str = "mlkem768";
pub const MLKEM768_EK_LEN: usize = 1184;
pub const MLKEM768_CT_LEN: usize = 1088;

pub const REFUSED_UNLISTED: &str = "unlisted";
pub const REFUSED_UNREGISTERED: &str = "unregistered";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PqMode {
    Prefer,
    Require,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoiseError {
    #[error("noise: invalid session kind 0x{0:02x}")]
    InvalidKind(u8),
    #[error("noise: message 1 exceeds 4096 bytes")]
    Message1TooLarge,
    #[error("noise: handshake payload exceeds 2048 bytes")]
    PayloadTooLarge,
    #[error("noise: payload is not a valid single JSON line")]
    MalformedPayload,
    #[error("noise: message 2 did not verify")]
    BadMessage2,
    #[error("noise: PQ_REQUIRED: peer answered classically")]
    PqRequired,
    #[error("noise: peer refused key (4401): {reason}")]
    ExplainedRefusal { reason: String },
    #[error("noise: record exceeds 65519 bytes")]
    RecordTooLarge,
    #[error("noise: nonce exhausted")]
    NonceExhausted,
    #[error("noise: AEAD crypto error")]
    Crypto,
    #[error("noise: key confirmation record must be empty")]
    NonEmptyConfirmation,
    #[error("noise: invalid ML-KEM-768 key or ciphertext")]
    InvalidMlKem,
    #[error("noise: identity error: {0}")]
    Identity(#[from] IdentityError),
}

impl NoiseError {
    pub fn close_code(&self) -> u16 {
        match self {
            Self::ExplainedRefusal { .. } => close_code::NOT_ADMITTED,
            _ => close_code::CRYPTO,
        }
    }
}
