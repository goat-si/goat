//! OS passkey backend trait, native macOS/Windows/Linux backends, and fail-closed validation.
//!
//! Passkey assertions and registrations always require explicit user presence, validate
//! WebAuthn relying-party/origin scoping strictly, and fail closed against the immutable
//! identity-provider and payment host blocklist. All credential material, challenges,
//! authenticator payloads, and user identifiers are redacted from `Debug` and error outputs.

use std::fmt;
use std::net::IpAddr;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(unix)]
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::blocked_hosts::{
    BLOCKED_HOST_CODE, BlockedActionKind, HostAccessDecision, HumanHandoffSignal,
    evaluate_passkey_rp_id, evaluate_url,
};
#[cfg(unix)]
use super::blocked_hosts::{BlockedHostCategory, NEEDS_HUMAN_STATUS};
#[cfg(unix)]
use super::redact;

mod backends;
mod linux;
#[cfg(target_os = "linux")]
mod linux_fido2;
#[cfg(target_os = "linux")]
mod linux_portal;
#[cfg(unix)]
mod unix_bridge;
mod validate;
mod windows;
#[cfg(target_os = "windows")]
mod windows_ffi;

pub use self::backends::*;
pub use self::linux::*;
#[cfg(target_os = "linux")]
pub use self::linux_fido2::NativeLinuxPasskeyDriver;
#[cfg(unix)]
pub use self::unix_bridge::*;
pub use self::validate::*;
pub use self::windows::*;
#[cfg(target_os = "windows")]
pub use self::windows_ffi::NativeWindowsWebAuthnDriver;

/// Wire protocol version for the native macOS AuthenticationServices passkey bridge.
pub const MAC_PASSKEY_BRIDGE_VERSION: u32 = 1;

/// Environment variable naming the local Unix domain socket served by the Desktop macOS passkey bridge.
pub const PASSKEY_BRIDGE_SOCKET_ENV: &str = "GOAT2_PASSKEY_BRIDGE_SOCKET";

/// Environment variable carrying the per-session bearer token for the Desktop macOS passkey bridge.
pub const PASSKEY_BRIDGE_TOKEN_ENV: &str = "GOAT2_PASSKEY_BRIDGE_TOKEN";

/// Environment variable naming an optional unpackaged native macOS passkey helper override.
pub const PASSKEY_HELPER_ENV: &str = "GOAT2_PASSKEY_HELPER";

#[cfg(unix)]
#[derive(Clone)]
struct CapturedPasskeyBridgeEnv {
    socket_path: Option<PathBuf>,
    auth_token: Option<String>,
}

#[cfg(unix)]
static CAPTURED_PASSKEY_BRIDGE_ENV: OnceLock<CapturedPasskeyBridgeEnv> = OnceLock::new();

#[cfg(unix)]
fn parse_passkey_bridge_env<F>(lookup: F) -> CapturedPasskeyBridgeEnv
where
    F: Fn(&str) -> Option<String>,
{
    let socket_path = lookup(PASSKEY_BRIDGE_SOCKET_ENV)
        .map(|raw| raw.trim().to_owned())
        .filter(|raw| !raw.is_empty())
        .map(PathBuf::from);
    let auth_token = lookup(PASSKEY_BRIDGE_TOKEN_ENV)
        .map(|raw| raw.trim().to_owned())
        .filter(|raw| !raw.is_empty());
    CapturedPasskeyBridgeEnv {
        socket_path,
        auth_token,
    }
}

/// Capture `GOAT2_PASSKEY_BRIDGE_SOCKET` and `GOAT2_PASSKEY_BRIDGE_TOKEN` into process-local
/// memory once and immediately scrub them (plus `GOAT2_PASSKEY_HELPER`) from the process
/// environment so spawned agent or terminal child processes can never inherit them.
///
/// Must be called once during single-threaded host startup before creating the Tokio runtime or
/// spawning any worker/child threads.
pub fn capture_and_scrub_passkey_bridge_env() {
    #[cfg(unix)]
    let _ = CAPTURED_PASSKEY_BRIDGE_ENV
        .get_or_init(|| parse_passkey_bridge_env(|name| std::env::var(name).ok()));

    // SAFETY: called once during single-threaded host startup in `main()` before spawning the
    // Tokio runtime, worker threads, or child processes.
    unsafe {
        std::env::remove_var(PASSKEY_BRIDGE_SOCKET_ENV);
        std::env::remove_var(PASSKEY_BRIDGE_TOKEN_ENV);
        std::env::remove_var(PASSKEY_HELPER_ENV);
    }
}

