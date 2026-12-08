//! OS passkey backend trait, native macOS bridge contract, and non-macOS fallback.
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

/// Validate a [`PasskeyAssertionRequest`] before invoking any platform bridge.
#[allow(clippy::result_large_err)]
pub fn validate_assertion_request(request: &PasskeyAssertionRequest) -> Result<(), PasskeyError> {
    validate_rp_id(&request.rp_id)?;
    validate_origin_and_policy(&request.origin, &request.rp_id)?;
    validate_b64url_bounds(
        &request.challenge_b64url,
        MIN_CHALLENGE_BYTES,
        MAX_CHALLENGE_BYTES,
        "challenge_b64url must be valid unpadded base64url decoding to 16..=1024 bytes",
    )?;
    validate_timeout(request.timeout_ms)?;

    if request.allow_credential_ids_b64url.len() > MAX_ALLOW_CREDENTIALS {
        return Err(PasskeyError::InvalidRequest {
            reason: "allow_credential_ids_b64url exceeds maximum of 64 entries",
        });
    }
    for credential_id in &request.allow_credential_ids_b64url {
        validate_b64url_bounds(
            credential_id,
            1,
            MAX_CREDENTIAL_ID_BYTES,
            "allow_credential_ids_b64url entries must be valid unpadded base64url decoding to 1..=1024 bytes",
        )?;
    }

    Ok(())
}

/// Validate a [`PasskeyRegistrationRequest`] before invoking any platform bridge.
#[allow(clippy::result_large_err)]
pub fn validate_registration_request(
    request: &PasskeyRegistrationRequest,
) -> Result<(), PasskeyError> {
    validate_rp_id(&request.rp_id)?;
    validate_origin_and_policy(&request.origin, &request.rp_id)?;
    validate_b64url_bounds(
        &request.challenge_b64url,
        MIN_CHALLENGE_BYTES,
        MAX_CHALLENGE_BYTES,
        "challenge_b64url must be valid unpadded base64url decoding to 16..=1024 bytes",
    )?;
    validate_timeout(request.timeout_ms)?;
    validate_text_field(
        &request.rp_name,
        "rp_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_text_field(
        &request.user_name,
        "user_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_text_field(
        &request.user_display_name,
        "user_display_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_b64url_bounds(
        &request.user_id_b64url,
        1,
        MAX_USER_ID_BYTES,
        "user_id_b64url must be valid unpadded base64url decoding to 1..=64 bytes",
    )?;

    Ok(())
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

/// Bounded timeout for non-blocking async Unix socket liveness probes.
#[cfg(unix)]
const SOCKET_PROBE_TIMEOUT: Duration = Duration::from_millis(250);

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

/// Concrete macOS passkey bridge communicating with the Desktop shell's local Unix domain socket
/// (`GOAT2_PASSKEY_BRIDGE_SOCKET`) using newline-delimited JSON authenticated by a per-session
/// bearer token (`GOAT2_PASSKEY_BRIDGE_TOKEN`).
#[cfg(unix)]
#[derive(Clone)]
pub struct UnixSocketMacPasskeyBridge {
    socket_path: Option<PathBuf>,
    auth_token: Option<String>,
    max_response_bytes: usize,
}

#[cfg(unix)]
impl fmt::Debug for UnixSocketMacPasskeyBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnixSocketMacPasskeyBridge")
            .field("configured", &self.socket_path.is_some())
            .field("has_auth_token", &self.auth_token.is_some())
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

#[cfg(unix)]
impl UnixSocketMacPasskeyBridge {
    /// Create a bridge targeting an explicit local Unix domain socket path and optional bearer token.
    pub fn new(socket_path: PathBuf, auth_token: Option<String>) -> Self {
        let normalized_token = auth_token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());
        Self {
            socket_path: Some(socket_path),
            auth_token: normalized_token,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Create an unconfigured Unix-socket bridge that fails closed until configured.
    pub fn unconfigured() -> Self {
        Self {
            socket_path: None,
            auth_token: None,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Read socket path and optional bearer token from the startup-captured environment (if
    /// [`capture_and_scrub_passkey_bridge_env`] ran), falling back to `GOAT2_PASSKEY_BRIDGE_SOCKET`
    /// and `GOAT2_PASSKEY_BRIDGE_TOKEN` for standalone library callers and tests.
    pub fn from_env() -> Self {
        if let Some(captured) = CAPTURED_PASSKEY_BRIDGE_ENV.get() {
            return Self {
                socket_path: captured.socket_path.clone(),
                auth_token: captured.auth_token.clone(),
                max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
            };
        }
        Self::from_env_lookup(|name| std::env::var(name).ok())
    }

    /// Testable constructor using an injectable environment lookup function.
    pub fn from_env_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let captured = parse_passkey_bridge_env(lookup);
        Self {
            socket_path: captured.socket_path,
            auth_token: captured.auth_token,
            max_response_bytes: MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
        }
    }

    /// Override the maximum accepted wire response frame size in bytes.
    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes.max(1);
        self
    }

    /// Configured socket path, if any.
    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    #[allow(clippy::result_large_err)]
    fn verify_socket_security(path: &Path) -> Result<(), PasskeyError> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        let meta =
            std::fs::symlink_metadata(path).map_err(|_| PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is missing or inaccessible".to_owned(),
            })?;
        if !meta.file_type().is_socket() {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge path is not a Unix domain socket".to_owned(),
            });
        }
        let current_uid = unsafe { libc::geteuid() };
        if meta.uid() != current_uid {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is not owned by the current user".to_owned(),
            });
        }
        let mode = meta.mode() & 0o777;
        if (mode & 0o077) != 0 {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket has unsafe group or world permissions"
                    .to_owned(),
            });
        }
        Ok(())
    }

    /// Non-blocking `AF_UNIX` `connect(2)` probe using `O_NONBLOCK` so a stalled peer or full
    /// listen backlog never blocks the caller thread.
    fn connect_unix_nonblocking(path: &Path) -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;

        struct FdGuard(libc::c_int);
        impl Drop for FdGuard {
            fn drop(&mut self) {
                // SAFETY: `self.0` is an open file descriptor owned exclusively by `FdGuard`.
                unsafe {
                    libc::close(self.0);
                }
            }
        }

        let path_bytes = path.as_os_str().as_bytes();
        // SAFETY: `sockaddr_un` is a plain C struct where all-zero is valid.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if path_bytes.is_empty()
            || path_bytes.contains(&0)
            || path_bytes.len() >= addr.sun_path.len()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid unix socket path",
            ));
        }

        // SAFETY: creating an AF_UNIX stream socket takes no pointers.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _guard = FdGuard(fd);

        // SAFETY: `fd` is a valid open socket owned by `_guard`.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: setting `O_NONBLOCK` before `connect(2)` guarantees the call returns immediately.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: best-effort `FD_CLOEXEC` so the short-lived probe fd cannot leak across exec.
        let _ = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };

        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (dst, &src) in addr.sun_path.iter_mut().zip(path_bytes.iter()) {
            *dst = src as libc::c_char;
        }
        let sun_path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
        let addr_len = (sun_path_offset + path_bytes.len() + 1) as libc::socklen_t;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        {
            addr.sun_len = addr_len as u8;
        }

        // SAFETY: `addr` is initialized with `addr_len` bytes covering `sun_family` and NUL-terminated `sun_path`.
        let rc = unsafe { libc::connect(fd, (&raw const addr).cast::<libc::sockaddr>(), addr_len) };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINPROGRESS)
            || err.kind() == std::io::ErrorKind::WouldBlock
        {
            return Ok(());
        }
        Err(err)
    }

    fn probe_socket_live(path: &Path) -> bool {
        if Self::verify_socket_security(path).is_err() {
            return false;
        }
        Self::connect_unix_nonblocking(path).is_ok()
    }

    #[allow(clippy::result_large_err)]
    async fn verify_socket_security_async(path: PathBuf) -> Result<(), PasskeyError> {
        tokio::task::spawn_blocking(move || Self::verify_socket_security(&path))
            .await
            .map_err(|_| PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket security check was interrupted".to_owned(),
            })?
    }

    async fn probe_socket_live_async(path: PathBuf) -> bool {
        if Self::verify_socket_security_async(path.clone())
            .await
            .is_err()
        {
            return false;
        }
        match tokio::time::timeout(SOCKET_PROBE_TIMEOUT, tokio::net::UnixStream::connect(&path))
            .await
        {
            Ok(Ok(_stream)) => true,
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::WouldBlock => true,
            Ok(Err(_)) | Err(_) => false,
        }
    }
}

#[cfg(unix)]
#[async_trait]
impl MacPasskeyBridge for UnixSocketMacPasskeyBridge {
    fn is_ready(&self) -> bool {
        self.socket_path
            .as_deref()
            .is_some_and(Self::probe_socket_live)
    }

    async fn is_ready_async(&self) -> bool {
        let Some(path) = self.socket_path.clone() else {
            return false;
        };
        Self::probe_socket_live_async(path).await
    }

    async fn invoke(
        &self,
        request: MacPasskeyBridgeRequest,
    ) -> Result<MacPasskeyBridgeResponse, PasskeyError> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixStream;

