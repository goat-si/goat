//! OS passkey backend trait, native macOS bridge contract, and non-macOS fallback.
//!
//! Passkey assertions and registrations always require explicit user presence, validate
//! WebAuthn relying-party/origin scoping strictly, and fail closed against the immutable
//! identity-provider and payment host blocklist. All credential material, challenges,
//! authenticator payloads, and user identifiers are redacted from `Debug` and error outputs.

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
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

/// Wire protocol version for the native macOS AuthenticationServices passkey bridge.
pub const MAC_PASSKEY_BRIDGE_VERSION: u32 = 1;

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

/// Low-level transport contract connecting [`PasskeyBackendMac`] to native macOS
/// `AuthenticationServices` (`ASAuthorizationPlatformPublicKeyCredentialProvider`).
#[async_trait]
pub trait MacPasskeyBridge: Send + Sync {
    fn is_ready(&self) -> bool;

    async fn invoke(
        &self,
        request: MacPasskeyBridgeRequest,
    ) -> Result<MacPasskeyBridgeResponse, PasskeyError>;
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

    #[allow(clippy::result_large_err)]
    fn ready_bridge(&self) -> Result<&Arc<dyn MacPasskeyBridge>, PasskeyError> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS AuthenticationServices bridge is not configured".to_owned(),
            });
        };
        if !bridge.is_ready() {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "macOS AuthenticationServices bridge is not ready".to_owned(),
            });
        }
        Ok(bridge)
    }
}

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
        let bridge = self.ready_bridge()?;
        let timeout = Duration::from_millis(u64::from(request.timeout_ms));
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
        let bridge = self.ready_bridge()?;
        let timeout = Duration::from_millis(u64::from(request.timeout_ms));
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
        Arc::new(PasskeyBackendMac::unconfigured())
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

    Ok(())
}

#[allow(clippy::result_large_err)]
fn validate_origin_and_policy(origin: &str, rp_id: &str) -> Result<(), PasskeyError> {
    if origin.is_empty() || origin.trim() != origin {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must be a non-empty trimmed https URL",
        });
    }

    let url = Url::parse(origin).map_err(|_| PasskeyError::InvalidRequest {
        reason: "origin must be a valid https URL",
    })?;

    if url.scheme() != "https" {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must use the https scheme",
        });
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.path() != "/" && !url.path().is_empty())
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
    if domain.is_empty() || domain.ends_with('.') {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a canonical domain without trailing dots",
        });
    }

    let origin_host = domain.to_ascii_lowercase();
    let matches_rp = origin_host == rp_id
        || (origin_host.len() > rp_id.len()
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
}