/// Maximum accepted response frame size from the local passkey bridge (64 KiB).
pub const MAX_PASSKEY_BRIDGE_MESSAGE_BYTES: usize = 64 * 1024;

/// Maximum decoded byte length accepted for WebAuthn authenticator response blobs.
const MAX_RESPONSE_BLOB_BYTES: usize = 32 * 1024;

/// Maximum character length of a sanitized bridge error detail string.
#[cfg(unix)]
const MAX_BRIDGE_DETAIL_CHARS: usize = 240;

/// Minimum decoded byte length of a WebAuthn challenge.
pub const MIN_CHALLENGE_BYTES: usize = 16;

/// Maximum decoded byte length of a WebAuthn challenge.
pub const MAX_CHALLENGE_BYTES: usize = 1024;

/// Minimum allowed passkey ceremony timeout in milliseconds.
pub const MIN_TIMEOUT_MS: u32 = 5_000;

/// Maximum allowed passkey ceremony timeout in milliseconds.
pub const MAX_TIMEOUT_MS: u32 = 300_000;

/// Maximum number of credential descriptors accepted in `allow_credential_ids_b64url`.
pub const MAX_ALLOW_CREDENTIALS: usize = 64;

/// Maximum decoded byte length of a credential identifier.
pub const MAX_CREDENTIAL_ID_BYTES: usize = 1024;

/// Maximum decoded byte length of a WebAuthn user handle.
pub const MAX_USER_ID_BYTES: usize = 64;

/// Maximum UTF-16 code-unit length for display/account text fields.
pub const MAX_TEXT_UTF16_UNITS: usize = 256;

const REDACTED: &str = "<redacted>";

/// Host operating system classification for passkey support reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasskeyPlatform {
    MacOs,
    Windows,
    Linux,
    Unsupported,
}

impl PasskeyPlatform {
    /// Detect the compile-time target platform.
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Unsupported
        }
    }
}

/// Capability and readiness snapshot for a [`PasskeyBackend`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyBackendStatus {
    pub available: bool,
    pub platform: PasskeyPlatform,
    pub supports_assertion: bool,
    pub supports_registration: bool,
    pub requires_user_presence: bool,
    pub unavailable_reason: Option<String>,
}

/// WebAuthn user-verification preference for passkey ceremonies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserVerificationRequirement {
    #[default]
    Required,
    Preferred,
    Discouraged,
}

/// WebAuthn discoverable credential (resident key) preference for registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResidentKeyRequirement {
    Required,
    #[default]
    Preferred,
    Discouraged,
}

/// WebAuthn attestation conveyance preference for registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttestationConveyance {
    #[default]
    None,
    Indirect,
    Direct,
}

/// Request to perform a platform passkey assertion (sign-in) ceremony.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyAssertionRequest {
    pub rp_id: String,
    pub origin: String,
    pub challenge_b64url: String,
    #[serde(default)]
    pub allow_credential_ids_b64url: Vec<String>,
    #[serde(default)]
    pub user_verification: UserVerificationRequirement,
    pub timeout_ms: u32,
}

impl fmt::Debug for PasskeyAssertionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasskeyAssertionRequest")
            .field("rp_id", &self.rp_id)
            .field("origin", &self.origin)
            .field("challenge_b64url", &REDACTED)
            .field("allow_credential_ids_b64url", &REDACTED)
            .field(
                "allow_credential_count",
                &self.allow_credential_ids_b64url.len(),
            )
            .field("user_verification", &self.user_verification)
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

/// Request to register a new platform passkey credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyRegistrationRequest {
    pub rp_id: String,
    pub rp_name: String,
    pub origin: String,
    pub challenge_b64url: String,
    pub user_id_b64url: String,
    pub user_name: String,
    pub user_display_name: String,
    #[serde(default)]
    pub resident_key: ResidentKeyRequirement,
    #[serde(default)]
    pub user_verification: UserVerificationRequirement,
    #[serde(default)]
    pub attestation: AttestationConveyance,
    pub timeout_ms: u32,
}