        let Some(path) = self.socket_path.as_deref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge socket is not configured".to_owned(),
            });
        };
        Self::verify_socket_security_async(path.to_path_buf()).await?;

        let (request_rp_id, request_origin) = match &request {
            MacPasskeyBridgeRequest::Assert { request, .. } => {
                (request.rp_id.clone(), request.origin.clone())
            }
            MacPasskeyBridgeRequest::Register { request, .. } => {
                (request.rp_id.clone(), request.origin.clone())
            }
        };

        let request_id = uuid::Uuid::new_v4().to_string();
        let envelope = MacPasskeyBridgeWireRequest {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id: request_id.clone(),
            auth_token: self.auth_token.clone(),
            payload: request,
        };
        let mut encoded = serde_json::to_vec(&envelope).map_err(|_| PasskeyError::Internal {
            code: "bridge_serialize_failed",
        })?;
        encoded.push(b'\n');

        let stream = UnixStream::connect(path)
            .await
            .map_err(|err| map_connect_io_error(&err))?;
        let peer_cred = stream
            .peer_cred()
            .map_err(|_| PasskeyError::BridgeUnavailable {
                detail: "could not verify macOS passkey bridge peer credentials".to_owned(),
            })?;
        // SAFETY: geteuid has no arguments and no side effects.
        let current_uid = unsafe { libc::geteuid() };
        verify_peer_uid(peer_cred.uid(), current_uid)?;
        let (reader_half, mut writer_half) = stream.into_split();

        writer_half
            .write_all(&encoded)
            .await
            .map_err(|err| map_transport_io_error(&err))?;
        writer_half
            .flush()
            .await
            .map_err(|err| map_transport_io_error(&err))?;

        let max_bytes = self.max_response_bytes;
        let mut bounded_reader = BufReader::new(reader_half.take((max_bytes + 1) as u64));
        let mut line_buf = Vec::new();
        let bytes_read = bounded_reader
            .read_until(b'\n', &mut line_buf)
            .await
            .map_err(|err| map_transport_io_error(&err))?;

        if bytes_read == 0 {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS passkey bridge closed the connection without a response".to_owned(),
            });
        }
        if line_buf.len() > max_bytes || !line_buf.ends_with(b"\n") {
            return Err(PasskeyError::Internal {
                code: "bridge_response_too_large",
            });
        }

        let wire_response: MacPasskeyBridgeWireResponse = serde_json::from_slice(&line_buf)
            .map_err(|_| PasskeyError::Internal {
                code: "bridge_invalid_response",
            })?;

        match wire_response {
            MacPasskeyBridgeWireResponse::Error {
                version,
                request_id: resp_id,
                error,
            } => {
                if version != MAC_PASSKEY_BRIDGE_VERSION {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                if let Some(id) = resp_id.as_deref()
                    && !id.is_empty()
                    && id != request_id
                {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                Err(map_bridge_wire_error(
                    &error,
                    &request_rp_id,
                    &request_origin,
                ))
            }
            MacPasskeyBridgeWireResponse::Ok {
                version,
                request_id: resp_id,
                payload,
            } => {
                if version != MAC_PASSKEY_BRIDGE_VERSION || resp_id != request_id {
                    return Err(PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    });
                }
                match &payload {
                    MacPasskeyBridgeResponse::Assertion { version, response } => {
                        if *version != MAC_PASSKEY_BRIDGE_VERSION {
                            return Err(PasskeyError::Internal {
                                code: "bridge_protocol_mismatch",
                            });
                        }
                        validate_assertion_response(response)?;
                    }
                    MacPasskeyBridgeResponse::Registration { version, response } => {
                        if *version != MAC_PASSKEY_BRIDGE_VERSION {
                            return Err(PasskeyError::Internal {
                                code: "bridge_protocol_mismatch",
                            });
                        }
                        validate_registration_response(response)?;
                    }
                }
                Ok(payload)
            }
        }
    }
}

#[cfg(unix)]
#[allow(clippy::result_large_err)]
fn verify_peer_uid(peer_uid: u32, current_uid: u32) -> Result<(), PasskeyError> {
    if peer_uid != current_uid {
        return Err(PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge peer is not owned by the current user".to_owned(),
        });
    }
    Ok(())
}

#[cfg(unix)]
fn map_connect_io_error(err: &std::io::Error) -> PasskeyError {
    match err.kind() {
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::PermissionDenied => PasskeyError::BridgeUnavailable {
            detail: "could not connect to local macOS passkey bridge socket".to_owned(),
        },
        _ => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge socket connection failed".to_owned(),
        },
    }
}

#[cfg(unix)]
fn map_transport_io_error(err: &std::io::Error) -> PasskeyError {
    match err.kind() {
        std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::UnexpectedEof => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge disconnected during ceremony".to_owned(),
        },
        std::io::ErrorKind::TimedOut => PasskeyError::TimedOut,
        _ => PasskeyError::Internal {
            code: "bridge_io_error",
        },
    }
}

#[cfg(unix)]
fn strip_ansi_and_markup_once(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        // 8-bit C1 CSI sequence (U+009B ... [@-~]).
        if ch == '\u{9b}' {
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        // 8-bit C1 string sequences: DCS (0x90), SOS (0x98), OSC (0x9D), PM (0x9E), APC (0x9F).
        if matches!(ch, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}') {
            while let Some(next) = chars.next() {
                if next == '\u{07}' || next == '\u{9c}' {
                    break;
                }
                if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        if ch == '<' {
            let mut lookahead = chars.clone();
            let mut closed = false;
            for next in lookahead.by_ref() {
                if next == '<' {
                    break;
                }
                if next == '>' {
                    closed = true;
                    break;
                }
            }
            if closed {
                chars = lookahead;
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[cfg(unix)]
fn strip_ansi_and_markup(input: &str) -> Option<String> {
    let mut current = strip_ansi_and_markup_once(input);
    let mut converged = false;
    for _ in 0..8 {
        let next = strip_ansi_and_markup_once(&current);
        if next == current {
            converged = true;
            break;
        }
        current = next;
    }
    // Fail closed when markup did not converge or left stray/unclosed angle brackets.
    if !converged || current.contains('<') || current.contains('>') {
        return None;
    }
    Some(current)
}

#[cfg(unix)]
fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

#[cfg(unix)]
fn sanitize_bridge_detail(raw: Option<&str>, fallback: &str) -> String {
    let Some(detail) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback.to_owned();
    };
    let Some(stripped) = strip_ansi_and_markup(detail) else {
        return fallback.to_owned();
    };
    let without_controls: String = stripped
        .chars()
        .filter(|c| !c.is_control() && !is_invisible_format_char(*c))
        .collect();
    let redacted = redact::redact_diagnostic(&without_controls);
    let cleaned: String = redacted.chars().take(MAX_BRIDGE_DETAIL_CHARS).collect();
    if cleaned.trim().is_empty() {
        fallback.to_owned()
    } else {
        cleaned.trim().to_owned()
    }
}

#[cfg(unix)]
fn map_bridge_wire_error(
    error: &MacPasskeyBridgeWireError,
    rp_id: &str,
    origin: &str,
) -> PasskeyError {
    match error.code.as_str() {
        "user_cancelled" => PasskeyError::UserCancelled,
        "timed_out" => PasskeyError::TimedOut,
        "human_presence_required" => PasskeyError::HumanPresenceRequired,
        "credential_not_found" => PasskeyError::CredentialNotFound,
        "origin_rp_id_mismatch" => PasskeyError::OriginRpIdMismatch,
        "invalid_request" => PasskeyError::InvalidRequest {
            reason: "passkey bridge rejected request as invalid",
        },
        "blocked_origin" | "blocked_host" => {
            if let HostAccessDecision::Blocked(signal) =
                evaluate_url(origin, BlockedActionKind::PasskeyAssertion)
            {
                return PasskeyError::BlockedOrigin { signal };
            }
            if let HostAccessDecision::Blocked(signal) = evaluate_passkey_rp_id(rp_id) {
                return PasskeyError::BlockedOrigin { signal };
            }
            PasskeyError::BlockedOrigin {
                signal: HumanHandoffSignal {
                    status: NEEDS_HUMAN_STATUS.to_owned(),
                    code: BLOCKED_HOST_CODE.to_owned(),
                    category: BlockedHostCategory::IdentityProvider,
                    action: BlockedActionKind::PasskeyAssertion,
                    matched_rule: rp_id.to_owned(),
                    origin: Some(origin.to_owned()),
                    reason:
                        "Passkey origin is blocked by the native bridge; human handoff is required."
                            .to_owned(),
                },
            }
        }
        "bridge_unavailable" => PasskeyError::BridgeUnavailable {
            detail: sanitize_bridge_detail(
                error.detail.as_deref(),
                "macOS AuthenticationServices bridge is unavailable",
            ),
        },
        "unauthorized" | "auth_failed" => PasskeyError::BridgeUnavailable {
            detail: "macOS passkey bridge authentication failed".to_owned(),
        },
        "unsupported_platform" => PasskeyError::UnsupportedPlatform {
            platform: PasskeyPlatform::current(),
            detail: sanitize_bridge_detail(
                error.detail.as_deref(),
                "native passkey bridge is unsupported on this platform",
            ),
        },
        "bridge_protocol_mismatch" | "protocol_mismatch" => PasskeyError::Internal {
            code: "bridge_protocol_mismatch",
        },
        _ => PasskeyError::Internal {
            code: "bridge_error",
        },
    }
}

/// Validate a [`PasskeyAssertionResponse`] returned by a platform bridge.
#[allow(clippy::result_large_err)]
pub fn validate_assertion_response(
    response: &PasskeyAssertionResponse,
) -> Result<(), PasskeyError> {
    validate_response_b64url(&response.credential_id_b64url, MAX_CREDENTIAL_ID_BYTES)?;
    validate_response_b64url(&response.client_data_json_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.authenticator_data_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.signature_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    if let Some(ref user_handle) = response.user_handle_b64url {
        validate_response_b64url(user_handle, MAX_USER_ID_BYTES)?;
    }
    Ok(())
}

/// Validate a [`PasskeyRegistrationResponse`] returned by a platform bridge.
#[allow(clippy::result_large_err)]
pub fn validate_registration_response(
    response: &PasskeyRegistrationResponse,
) -> Result<(), PasskeyError> {
    validate_response_b64url(&response.credential_id_b64url, MAX_CREDENTIAL_ID_BYTES)?;
    validate_response_b64url(&response.client_data_json_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.attestation_object_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_response_b64url(encoded: &str, max_bytes: usize) -> Result<(), PasskeyError> {
    if encoded.is_empty() {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    if decoded.is_empty() || decoded.len() > max_bytes {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    Ok(())
}

/// macOS passkey backend backed by an optional [`MacPasskeyBridge`].
pub struct PasskeyBackendMac {
    bridge: Option<Arc<dyn MacPasskeyBridge>>,
}

impl fmt::Debug for PasskeyBackendMac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ready = self.bridge.as_ref().is_some_and(|bridge| bridge.is_ready());
        f.debug_struct("PasskeyBackendMac")
            .field("configured", &self.bridge.is_some())
            .field("ready", &ready)
            .finish()
    }
}

impl PasskeyBackendMac {
    /// Construct an unconfigured macOS backend that fails closed with `BridgeUnavailable`.
    pub fn unconfigured() -> Self {
        Self { bridge: None }
    }

    /// Construct a macOS backend connected to a native `AuthenticationServices` bridge.
    pub fn with_bridge(bridge: Arc<dyn MacPasskeyBridge>) -> Self {
        Self {
            bridge: Some(bridge),
        }
    }

    async fn ready_bridge_async(&self) -> Result<&Arc<dyn MacPasskeyBridge>, PasskeyError> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS AuthenticationServices bridge is not configured".to_owned(),
            });
        };
        if !bridge.is_ready_async().await {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS AuthenticationServices bridge is not ready".to_owned(),
            });
        }
        Ok(bridge)
    }
}

/// Outer transport slack added to `request.timeout_ms` on the host side (matching GOAT 1's 5 s
/// margin and covering Electron's 1.5 s SIGTERM grace + 2 s post-SIGKILL cleanup window) so the
/// Electron bridge and native helper expire first and return a structured `timed_out` frame
/// instead of observing an early client socket disconnect (`user_cancelled`).
const BRIDGE_TIMEOUT_SLACK_MS: u64 = 5_000;

#[async_trait]
impl PasskeyBackend for PasskeyBackendMac {
    fn status(&self) -> PasskeyBackendStatus {
        match self.bridge.as_ref() {
            None => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::MacOs,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some(
                    "macOS AuthenticationServices bridge is not configured".to_owned(),
                ),
            },
            Some(bridge) if !bridge.is_ready() => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::MacOs,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some(
                    "macOS AuthenticationServices bridge is not ready".to_owned(),
                ),
            },
            Some(_) => PasskeyBackendStatus {
                available: true,
                platform: PasskeyPlatform::MacOs,
                supports_assertion: true,
                supports_registration: true,
                requires_user_presence: true,
                unavailable_reason: None,
            },
        }
    }

    async fn assert(
        &self,
        request: PasskeyAssertionRequest,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        validate_assertion_request(&request)?;
        let bridge = self.ready_bridge_async().await?;
        let timeout = Duration::from_millis(
            u64::from(request.timeout_ms).saturating_add(BRIDGE_TIMEOUT_SLACK_MS),
        );
        let wire_request = MacPasskeyBridgeRequest::Assert {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request,
        };
        let wire_response = tokio::time::timeout(timeout, bridge.invoke(wire_request))
            .await
            .map_err(|_| PasskeyError::TimedOut)??;

        match wire_response {
            MacPasskeyBridgeResponse::Assertion { version, response }
                if version == MAC_PASSKEY_BRIDGE_VERSION =>
            {
                validate_assertion_response(&response)?;
                Ok(response)
            }
            _ => Err(PasskeyError::Internal {
                code: "bridge_protocol_mismatch",
            }),
        }
    }

    async fn register(
        &self,
        request: PasskeyRegistrationRequest,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        validate_registration_request(&request)?;
        let bridge = self.ready_bridge_async().await?;
        let timeout = Duration::from_millis(
            u64::from(request.timeout_ms).saturating_add(BRIDGE_TIMEOUT_SLACK_MS),
        );
        let wire_request = MacPasskeyBridgeRequest::Register {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request,
        };
        let wire_response = tokio::time::timeout(timeout, bridge.invoke(wire_request))
            .await
            .map_err(|_| PasskeyError::TimedOut)??;

        match wire_response {
            MacPasskeyBridgeResponse::Registration { version, response }
                if version == MAC_PASSKEY_BRIDGE_VERSION =>
            {
                validate_registration_response(&response)?;
                Ok(response)
            }
            _ => Err(PasskeyError::Internal {
                code: "bridge_protocol_mismatch",
            }),
        }
    }
}

