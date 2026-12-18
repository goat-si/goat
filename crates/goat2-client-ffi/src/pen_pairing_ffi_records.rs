//! The pairing group's UniFFI records and its one error type (part of `pen_pairing_ffi`).

use super::codes;
use crate::pen_transport_ffi::{PenChannel, PenPqMode};

// ---- Records ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenPairingConfig {
    pub channel: PenChannel,
    pub pq_mode: PenPqMode,
    /// Production: true (the channel's compiled relay allowlist and fallbacks).
    pub enforce_relay_allowlist: bool,
    /// Tests only: loopback direct dials and plain `http` loopback login, push and relay origins. False in the app.
    pub allow_loopback: bool,
}

/// The production configuration of the release channel.
#[uniffi::export]
pub fn default_pen_pairing_config() -> PenPairingConfig {
    PenPairingConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        enforce_relay_allowlist: true,
        allow_loopback: false,
    }
}

/// One dial to a machine (the Go bridge's `NodeOptions`). `local_noise_key_b64` is the phone's private key.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenServiceDial {
    pub node_id: String,
    pub remote_noise_pub_b64: String,
    pub local_noise_key_b64: String,
    pub relays: Vec<String>,
    pub direct: Vec<String>,
    /// `goat2` when empty.
    pub service: String,
    /// 1..=120000.
    pub timeout_ms: u64,
}

impl std::fmt::Debug for PenServiceDial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenServiceDial")
            .field("node_id", &self.node_id)
            .field("relays", &self.relays.len())
            .field("direct", &self.direct.len())
            .field("service", &self.service)
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}

/// An open pairing stream (the Go bridge's `pair` answer). `Debug` names the stream only.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenPairingOpened {
    pub pairing_id: String,
    pub code: String,
    pub sas_b64: String,
    pub handshake_hash_b64: String,
}

/// One answer on a pairing stream. `Debug` shows the status and the body's length only.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenPairingResponse {
    pub status: u16,
    pub body: String,
}

impl std::fmt::Debug for PenPairingOpened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenPairingOpened")
            .field("pairing_id", &self.pairing_id)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PenPairingResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenPairingResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// A phone identity derived from its noise key (`pen/internal/phoneoracle/identity.go` `IdentityFromNoiseKey`). `noise_key_b64` is set only
/// for a newly made identity.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenPhoneIdentity {
    pub node_id: String,
    pub noise_pub_b64: String,
    pub sign_pub_b64: String,
    pub noise_key_b64: Option<String>,
}

impl std::fmt::Debug for PenPhoneIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenPhoneIdentity")
            .field("node_id", &self.node_id)
            .field("noise_pub_b64", &self.noise_pub_b64)
            .finish_non_exhaustive()
    }
}

/// A push registration (the Go bridge's `registerPushDevice` answer).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenPushRegistered {
    pub device_id: String,
    pub status_code: u16,
    pub registered: bool,
    pub registered_at_ms: i64,
}

/// The one error of this surface: `code` is the JS error code, `detail` the JS message, a constant text (for a dial failure it
/// starts with the code, like the Go bridge's).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenServiceError {
    #[error("{code}: {detail}")]
    Failed { code: String, detail: String },
}

impl PenServiceError {
    pub(super) fn new(code: &str, message: impl Into<String>) -> Self {
        Self::Failed {
            code: code.to_owned(),
            detail: message.into(),
        }
    }

    /// The JS error code.
    pub fn code(&self) -> &str {
        match self {
            Self::Failed { code, .. } => code,
        }
    }

    /// The constant message.
    pub fn message(&self) -> &str {
        match self {
            Self::Failed { detail, .. } => detail,
        }
    }
}

pub(super) fn invalid(what: &'static str) -> PenServiceError {
    PenServiceError::new(codes::INVALID_ARGUMENT, format!("invalid {what}"))
}

pub(super) fn shut_down() -> PenServiceError {
    PenServiceError::new(codes::RS_SHUT_DOWN, "the pairing service has shut down")
}

pub(super) fn fault(what: &'static str) -> PenServiceError {
    PenServiceError::new(codes::RS_FAULT, what)
}