impl fmt::Debug for PasskeyRegistrationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasskeyRegistrationRequest")
            .field("rp_id", &self.rp_id)
            .field("rp_name", &self.rp_name)
            .field("origin", &self.origin)
            .field("challenge_b64url", &REDACTED)
            .field("user_id_b64url", &REDACTED)
            .field("user_name", &REDACTED)
            .field("user_display_name", &REDACTED)
            .field("resident_key", &self.resident_key)
            .field("user_verification", &self.user_verification)
            .field("attestation", &self.attestation)
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

/// Authenticator response returned after a successful passkey assertion.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyAssertionResponse {
    pub credential_id_b64url: String,
    pub client_data_json_b64url: String,
    pub authenticator_data_b64url: String,
    pub signature_b64url: String,
    pub user_handle_b64url: Option<String>,
}

impl fmt::Debug for PasskeyAssertionResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasskeyAssertionResponse")
            .field("credential_id_b64url", &REDACTED)
            .field("client_data_json_b64url", &REDACTED)
            .field("authenticator_data_b64url", &REDACTED)
            .field("signature_b64url", &REDACTED)
            .field(
                "user_handle_b64url",
                &self.user_handle_b64url.as_ref().map(|_| REDACTED),
            )
            .finish()
    }
}

/// Authenticator response returned after a successful passkey registration.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyRegistrationResponse {
    pub credential_id_b64url: String,
    pub client_data_json_b64url: String,
    pub attestation_object_b64url: String,
    #[serde(default)]
    pub transports: Vec<String>,
}

impl fmt::Debug for PasskeyRegistrationResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasskeyRegistrationResponse")
            .field("credential_id_b64url", &REDACTED)
            .field("client_data_json_b64url", &REDACTED)
            .field("attestation_object_b64url", &REDACTED)
            .field("transports", &self.transports)
            .finish()
    }
}

/// Value-free error returned by passkey validation and backend operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasskeyError {
    #[error("passkey backend is not supported on {platform:?}: {detail}")]
    UnsupportedPlatform {
        platform: PasskeyPlatform,
        detail: String,
    },
    #[error("native passkey bridge is unavailable: {detail}")]
    BridgeUnavailable { detail: String },
    #[error("passkey operation requires interactive user presence")]
    HumanPresenceRequired,
    #[error("passkey operation was cancelled by the user")]
    UserCancelled,
    #[error("passkey operation timed out")]
    TimedOut,
    #[error("invalid passkey request: {reason}")]
    InvalidRequest { reason: &'static str },
    #[error("passkey origin does not match the relying party identifier")]
    OriginRpIdMismatch,
    #[error("passkey origin is blocked for automation: {signal}")]
    BlockedOrigin { signal: HumanHandoffSignal },
    #[error("no matching passkey credential was found")]
    CredentialNotFound,
    #[error("passkey backend internal error ({code})")]
    Internal { code: &'static str },
}

impl PasskeyError {
    /// Returns `true` when the failure requires human intervention or handoff.
    pub fn needs_human(&self) -> bool {
        matches!(
            self,
            Self::HumanPresenceRequired
                | Self::UserCancelled
                | Self::TimedOut
                | Self::BlockedOrigin { .. }
        )
    }

    /// Stable machine-readable error code for structured logs and wire envelopes.
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedPlatform { .. } => "unsupported_platform",
            Self::BridgeUnavailable { .. } => "bridge_unavailable",
            Self::HumanPresenceRequired => "human_presence_required",
            Self::UserCancelled => "user_cancelled",
            Self::TimedOut => "timed_out",
            Self::InvalidRequest { .. } => "invalid_request",
            Self::OriginRpIdMismatch => "origin_rp_id_mismatch",
            Self::BlockedOrigin { .. } => BLOCKED_HOST_CODE,
            Self::CredentialNotFound => "credential_not_found",
            Self::Internal { code } => code,
        }
    }
}

/// Abstract OS passkey backend implemented by platform bridges or safe fallbacks.
#[async_trait]
pub trait PasskeyBackend: Send + Sync {
    fn status(&self) -> PasskeyBackendStatus;

    async fn assert(
        &self,
        request: PasskeyAssertionRequest,
    ) -> Result<PasskeyAssertionResponse, PasskeyError>;