/// Safe fail-closed passkey backend for platforms without native passkey bridge support.
#[derive(Debug, Clone)]
pub struct UnsupportedPasskeyBackend {
    platform: PasskeyPlatform,
    reason: String,
}

impl UnsupportedPasskeyBackend {
    pub fn new(platform: PasskeyPlatform, reason: impl Into<String>) -> Self {
        Self {
            platform,
            reason: reason.into(),
        }
    }

    pub fn for_current_platform() -> Self {
        let platform = PasskeyPlatform::current();
        let reason = match platform {
            PasskeyPlatform::Linux => {
                "native OS passkey backend is not available on Linux".to_owned()
            }
            PasskeyPlatform::Windows => {
                "native OS passkey backend is not configured on Windows".to_owned()
            }
            PasskeyPlatform::MacOs => {
                "native OS passkey backend is disabled on this host".to_owned()
            }
            PasskeyPlatform::Unsupported => {
                "native OS passkey backend is not supported on this platform".to_owned()
            }
        };
        Self { platform, reason }
    }
}

#[async_trait]
impl PasskeyBackend for UnsupportedPasskeyBackend {
    fn status(&self) -> PasskeyBackendStatus {
        PasskeyBackendStatus {
            available: false,
            platform: self.platform,
            supports_assertion: false,
            supports_registration: false,
            requires_user_presence: true,
            unavailable_reason: Some(self.reason.clone()),
        }
    }

    async fn assert(
        &self,
        _request: PasskeyAssertionRequest,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        Err(PasskeyError::UnsupportedPlatform {
            platform: self.platform,
            detail: self.reason.clone(),
        })
    }

    async fn register(
        &self,
        _request: PasskeyRegistrationRequest,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        Err(PasskeyError::UnsupportedPlatform {
            platform: self.platform,
            detail: self.reason.clone(),
        })
    }
}

/// Construct the default fail-closed passkey backend for the current operating system.
pub fn default_passkey_backend() -> Arc<dyn PasskeyBackend> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(PasskeyBackendMac::with_bridge(Arc::new(
            UnixSocketMacPasskeyBridge::from_env(),
        )))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(UnsupportedPasskeyBackend::for_current_platform())
    }
}

#[allow(clippy::result_large_err)]
fn validate_rp_id(rp_id: &str) -> Result<(), PasskeyError> {
    if rp_id.is_empty() || rp_id.len() > 253 {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must be a non-empty hostname of at most 253 bytes",
        });
    }
    if rp_id.starts_with('.') || rp_id.ends_with('.') {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not start or end with a dot",
        });
    }
    if !rp_id
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.'))
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must contain only lowercase ASCII hostname characters",
        });
    }
    if rp_id.parse::<IpAddr>().is_ok() {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be an IP address",
        });
    }

    if rp_id == "localhost" {
        return Ok(());
    }
    if rp_id.ends_with(".localhost") {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a localhost subdomain",
        });
    }

    let labels: Vec<&str> = rp_id.split('.').collect();
    if labels.len() < 2 {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must include at least one dot",
        });
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(PasskeyError::InvalidRequest {
                reason: "rp_id contains an invalid hostname label",
            });
        }
    }
    let Some(tld) = labels.last() else {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must include a valid top-level domain",
        });
    };
    if !tld.bytes().any(|b| b.is_ascii_alphabetic()) {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a numeric IP address",
        });
    }

    if super::public_suffix::is_public_suffix(rp_id) {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a public suffix",
        });
    }

    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_origin_and_policy(origin: &str, rp_id: &str) -> Result<(), PasskeyError> {
    if origin.is_empty() || origin.trim() != origin {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must be a non-empty trimmed https URL",
        });
    }

    if origin.contains(['?', '#', '\\']) {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }
    let after_scheme = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .ok_or(PasskeyError::InvalidRequest {
            reason: "origin must use http or https",
        })?;
    if after_scheme
        .find('/')
        .is_some_and(|index| index != after_scheme.len() - 1)
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }
    let url = Url::parse(origin).map_err(|_| PasskeyError::InvalidRequest {
        reason: "origin must be a valid URL",
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.path() != "/" && !url.path().is_empty())
        || url.port() == Some(0)
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }

    let Some(Host::Domain(domain)) = url.host() else {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a domain name",
        });
    };
    let origin_host = domain.to_ascii_lowercase();
    if origin_host.is_empty()
        || origin_host.ends_with('.')
        || origin_host.ends_with(".localhost")
        || origin_host.parse::<IpAddr>().is_ok()
        || (url.scheme() == "http" && origin_host != "localhost")
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a canonical domain without trailing dots",
        });
    }

    let matches_rp = origin_host == rp_id
        || (rp_id != "localhost"
            && origin_host.len() > rp_id.len()
            && origin_host.ends_with(rp_id)
            && origin_host.as_bytes()[origin_host.len() - rp_id.len() - 1] == b'.');
    if !matches_rp {
        return Err(PasskeyError::OriginRpIdMismatch);
    }

    if let HostAccessDecision::Blocked(signal) =
        evaluate_url(origin, BlockedActionKind::PasskeyAssertion)
    {
        return Err(PasskeyError::BlockedOrigin { signal });
    }

    if let HostAccessDecision::Blocked(signal) = evaluate_passkey_rp_id(rp_id) {
        return Err(PasskeyError::BlockedOrigin { signal });
    }

    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_b64url_bounds(
    encoded: &str,
    min_bytes: usize,
    max_bytes: usize,
    reason: &'static str,
) -> Result<(), PasskeyError> {
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| PasskeyError::InvalidRequest { reason })?;
    if !(min_bytes..=max_bytes).contains(&decoded.len()) {
        return Err(PasskeyError::InvalidRequest { reason });
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_timeout(timeout_ms: u32) -> Result<(), PasskeyError> {
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(PasskeyError::InvalidRequest {
            reason: "timeout_ms must be between 5000 and 300000",
        });
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_text_field(value: &str, reason: &'static str) -> Result<(), PasskeyError> {
    if value.trim().is_empty() || value.encode_utf16().count() > MAX_TEXT_UTF16_UNITS {
        return Err(PasskeyError::InvalidRequest { reason });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::blocked_hosts::{BlockedHostCategory, NEEDS_HUMAN_STATUS};

    #[test]
    fn rp_and_origin_psl_policy() {
        for (rp, origin) in [
            ("com", "https://com"),
            ("co.uk", "https://app.co.uk"),
            ("org.uk", "https://org.uk"),
            ("github.io", "https://user.github.io"),
            ("pages.dev", "https://pages.dev"),
            ("foo.ck", "https://foo.ck"),
            ("127.0.0.1", "https://127.0.0.1"),
            ("::1", "https://[::1]"),
            ("192.168.1.5", "https://192.168.1.5"),
            ("app.localhost", "http://app.localhost:3000"),
        ] {
            assert!(
                matches!(validate_rp_id(rp), Err(PasskeyError::InvalidRequest { .. })),
                "{rp} {origin}"
            );
        }
        for (rp, origin) in [
            ("www.ck", "https://www.ck"),
            ("localhost", "http://localhost:3000"),
            ("localhost", "https://localhost"),
            ("example.com", "https://app.example.com"),
            ("example.co.uk", "https://sub.example.co.uk"),
            ("user.github.io", "https://user.github.io"),
        ] {
            assert!(validate_rp_id(rp).is_ok(), "{rp}");
            assert!(
                validate_origin_and_policy(origin, rp).is_ok(),
                "{rp} {origin}"
            );
        }
        for (rp, origin) in [
            ("example.com", "https://evil-example.com"),
            ("a.example.com", "https://b.example.com"),
            ("sub.example.com", "https://example.com"),
            ("localhost", "https://example.com"),
        ] {
            assert!(
                matches!(
                    validate_origin_and_policy(origin, rp),
                    Err(PasskeyError::OriginRpIdMismatch)
                ),
                "{rp} {origin}"
            );
        }
        for origin in [
            "https://app.localhost",
            "http://example.com",
            "https://example.com/a/..",
            "https://127.0.0.1",
            "https://[::1]",
            "https://192.168.1.5",
        ] {
            assert!(
                matches!(
                    validate_origin_and_policy(origin, "localhost"),
                    Err(PasskeyError::InvalidRequest { .. })
                ),
                "{origin}"
            );
        }

        // End-to-end request validation must refuse public suffixes and accept localhost/normal cases.
        let mut psl_assert = sample_assertion_request();
        psl_assert.rp_id = "co.uk".to_owned();
        psl_assert.origin = "https://app.co.uk".to_owned();
        assert!(matches!(
            validate_assertion_request(&psl_assert),
            Err(PasskeyError::InvalidRequest { .. })
        ));
        let mut priv_reg = sample_registration_request();
        priv_reg.rp_id = "github.io".to_owned();
        priv_reg.origin = "https://user.github.io".to_owned();
        assert!(matches!(
            validate_registration_request(&priv_reg),
            Err(PasskeyError::InvalidRequest { .. })
        ));
        let mut local_assert = sample_assertion_request();
        local_assert.rp_id = "localhost".to_owned();
        local_assert.origin = "http://localhost:3000".to_owned();
        assert!(validate_assertion_request(&local_assert).is_ok());
    }

    fn sample_challenge() -> String {
        URL_SAFE_NO_PAD.encode([0x42u8; 32])
    }

    fn sample_assertion_request() -> PasskeyAssertionRequest {
        PasskeyAssertionRequest {
            rp_id: "example.com".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: sample_challenge(),
            allow_credential_ids_b64url: vec![URL_SAFE_NO_PAD.encode([0x11u8; 16])],
            user_verification: UserVerificationRequirement::Required,
            timeout_ms: 30_000,
        }
    }

    fn sample_registration_request() -> PasskeyRegistrationRequest {
        PasskeyRegistrationRequest {
            rp_id: "example.com".to_owned(),
            rp_name: "Example Corp".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: sample_challenge(),
            user_id_b64url: URL_SAFE_NO_PAD.encode([0x77u8; 16]),
            user_name: "alice@example.com".to_owned(),
            user_display_name: "Alice Example".to_owned(),
            resident_key: ResidentKeyRequirement::Preferred,
            user_verification: UserVerificationRequirement::Required,
            attestation: AttestationConveyance::None,
            timeout_ms: 30_000,
        }
    }

    enum MockBehavior {
        Success,
        UserCancelled,
        SlowTimeout,
        MismatchedVariant,
        MismatchedVersion,
        NotReady,
    }

    struct MockMacBridge {
        behavior: MockBehavior,
    }

    #[async_trait]
    impl MacPasskeyBridge for MockMacBridge {
        fn is_ready(&self) -> bool {
            !matches!(self.behavior, MockBehavior::NotReady)
        }

        async fn invoke(
            &self,
            request: MacPasskeyBridgeRequest,
        ) -> Result<MacPasskeyBridgeResponse, PasskeyError> {
            match self.behavior {
                MockBehavior::NotReady => Err(PasskeyError::BridgeUnavailable {
                    detail: "not ready".to_owned(),
                }),
                MockBehavior::UserCancelled => Err(PasskeyError::UserCancelled),
                MockBehavior::SlowTimeout => {
                    tokio::time::sleep(Duration::from_secs(120)).await;
                    unreachable!("timeout should cancel slow bridge call")
                }
                MockBehavior::MismatchedVariant => match request {
                    MacPasskeyBridgeRequest::Assert { .. } => {
                        Ok(MacPasskeyBridgeResponse::Registration {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyRegistrationResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([1u8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{}"),
                                attestation_object_b64url: URL_SAFE_NO_PAD.encode([2u8; 16]),
                                transports: vec!["internal".to_owned()],
                            },
                        })
                    }
                    MacPasskeyBridgeRequest::Register { .. } => {
                        Ok(MacPasskeyBridgeResponse::Assertion {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyAssertionResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([1u8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{}"),
                                authenticator_data_b64url: URL_SAFE_NO_PAD.encode([2u8; 37]),
                                signature_b64url: URL_SAFE_NO_PAD.encode([3u8; 64]),
                                user_handle_b64url: None,
                            },
                        })
                    }
                },
                MockBehavior::MismatchedVersion => Ok(MacPasskeyBridgeResponse::Assertion {
                    version: MAC_PASSKEY_BRIDGE_VERSION + 1,
                    response: PasskeyAssertionResponse {
                        credential_id_b64url: URL_SAFE_NO_PAD.encode([1u8; 16]),
                        client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{}"),
                        authenticator_data_b64url: URL_SAFE_NO_PAD.encode([2u8; 37]),
                        signature_b64url: URL_SAFE_NO_PAD.encode([3u8; 64]),
                        user_handle_b64url: None,
                    },
                }),
                MockBehavior::Success => match request {
                    MacPasskeyBridgeRequest::Assert { version, .. } => {
                        assert_eq!(version, MAC_PASSKEY_BRIDGE_VERSION);
                        Ok(MacPasskeyBridgeResponse::Assertion {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyAssertionResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([0xAAu8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{\"ok\":true}"),
                                authenticator_data_b64url: URL_SAFE_NO_PAD.encode([0xBBu8; 37]),
                                signature_b64url: URL_SAFE_NO_PAD.encode([0xCCu8; 64]),
                                user_handle_b64url: Some(URL_SAFE_NO_PAD.encode([0xDDu8; 16])),
                            },
                        })
                    }
                    MacPasskeyBridgeRequest::Register { version, .. } => {
                        assert_eq!(version, MAC_PASSKEY_BRIDGE_VERSION);
                        Ok(MacPasskeyBridgeResponse::Registration {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyRegistrationResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([0xEEu8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{\"reg\":true}"),
                                attestation_object_b64url: URL_SAFE_NO_PAD.encode([0xFFu8; 48]),
                                transports: vec!["internal".to_owned(), "hybrid".to_owned()],
                            },
                        })
                    }
                },
            }
        }
    }

    #[tokio::test]
    async fn mac_backend_succeeds_for_assertion_and_registration() {
        let backend = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::Success,
        }));
        let status = backend.status();
        assert!(status.available);
        assert_eq!(status.platform, PasskeyPlatform::MacOs);
        assert!(status.supports_assertion);
        assert!(status.supports_registration);
        assert!(status.requires_user_presence);
        assert_eq!(status.unavailable_reason, None);

        let assert_res = backend
            .assert(sample_assertion_request())
            .await
            .expect("assertion should succeed");
        assert!(!assert_res.signature_b64url.is_empty());

        let reg_res = backend
            .register(sample_registration_request())
            .await
            .expect("registration should succeed");
        assert_eq!(reg_res.transports, vec!["internal", "hybrid"]);
    }

    #[tokio::test]
    async fn mac_backend_handles_user_cancellation_unconfigured_and_protocol_mismatch() {
        let cancelled = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::UserCancelled,
        }));
        let err = cancelled
            .assert(sample_assertion_request())
            .await
            .unwrap_err();
        assert_eq!(err, PasskeyError::UserCancelled);
        assert!(err.needs_human());
        assert_eq!(err.code(), "user_cancelled");

        let unconfigured = PasskeyBackendMac::unconfigured();
        assert!(!unconfigured.status().available);
        let err = unconfigured
            .assert(sample_assertion_request())
            .await
            .unwrap_err();
        assert!(matches!(err, PasskeyError::BridgeUnavailable { .. }));
        assert_eq!(err.code(), "bridge_unavailable");

        let not_ready = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::NotReady,
        }));
        assert!(!not_ready.status().available);
        let err = not_ready
            .register(sample_registration_request())
            .await
            .unwrap_err();
        assert!(matches!(err, PasskeyError::BridgeUnavailable { .. }));

        let mismatch_variant = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::MismatchedVariant,
        }));
        let err = mismatch_variant
            .assert(sample_assertion_request())
            .await
            .unwrap_err();
        assert_eq!(
            err,
            PasskeyError::Internal {
                code: "bridge_protocol_mismatch"
            }
        );

        let mismatch_reg = mismatch_variant
            .register(sample_registration_request())
            .await
            .unwrap_err();
        assert_eq!(
            mismatch_reg,
            PasskeyError::Internal {
                code: "bridge_protocol_mismatch"
            }
        );

        let mismatch_ver = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::MismatchedVersion,
        }));
        let err = mismatch_ver
            .assert(sample_assertion_request())
            .await
            .unwrap_err();
        assert_eq!(
            err,
            PasskeyError::Internal {
                code: "bridge_protocol_mismatch"
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn mac_backend_enforces_request_timeout() {
        let backend = PasskeyBackendMac::with_bridge(Arc::new(MockMacBridge {
            behavior: MockBehavior::SlowTimeout,
        }));
        let mut req = sample_assertion_request();
        req.timeout_ms = MIN_TIMEOUT_MS;
        let err = backend.assert(req).await.unwrap_err();
        assert_eq!(err, PasskeyError::TimedOut);
        assert!(err.needs_human());
        assert_eq!(err.code(), "timed_out");
    }

    #[test]
    fn request_validation_rejects_invalid_and_blocked_inputs() {
        // Non-HTTPS origin
        let mut req = sample_assertion_request();
        req.origin = "http://app.example.com".to_owned();
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // Origin / RP ID mismatch (lookalike host)
        let mut req = sample_assertion_request();
        req.origin = "https://evil-example.com".to_owned();
        assert_eq!(
            validate_assertion_request(&req),
            Err(PasskeyError::OriginRpIdMismatch)
        );

        // Single-label RP ID
        let mut req = sample_assertion_request();
        req.rp_id = "com".to_owned();
        req.origin = "https://example.com".to_owned();
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // IP literal RP ID
        let mut req = sample_assertion_request();
        req.rp_id = "127.0.0.1".to_owned();
        req.origin = "https://127.0.0.1".to_owned();
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // Short challenge (< 16 bytes)
        let mut req = sample_assertion_request();
        req.challenge_b64url = URL_SAFE_NO_PAD.encode([0x01u8; 15]);
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // Invalid base64url (padding or standard alphabet)
        let mut req = sample_assertion_request();
        req.challenge_b64url = "not+valid/base64url====".to_owned();
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // Out-of-range timeout
        let mut req = sample_assertion_request();
        req.timeout_ms = MIN_TIMEOUT_MS - 1;
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));
        req.timeout_ms = MAX_TIMEOUT_MS + 1;
        assert!(matches!(
            validate_assertion_request(&req),
            Err(PasskeyError::InvalidRequest { .. })
        ));

        // Blocked IdP origin
        let mut req = sample_assertion_request();
        req.rp_id = "accounts.google.com".to_owned();
        req.origin = "https://accounts.google.com".to_owned();
        let err = validate_assertion_request(&req).unwrap_err();
        assert!(err.needs_human());
        assert_eq!(err.code(), BLOCKED_HOST_CODE);
        let PasskeyError::BlockedOrigin { signal } = err else {
            panic!("expected BlockedOrigin");
        };
        assert_eq!(signal.status, NEEDS_HUMAN_STATUS);
        assert_eq!(signal.category, BlockedHostCategory::IdentityProvider);

        // Blocked payment origin
        let mut req = sample_assertion_request();
        req.rp_id = "stripe.com".to_owned();
        req.origin = "https://checkout.stripe.com".to_owned();
        let err = validate_assertion_request(&req).unwrap_err();
        assert!(err.needs_human());
        let PasskeyError::BlockedOrigin { signal } = err else {
            panic!("expected BlockedOrigin");
        };
        assert_eq!(signal.status, NEEDS_HUMAN_STATUS);
        assert_eq!(signal.category, BlockedHostCategory::PaymentCheckout);

        // Oversized user_id (> 64 bytes) on registration
        let mut reg = sample_registration_request();
        reg.user_id_b64url = URL_SAFE_NO_PAD.encode([0x55u8; 65]);
        assert!(matches!(
            validate_registration_request(&reg),
            Err(PasskeyError::InvalidRequest { .. })
        ));
    }

    #[tokio::test]
    async fn unsupported_backend_fails_closed() {
        let backend = UnsupportedPasskeyBackend::for_current_platform();
        let status = backend.status();
        assert!(!status.available);
        assert!(!status.supports_assertion);
        assert!(!status.supports_registration);
        assert!(status.requires_user_presence);
        assert!(status.unavailable_reason.is_some());

        let assert_err = backend
            .assert(sample_assertion_request())
            .await
            .unwrap_err();
        assert!(matches!(
            assert_err,
            PasskeyError::UnsupportedPlatform { .. }
        ));
        assert_eq!(assert_err.code(), "unsupported_platform");

        let reg_err = backend
            .register(sample_registration_request())
            .await
            .unwrap_err();
        assert!(matches!(reg_err, PasskeyError::UnsupportedPlatform { .. }));

        let default_backend = default_passkey_backend();
        assert!(!default_backend.status().available);
    }

    #[test]
    fn debug_redaction_never_exposes_sensitive_passkey_canaries() {
        let challenge_canary = "CHALLENGE_CANARY_TOKEN_987654321";
        let allow_cred_canary = "ALLOW_CRED_CANARY_TOKEN_11111111";
        let user_id_canary = "USER_ID_CANARY_TOKEN_22222222222";
        let user_name_canary = "secret-user-canary@example.com";
        let user_display_canary = "Secret Display Canary";
        let cred_id_canary = "CRED_ID_CANARY_TOKEN_33333333333";
        let client_data_canary = "CLIENT_DATA_CANARY_TOKEN_4444444";
        let auth_data_canary = "AUTH_DATA_CANARY_TOKEN_555555555";
        let signature_canary = "SIGNATURE_CANARY_TOKEN_666666666";
        let user_handle_canary = "USER_HANDLE_CANARY_TOKEN_7777777";
        let attestation_canary = "ATTESTATION_CANARY_TOKEN_8888888";

        let assert_req = PasskeyAssertionRequest {
            rp_id: "example.com".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: challenge_canary.to_owned(),
            allow_credential_ids_b64url: vec![allow_cred_canary.to_owned()],
            user_verification: UserVerificationRequirement::Required,
            timeout_ms: 30_000,
        };
        let reg_req = PasskeyRegistrationRequest {
            rp_id: "example.com".to_owned(),
            rp_name: "Example".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: challenge_canary.to_owned(),
            user_id_b64url: user_id_canary.to_owned(),
            user_name: user_name_canary.to_owned(),
            user_display_name: user_display_canary.to_owned(),
            resident_key: ResidentKeyRequirement::Required,
            user_verification: UserVerificationRequirement::Required,
            attestation: AttestationConveyance::None,
            timeout_ms: 30_000,
        };
        let assert_res = PasskeyAssertionResponse {
            credential_id_b64url: cred_id_canary.to_owned(),
            client_data_json_b64url: client_data_canary.to_owned(),
            authenticator_data_b64url: auth_data_canary.to_owned(),
            signature_b64url: signature_canary.to_owned(),
            user_handle_b64url: Some(user_handle_canary.to_owned()),
        };
        let reg_res = PasskeyRegistrationResponse {
            credential_id_b64url: cred_id_canary.to_owned(),
            client_data_json_b64url: client_data_canary.to_owned(),
            attestation_object_b64url: attestation_canary.to_owned(),
            transports: vec!["internal".to_owned()],
        };

        let bridge_req_assert = MacPasskeyBridgeRequest::Assert {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request: assert_req.clone(),
        };
        let bridge_req_reg = MacPasskeyBridgeRequest::Register {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request: reg_req.clone(),
        };
        let bridge_res_assert = MacPasskeyBridgeResponse::Assertion {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            response: assert_res.clone(),
        };
        let bridge_res_reg = MacPasskeyBridgeResponse::Registration {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            response: reg_res.clone(),
        };
        let mut invalid_req = assert_req.clone();
        invalid_req.challenge_b64url = format!("!{challenge_canary}!");
        let validation_err = validate_assertion_request(&invalid_req).unwrap_err();

        let rendered_outputs = [
            format!("{assert_req:?}"),
            format!("{reg_req:?}"),
            format!("{assert_res:?}"),
            format!("{reg_res:?}"),
            format!("{bridge_req_assert:?}"),
            format!("{bridge_req_reg:?}"),
            format!("{bridge_res_assert:?}"),
            format!("{bridge_res_reg:?}"),
            format!("{validation_err:?}"),
            format!("{validation_err}"),
        ];

        let all_canaries = [
            challenge_canary,
            allow_cred_canary,
            user_id_canary,
            user_name_canary,
            user_display_canary,
            cred_id_canary,
            client_data_canary,
            auth_data_canary,
            signature_canary,
            user_handle_canary,
            attestation_canary,
        ];

        for rendered in &rendered_outputs {
            for canary in &all_canaries {
                assert!(
                    !rendered.contains(canary),
                    "canary {canary} leaked in output: {rendered}"
                );
            }
        }
    }

    #[test]
    fn parent_domain_rp_id_cannot_bypass_idp_or_payment_blocklist() {
        for (rp_id, origin) in [
            ("google.com", "https://www.google.com"),
            ("apple.com", "https://www.apple.com"),
            ("microsoft.com", "https://www.microsoft.com"),
            ("amazon.com", "https://www.amazon.com"),
            ("shopify.com", "https://shop.shopify.com"),
        ] {
            let mut req = sample_assertion_request();
            req.rp_id = rp_id.to_owned();
            req.origin = origin.to_owned();

            let err = validate_assertion_request(&req).unwrap_err();
            assert!(
                matches!(err, PasskeyError::BlockedOrigin { .. }),
                "expected BlockedOrigin for rp_id={rp_id} origin={origin}, got {err:?}"
            );
            assert!(err.needs_human());

            let mut reg = sample_registration_request();
            reg.rp_id = rp_id.to_owned();
            reg.origin = origin.to_owned();
            let reg_err = validate_registration_request(&reg).unwrap_err();
            assert!(matches!(reg_err, PasskeyError::BlockedOrigin { .. }));
            assert!(reg_err.needs_human());
        }
    }

    #[cfg(unix)]
    mod unix_socket_bridge_tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        fn short_tempdir() -> tempfile::TempDir {
            tempfile::Builder::new()
                .prefix("g2pk-")
                .tempdir_in("/tmp")
                .expect("short tempdir in /tmp")
        }

        fn set_owner_only_permissions(path: &Path) {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600 on socket");
        }

        /// Leave a socket file at `path` with no listener behind it, as a crashed bridge does.
        /// Bound and closed without `listen(2)`: a stream socket that never listened refuses
        /// every `connect(2)`. A `UnixListener` bound and dropped is not enough in this test
        /// binary: a test that spawns a child (the scrub re-exec, `op`, `ps`) between that
        /// bind and the drop hands the child a copy of the listening socket until it execs, and
        /// under load a connect in that window succeeds.
        fn make_stale_socket(path: &Path) {
            use std::os::unix::ffi::OsStrExt;

            let bytes = path.as_os_str().as_bytes();
            // SAFETY: `sockaddr_un` is a plain C struct where all-zero is valid.
            let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            assert!(bytes.len() < addr.sun_path.len(), "socket path too long");
            addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (dst, &src) in addr.sun_path.iter_mut().zip(bytes) {
                *dst = src as libc::c_char;
            }
            let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
            {
                addr.sun_len = len as u8;
            }
            // SAFETY: creating an AF_UNIX stream socket takes no pointers.
            let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
            assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
            // SAFETY: `fd` is the socket created above; `addr` holds `len` initialized bytes.
            let bound = unsafe {
                libc::bind(
                    fd,
                    (&raw const addr).cast::<libc::sockaddr>(),
                    len as libc::socklen_t,
                )
            };
            let bind_error = std::io::Error::last_os_error();
            // SAFETY: `fd` is open and owned here; closed exactly once.
            unsafe { libc::close(fd) };
            assert_eq!(bound, 0, "bind stale socket: {bind_error}");
            set_owner_only_permissions(path);
        }

        async fn spawn_bridge_server<F, Fut>(
            socket_path: PathBuf,
            handler: F,
        ) -> tokio::task::JoinHandle<()>
        where
            F: Fn(MacPasskeyBridgeWireRequest) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = Option<String>> + Send,
        {
            let listener = UnixListener::bind(&socket_path).expect("bind unix listener");
            set_owner_only_permissions(&socket_path);
            let handler = Arc::new(handler);
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move {
                        let (reader_half, mut writer_half) = stream.into_split();
                        let mut reader = BufReader::new(reader_half);
                        let mut line = String::new();
                        match reader.read_line(&mut line).await {
                            Ok(0) | Err(_) => return,
                            Ok(_) => {}
                        }
                        let wire_req: MacPasskeyBridgeWireRequest =
                            serde_json::from_str(&line).expect("valid wire request JSON");
                        if let Some(reply_line) = handler(wire_req).await {
                            let _ = writer_half.write_all(reply_line.as_bytes()).await;
                            let _ = writer_half.flush().await;
                            let _ = writer_half.shutdown().await;
                            let mut eof = [0u8; 1];
                            let _ = tokio::io::AsyncReadExt::read(&mut reader, &mut eof).await;
                        }
                    });
                }
            })
        }

        #[tokio::test]
        async fn unix_socket_bridge_assertion_and_registration_round_trip() {
            let dir = short_tempdir();
            let sock = dir.path().join("pk.sock");
            let expected_token = "session-token-abc123";

            let server = spawn_bridge_server(sock.clone(), move |wire_req| async move {
                assert_eq!(wire_req.version, MAC_PASSKEY_BRIDGE_VERSION);
                assert_eq!(wire_req.auth_token.as_deref(), Some(expected_token));
                let resp = match wire_req.payload {
                    MacPasskeyBridgeRequest::Assert { .. } => MacPasskeyBridgeWireResponse::Ok {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        request_id: wire_req.request_id,
                        payload: MacPasskeyBridgeResponse::Assertion {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyAssertionResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([0x10u8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD
                                    .encode(br#"{"type":"webauthn.get"}"#),
                                authenticator_data_b64url: URL_SAFE_NO_PAD.encode([0x20u8; 37]),
                                signature_b64url: URL_SAFE_NO_PAD.encode([0x30u8; 64]),
                                user_handle_b64url: Some(URL_SAFE_NO_PAD.encode([0x40u8; 16])),
                            },
                        },
                    },
                    MacPasskeyBridgeRequest::Register { .. } => MacPasskeyBridgeWireResponse::Ok {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        request_id: wire_req.request_id,
                        payload: MacPasskeyBridgeResponse::Registration {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            response: PasskeyRegistrationResponse {
                                credential_id_b64url: URL_SAFE_NO_PAD.encode([0x50u8; 16]),
                                client_data_json_b64url: URL_SAFE_NO_PAD
                                    .encode(br#"{"type":"webauthn.create"}"#),
                                attestation_object_b64url: URL_SAFE_NO_PAD.encode([0x60u8; 48]),
                                transports: vec!["internal".to_owned()],
                            },
                        },
                    },
                };
                Some(format!(
                    "{}\n",
                    serde_json::to_string(&resp).expect("serialize wire response")
                ))
            })
            .await;

            let bridge =
                UnixSocketMacPasskeyBridge::new(sock.clone(), Some(expected_token.to_owned()));
            assert!(bridge.is_ready());
            let backend = PasskeyBackendMac::with_bridge(Arc::new(bridge));
            let status = backend.status();
            assert!(status.available);
            assert!(status.supports_assertion);
            assert!(status.supports_registration);
            assert!(status.requires_user_presence);

            let assert_res = backend
                .assert(sample_assertion_request())
                .await
                .expect("assertion over unix socket");
            assert_eq!(
                assert_res.credential_id_b64url,
                URL_SAFE_NO_PAD.encode([0x10u8; 16])
            );

            let reg_res = backend
                .register(sample_registration_request())
                .await
                .expect("registration over unix socket");
            assert_eq!(reg_res.transports, vec!["internal"]);

            server.abort();
        }

        #[tokio::test]
        async fn unix_socket_bridge_maps_auth_and_ceremony_errors_cleanly() {
            type ErrorMatcher = fn(&PasskeyError) -> bool;
            let cases: &[(&str, ErrorMatcher)] = &[
                ("user_cancelled", |e| {
                    *e == PasskeyError::UserCancelled && e.needs_human()
                }),
                ("timed_out", |e| {
                    *e == PasskeyError::TimedOut && e.needs_human()
                }),
                ("human_presence_required", |e| {
                    *e == PasskeyError::HumanPresenceRequired && e.needs_human()
                }),
                ("credential_not_found", |e| {
                    *e == PasskeyError::CredentialNotFound && !e.needs_human()
                }),
                ("origin_rp_id_mismatch", |e| {
                    *e == PasskeyError::OriginRpIdMismatch
                }),
                ("invalid_request", |e| {
                    matches!(e, PasskeyError::InvalidRequest { .. })
                }),
                ("blocked_origin", |e| {
                    matches!(e, PasskeyError::BlockedOrigin { .. }) && e.needs_human()
                }),
                ("unauthorized", |e| {
                    matches!(e, PasskeyError::BridgeUnavailable { .. })
                }),
                ("bridge_unavailable", |e| {
                    matches!(e, PasskeyError::BridgeUnavailable { .. })
                }),
                ("unsupported_platform", |e| {
                    matches!(e, PasskeyError::UnsupportedPlatform { .. })
                }),
                ("protocol_mismatch", |e| {
                    *e == PasskeyError::Internal {
                        code: "bridge_protocol_mismatch",
                    }
                }),
            ];

            for (idx, (code, predicate)) in cases.iter().enumerate() {
                let dir = short_tempdir();
                let sock = dir.path().join(format!("err-{idx}.sock"));
                let error_code = (*code).to_owned();
                let server = spawn_bridge_server(sock.clone(), move |wire_req| {
                    let error_code = error_code.clone();
                    async move {
                        let resp = MacPasskeyBridgeWireResponse::Error {
                            version: MAC_PASSKEY_BRIDGE_VERSION,
                            request_id: Some(wire_req.request_id),
                            error: MacPasskeyBridgeWireError {
                                code: error_code,
                                detail: Some("bridge detail".to_owned()),
                            },
                        };
                        Some(format!(
                            "{}\n",
                            serde_json::to_string(&resp).expect("serialize")
                        ))
                    }
                })
                .await;

                let backend = PasskeyBackendMac::with_bridge(Arc::new(
                    UnixSocketMacPasskeyBridge::new(sock.clone(), Some("tok".to_owned())),
                ));
                let err = backend
                    .assert(sample_assertion_request())
                    .await
                    .expect_err("expected mapped error");
                assert!(
                    predicate(&err),
                    "code={code} mapped to unexpected error: {err:?}"
                );
                server.abort();
            }
        }

        #[tokio::test]
        async fn unix_socket_bridge_rejects_malformed_oversized_and_mismatched_responses() {
            // 1. Malformed JSON response
            let dir = short_tempdir();
            let sock_json = dir.path().join("bad-json.sock");
            let s1 = spawn_bridge_server(sock_json.clone(), |_| async {
                Some("{not valid json\n".to_owned())
            })
            .await;
            let b1 = PasskeyBackendMac::with_bridge(Arc::new(UnixSocketMacPasskeyBridge::new(
                sock_json, None,
            )));
            assert_eq!(
                b1.assert(sample_assertion_request()).await.unwrap_err(),
                PasskeyError::Internal {
                    code: "bridge_invalid_response"
                }
            );
            s1.abort();

            // 2. Non-base64url signature in assertion response
            let sock_b64 = dir.path().join("bad-b64.sock");
            let s2 = spawn_bridge_server(sock_b64.clone(), |wire_req| async move {
                let resp = MacPasskeyBridgeWireResponse::Ok {
                    version: MAC_PASSKEY_BRIDGE_VERSION,
                    request_id: wire_req.request_id,
                    payload: MacPasskeyBridgeResponse::Assertion {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        response: PasskeyAssertionResponse {
                            credential_id_b64url: URL_SAFE_NO_PAD.encode([1u8; 16]),
                            client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{}"),
                            authenticator_data_b64url: URL_SAFE_NO_PAD.encode([2u8; 37]),
                            signature_b64url: "not+valid/base64===".to_owned(),
                            user_handle_b64url: None,
                        },
                    },
                };
                Some(format!("{}\n", serde_json::to_string(&resp).unwrap()))
            })
            .await;
            let b2 = PasskeyBackendMac::with_bridge(Arc::new(UnixSocketMacPasskeyBridge::new(
                sock_b64, None,
            )));
            assert_eq!(
                b2.assert(sample_assertion_request()).await.unwrap_err(),
                PasskeyError::Internal {
                    code: "bridge_invalid_response"
                }
            );
            s2.abort();

            // 3. Oversized response frame
            let sock_big = dir.path().join("big.sock");
            let s3 = spawn_bridge_server(sock_big.clone(), |_| async {
                Some(format!("{}\n", "a".repeat(2048)))
            })
            .await;
            let b3 = PasskeyBackendMac::with_bridge(Arc::new(
                UnixSocketMacPasskeyBridge::new(sock_big, None).with_max_response_bytes(256),
            ));
            assert_eq!(
                b3.assert(sample_assertion_request()).await.unwrap_err(),
                PasskeyError::Internal {
                    code: "bridge_response_too_large"
                }
            );
            s3.abort();

            // 4. Protocol version / request_id mismatch
            let sock_ver = dir.path().join("ver.sock");
            let s4 = spawn_bridge_server(sock_ver.clone(), |_| async {
                let resp = MacPasskeyBridgeWireResponse::Ok {
                    version: MAC_PASSKEY_BRIDGE_VERSION,
                    request_id: "wrong-request-id".to_owned(),
                    payload: MacPasskeyBridgeResponse::Assertion {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        response: PasskeyAssertionResponse {
                            credential_id_b64url: URL_SAFE_NO_PAD.encode([1u8; 16]),
                            client_data_json_b64url: URL_SAFE_NO_PAD.encode(b"{}"),
                            authenticator_data_b64url: URL_SAFE_NO_PAD.encode([2u8; 37]),
                            signature_b64url: URL_SAFE_NO_PAD.encode([3u8; 64]),
                            user_handle_b64url: None,
                        },
                    },
                };
                Some(format!("{}\n", serde_json::to_string(&resp).unwrap()))
            })
            .await;
            let b4 = PasskeyBackendMac::with_bridge(Arc::new(UnixSocketMacPasskeyBridge::new(
                sock_ver, None,
            )));
            assert_eq!(
                b4.assert(sample_assertion_request()).await.unwrap_err(),
                PasskeyError::Internal {
                    code: "bridge_protocol_mismatch"
                }
            );
            s4.abort();

            // 5. Immediate EOF (bridge crashes mid-ceremony)
            let sock_eof = dir.path().join("eof.sock");
            let s5 = spawn_bridge_server(sock_eof.clone(), |_| async { None }).await;
            let b5 = PasskeyBackendMac::with_bridge(Arc::new(UnixSocketMacPasskeyBridge::new(
                sock_eof, None,
            )));
            assert!(matches!(
                b5.assert(sample_assertion_request()).await.unwrap_err(),
                PasskeyError::BridgeUnavailable { .. }
            ));
            s5.abort();
        }

        #[tokio::test]
        async fn unix_socket_bridge_fails_closed_for_missing_stale_and_unsafe_sockets() {
            let dir = short_tempdir();

            // Missing socket
            let missing_bridge =
                UnixSocketMacPasskeyBridge::new(dir.path().join("nope.sock"), None);
            assert!(!missing_bridge.is_ready());
            assert!(!missing_bridge.is_ready_async().await);
            let missing_backend = PasskeyBackendMac::with_bridge(Arc::new(missing_bridge));
            assert!(!missing_backend.status().available);
            assert!(matches!(
                missing_backend
                    .assert(sample_assertion_request())
                    .await
                    .unwrap_err(),
                PasskeyError::BridgeUnavailable { .. }
            ));

            // Stale socket (the file remains on disk, nothing listens behind it)
            let stale_path = dir.path().join("stale.sock");
            make_stale_socket(&stale_path);
            let stale_bridge = UnixSocketMacPasskeyBridge::new(stale_path.clone(), None);
            assert!(!stale_bridge.is_ready());
            assert!(!stale_bridge.is_ready_async().await);
            assert!(matches!(
                stale_bridge
                    .invoke(MacPasskeyBridgeRequest::Assert {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        request: sample_assertion_request(),
                    })
                    .await
                    .unwrap_err(),
                PasskeyError::BridgeUnavailable { .. }
            ));

            // Group/world-writable socket rejected
            let unsafe_path = dir.path().join("unsafe.sock");
            let _unsafe_listener = UnixListener::bind(&unsafe_path).expect("bind unsafe");
            std::fs::set_permissions(&unsafe_path, std::fs::Permissions::from_mode(0o660))
                .expect("chmod 0660");
            let unsafe_bridge = UnixSocketMacPasskeyBridge::new(unsafe_path, None);
            assert!(!unsafe_bridge.is_ready());
            assert!(!unsafe_bridge.is_ready_async().await);
            assert!(matches!(
                unsafe_bridge
                    .invoke(MacPasskeyBridgeRequest::Assert {
                        version: MAC_PASSKEY_BRIDGE_VERSION,
                        request: sample_assertion_request(),
                    })
                    .await
                    .unwrap_err(),
                PasskeyError::BridgeUnavailable { .. }
            ));

            // Regular file instead of socket rejected
            let regular_file = dir.path().join("regular.txt");
            std::fs::write(&regular_file, b"not a socket").expect("write regular file");
            std::fs::set_permissions(&regular_file, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
            let file_bridge = UnixSocketMacPasskeyBridge::new(regular_file, None);
            assert!(!file_bridge.is_ready());
            assert!(!file_bridge.is_ready_async().await);

            // Env lookup parser trims empty values and loads configured values cleanly
            let env_empty = UnixSocketMacPasskeyBridge::from_env_lookup(|_| Some("   ".to_owned()));
            assert!(env_empty.socket_path().is_none());
            assert!(!env_empty.is_ready());
            assert!(!env_empty.is_ready_async().await);

            let env_set = UnixSocketMacPasskeyBridge::from_env_lookup(|key| match key {
                PASSKEY_BRIDGE_SOCKET_ENV => Some("/tmp/example-passkey.sock".to_owned()),
                PASSKEY_BRIDGE_TOKEN_ENV => Some("tok-123".to_owned()),
                _ => None,
            });
            assert_eq!(
                env_set.socket_path(),
                Some(Path::new("/tmp/example-passkey.sock"))
            );
        }

        #[tokio::test]
        async fn probe_socket_live_is_non_blocking_and_handles_live_stalled_and_invalid_paths() {
            let dir = short_tempdir();
            let sock = dir.path().join("nonblock.sock");
            // Bound listener that never calls accept(): probes must return promptly without blocking.
            let _listener = UnixListener::bind(&sock).expect("bind nonblock listener");
            set_owner_only_permissions(&sock);
            let bridge = UnixSocketMacPasskeyBridge::new(sock.clone(), None);

            assert!(bridge.is_ready());
            assert!(bridge.is_ready_async().await);

            // Verify concurrent async readiness probes do not starve sibling Tokio tasks.
            let sibling = tokio::spawn(async {
                tokio::task::yield_now().await;
                true
            });
            let (ready, sibling_ok) = tokio::join!(bridge.is_ready_async(), sibling);
            assert!(ready);
            assert!(sibling_ok.expect("sibling task joined"));

            // Overlong socket paths (>= sun_path) and NUL-containing paths fail closed cleanly.
            let overlong = PathBuf::from(format!("/tmp/{}.sock", "a".repeat(200)));
            let overlong_bridge = UnixSocketMacPasskeyBridge::new(overlong, None);
            assert!(!overlong_bridge.is_ready());
            assert!(!overlong_bridge.is_ready_async().await);
        }

        #[test]
        fn unix_socket_bridge_and_wire_envelopes_redact_auth_token_and_canaries() {
            let auth_token_canary = "BRIDGE_AUTH_TOKEN_CANARY_5544332211";
            let detail_canary = "BRIDGE_DETAIL_CANARY_9988776655";
            let challenge_canary = "WIRE_CHALLENGE_CANARY_1122334455";
            let signature_canary = "WIRE_SIGNATURE_CANARY_6677889900";

            let bridge = UnixSocketMacPasskeyBridge::new(
                PathBuf::from("/tmp/redaction-test.sock"),
                Some(auth_token_canary.to_owned()),
            );
            let wire_req = MacPasskeyBridgeWireRequest {
                version: MAC_PASSKEY_BRIDGE_VERSION,
                request_id: "req-1".to_owned(),
                auth_token: Some(auth_token_canary.to_owned()),
                payload: MacPasskeyBridgeRequest::Assert {
                    version: MAC_PASSKEY_BRIDGE_VERSION,
                    request: PasskeyAssertionRequest {
                        rp_id: "example.com".to_owned(),
                        origin: "https://app.example.com".to_owned(),
                        challenge_b64url: challenge_canary.to_owned(),
                        allow_credential_ids_b64url: vec![],
                        user_verification: UserVerificationRequirement::Required,
                        timeout_ms: 30_000,
                    },
                },
            };
            let wire_ok = MacPasskeyBridgeWireResponse::Ok {
                version: MAC_PASSKEY_BRIDGE_VERSION,
                request_id: "req-1".to_owned(),
                payload: MacPasskeyBridgeResponse::Assertion {
                    version: MAC_PASSKEY_BRIDGE_VERSION,
                    response: PasskeyAssertionResponse {
                        credential_id_b64url: "cred".to_owned(),
                        client_data_json_b64url: "client".to_owned(),
                        authenticator_data_b64url: "auth".to_owned(),
                        signature_b64url: signature_canary.to_owned(),
                        user_handle_b64url: None,
                    },
                },
            };
            let wire_err = MacPasskeyBridgeWireResponse::Error {
                version: MAC_PASSKEY_BRIDGE_VERSION,
                request_id: Some("req-1".to_owned()),
                error: MacPasskeyBridgeWireError {
                    code: "bridge_unavailable".to_owned(),
                    detail: Some(detail_canary.to_owned()),
                },
            };

            let outputs = [
                format!("{bridge:?}"),
                format!("{wire_req:?}"),
                format!("{wire_ok:?}"),
                format!("{wire_err:?}"),
            ];
            for rendered in &outputs {
                for canary in [
                    auth_token_canary,
                    detail_canary,
                    challenge_canary,
                    signature_canary,
                ] {
                    assert!(
                        !rendered.contains(canary),
                        "canary {canary} leaked in Debug output: {rendered}"
                    );
                }
            }
        }

        #[test]
        fn verify_peer_uid_fails_closed_on_mismatched_owner() {
            assert!(verify_peer_uid(501, 501).is_ok());
            let err = verify_peer_uid(502, 501).expect_err("mismatched UID must fail closed");
            assert!(matches!(err, PasskeyError::BridgeUnavailable { .. }));
        }

        #[test]
        fn capture_and_scrub_retains_bridge_env_in_memory_and_clears_process_env() {
            const CHILD_ENV: &str = "GOAT2_TEST_PASSKEY_SCRUB_CHILD";
            const CHILD_OK_SENTINEL: &str = "GOAT2_PASSKEY_SCRUB_CHILD_ASSERTIONS_OK";
            let test_sock = "/tmp/g2pk-nonexistent-scrub-test.sock";
            let test_token = "scrubbed-session-token-canary";

            if std::env::var_os(CHILD_ENV).is_some() {
                capture_and_scrub_passkey_bridge_env();
                assert!(std::env::var_os(PASSKEY_BRIDGE_SOCKET_ENV).is_none());
                assert!(std::env::var_os(PASSKEY_BRIDGE_TOKEN_ENV).is_none());
                assert!(std::env::var_os(PASSKEY_HELPER_ENV).is_none());

                let bridge = UnixSocketMacPasskeyBridge::from_env();
                assert_eq!(bridge.socket_path(), Some(Path::new(test_sock)));
                assert_eq!(bridge.auth_token.as_deref(), Some(test_token));
                println!("{CHILD_OK_SENTINEL}");
                return;
            }

            let output = std::process::Command::new(crate::test_self_exe())
                .args([
                    "--exact",
                    "passkeys::tests::unix_socket_bridge_tests::capture_and_scrub_retains_bridge_env_in_memory_and_clears_process_env",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env(CHILD_ENV, "1")
                .env(PASSKEY_BRIDGE_SOCKET_ENV, test_sock)
                .env(PASSKEY_BRIDGE_TOKEN_ENV, test_token)
                .env(PASSKEY_HELPER_ENV, "/tmp/fake-helper")
                .output()
                .expect("spawn passkey scrub child");

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "passkey scrub child failed (status={:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status,
            );
            assert!(
                stdout.contains(CHILD_OK_SENTINEL),
                "passkey scrub child exited 0 without executing assertions (empty --exact match?)\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
        }

        #[test]
        fn sanitize_bridge_detail_strips_ansi_and_html_markup() {
            let styled = "\u{1b}[31m<b>macOS</b>\u{1b}[0m rejected <i>entitlement</i>\r\n";
            let cleaned = sanitize_bridge_detail(Some(styled), "fallback");
            assert_eq!(cleaned, "macOS rejected entitlement");
            let empty_after_strip =
                sanitize_bridge_detail(Some("\u{1b}[31m<b></b>\u{1b}[0m"), "fallback");
            assert_eq!(empty_after_strip, "fallback");
            assert_eq!(
                sanitize_bridge_detail(Some(" clean detail "), "fallback"),
                "clean detail"
            );
        }

        #[test]
        fn sanitize_bridge_detail_redacts_secrets_split_by_formatting() {
            for detail in [
                "sk-\u{1b}[31mABCDEFGHIJKLMNOP1234",
                "sk-\u{9b}31mABCDEFGHIJKLMNOP1234",
                "sk-\u{9d}0;title\u{07}ABCDEFGHIJKLMNOP1234",
                "ghp_<b>ABCDEFGHIJKLMNOP1234</b>",
                "sk-ABCD<scr<b>ipt></scr<b>ipt>EFGHIJKLMNOP1234",
                "sk-ABCDEFGH\u{0}IJKL\u{85}MNOP1234",
                "sk-ABCDEFGH\u{200b}IJKL\u{feff}MNOP1234",
            ] {
                assert_eq!(
                    sanitize_bridge_detail(Some(detail), "fallback"),
                    "[REDACTED]"
                );
            }
            let diag = sanitize_bridge_detail(
                Some("bridge error token=deadbeef0123456789abcdef01234567"),
                "fallback",
            );
            assert!(diag.contains("[REDACTED]"), "got: {diag}");
            assert!(!diag.contains("deadbeef"), "got: {diag}");
            let nested = sanitize_bridge_detail(Some("<scr<b>ipt>clean</scr<b>ipt>"), "fallback");
            assert_eq!(nested, "clean");
            // Deeply nested or unclosed angle-bracket markup must fail closed to fallback.
            let deep = format!(
                "{}b{}sk-ABCDEFGHIJKLMNOP1234",
                "<".repeat(12),
                ">".repeat(12)
            );
            assert_eq!(sanitize_bridge_detail(Some(&deep), "fallback"), "fallback");
            assert_eq!(
                sanitize_bridge_detail(Some("<unclosed sk-ABCDEFGHIJKLMNOP1234"), "fallback"),
                "fallback"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn mac_backend_gives_bridge_slack_before_dropping_socket_on_timeout() {
            use std::sync::atomic::{AtomicBool, Ordering};

            struct BoundaryBridge {
                delay_ms: u64,
                replied: Arc<AtomicBool>,
            }
            #[async_trait]
            impl MacPasskeyBridge for BoundaryBridge {
                fn is_ready(&self) -> bool {
                    true
                }

                async fn invoke(
                    &self,
                    _request: MacPasskeyBridgeRequest,
                ) -> Result<MacPasskeyBridgeResponse, PasskeyError> {
                    // Simulate bridge expiring at request.timeout_ms plus Electron's 3.5 s SIGTERM+SIGKILL cleanup window.
                    tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                    self.replied.store(true, Ordering::SeqCst);
                    Err(PasskeyError::TimedOut)
                }
            }

            let replied = Arc::new(AtomicBool::new(false));
            let backend = PasskeyBackendMac::with_bridge(Arc::new(BoundaryBridge {
                delay_ms: u64::from(MIN_TIMEOUT_MS) + 3_500,
                replied: Arc::clone(&replied),
            }));
            let mut req = sample_assertion_request();
            req.timeout_ms = MIN_TIMEOUT_MS;
            assert_eq!(
                backend.assert(req).await.unwrap_err(),
                PasskeyError::TimedOut
            );
            assert!(
                replied.load(Ordering::SeqCst),
                "host must wait for bridge structured timed_out reply across the 3.5 s termination window"
            );

            // A truly hung bridge past timeout_ms + BRIDGE_TIMEOUT_SLACK_MS must still time out on the host.
            let hung_replied = Arc::new(AtomicBool::new(false));
            let hung_backend = PasskeyBackendMac::with_bridge(Arc::new(BoundaryBridge {
                delay_ms: u64::from(MIN_TIMEOUT_MS) + BRIDGE_TIMEOUT_SLACK_MS + 1_000,
                replied: Arc::clone(&hung_replied),
            }));
            let mut hung_req = sample_assertion_request();
            hung_req.timeout_ms = MIN_TIMEOUT_MS;
            assert_eq!(
                hung_backend.assert(hung_req).await.unwrap_err(),
                PasskeyError::TimedOut
            );
            assert!(
                !hung_replied.load(Ordering::SeqCst),
                "host watchdog must cancel a hung bridge past the slack window"
            );
        }
    }
}