    async fn register(
        &self,
        request: PasskeyRegistrationRequest,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError>;
}

/// Wire request sent across the native macOS `AuthenticationServices` bridge
/// (`ASAuthorizationPlatformPublicKeyCredentialProvider`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum MacPasskeyBridgeRequest {
    Assert {
        version: u32,
        request: PasskeyAssertionRequest,
    },
    Register {
        version: u32,
        request: PasskeyRegistrationRequest,
    },
}

impl fmt::Debug for MacPasskeyBridgeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Assert { version, request } => f
                .debug_struct("MacPasskeyBridgeRequest::Assert")
                .field("version", version)
                .field("request", request)
                .finish(),
            Self::Register { version, request } => f
                .debug_struct("MacPasskeyBridgeRequest::Register")
                .field("version", version)
                .field("request", request)
                .finish(),
        }
    }
}

/// Wire response returned by the native macOS `AuthenticationServices` bridge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum MacPasskeyBridgeResponse {
    Assertion {
        version: u32,
        response: PasskeyAssertionResponse,
    },
    Registration {
        version: u32,
        response: PasskeyRegistrationResponse,
    },
}

impl fmt::Debug for MacPasskeyBridgeResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Assertion { version, response } => f
                .debug_struct("MacPasskeyBridgeResponse::Assertion")
                .field("version", version)
                .field("response", response)
                .finish(),
            Self::Registration { version, response } => f
                .debug_struct("MacPasskeyBridgeResponse::Registration")
                .field("version", version)
                .field("response", response)
                .finish(),
        }
    }
}

/// Authenticated newline-delimited JSON request envelope sent over the local macOS passkey
/// bridge Unix domain socket.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPasskeyBridgeWireRequest {
    pub version: u32,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    pub payload: MacPasskeyBridgeRequest,
}

impl fmt::Debug for MacPasskeyBridgeWireRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacPasskeyBridgeWireRequest")
            .field("version", &self.version)
            .field("request_id", &self.request_id)
            .field("auth_token", &self.auth_token.as_ref().map(|_| REDACTED))
            .field("payload", &self.payload)
            .finish()
    }
}

/// Value-free error payload returned by the local macOS passkey bridge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPasskeyBridgeWireError {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl fmt::Debug for MacPasskeyBridgeWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacPasskeyBridgeWireError")
            .field("code", &self.code)
            .field("detail", &self.detail.as_ref().map(|_| REDACTED))
            .finish()
    }
}

/// Newline-delimited JSON response envelope returned by the local macOS passkey bridge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MacPasskeyBridgeWireResponse {
    Ok {
        version: u32,
        #[serde(rename = "requestId")]
        request_id: String,
        payload: MacPasskeyBridgeResponse,
    },
    Error {
        version: u32,
        #[serde(default, rename = "requestId")]
        request_id: Option<String>,
        error: MacPasskeyBridgeWireError,
    },
}

impl fmt::Debug for MacPasskeyBridgeWireResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ok {
                version,
                request_id,
                payload,
            } => f
                .debug_struct("MacPasskeyBridgeWireResponse::Ok")
                .field("version", version)
                .field("request_id", request_id)
                .field("payload", payload)
                .finish(),
            Self::Error {
                version,
                request_id,
                error,
            } => f
                .debug_struct("MacPasskeyBridgeWireResponse::Error")
                .field("version", version)
                .field("request_id", request_id)
                .field("error", error)
                .finish(),
        }
    }
}

/// Low-level transport contract connecting [`PasskeyBackendMac`] to native macOS
/// `AuthenticationServices` (`ASAuthorizationPlatformPublicKeyCredentialProvider`).
#[async_trait]
pub trait MacPasskeyBridge: Send + Sync {
    fn is_ready(&self) -> bool;

    /// Non-blocking readiness check used by async backend calls so probing never blocks a Tokio
    /// worker thread. Defaults to [`Self::is_ready`] for lightweight in-memory/mock bridges.
    async fn is_ready_async(&self) -> bool {
        self.is_ready()
    }

    async fn invoke(
        &self,
        request: MacPasskeyBridgeRequest,
    ) -> Result<MacPasskeyBridgeResponse, PasskeyError>;
}

#[cfg(test)]
mod linux_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod windows_tests;
