//! Platform passkey backends (macOS, Windows, Linux), shared ceremony helpers, and the per-OS default.

use super::*;

/// Canonicalize a validated WebAuthn origin into `scheme://host[:port]`, omitting default ports
/// (`443` for `https`, `80` for `http`) and trailing slashes.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn canonicalize_webauthn_origin(origin: &str) -> Result<String, PasskeyError> {
    let url = Url::parse(origin).map_err(|_| PasskeyError::InvalidRequest {
        reason: "origin must be a valid URL",
    })?;
    let scheme = url.scheme();
    let Some(Host::Domain(domain)) = url.host() else {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a domain name",
        });
    };
    let host = domain.to_ascii_lowercase();
    let default_port = match scheme {
        "https" => Some(443),
        "http" => Some(80),
        _ => {
            return Err(PasskeyError::InvalidRequest {
                reason: "origin must use http or https",
            });
        }
    };
    let port = url.port().filter(|p| Some(*p) != default_port);
    Ok(match port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    })
}

/// Build UTF-8 W3C WebAuthn `CollectedClientData` JSON for a validated assertion or registration.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn build_client_data_json(
    ceremony_type: &str,
    challenge_b64url: &str,
    origin: &str,
) -> Result<Vec<u8>, PasskeyError> {
    let canonical = canonicalize_webauthn_origin(origin)?;
    serde_json::to_vec(&serde_json::json!({
        "type": ceremony_type,
        "challenge": challenge_b64url,
        "origin": canonical,
        "crossOrigin": false,
    }))
    .map_err(|_| PasskeyError::Internal {
        code: "client_data_serialize_failed",
    })
}

/// Verify that a returned `client_data_json_b64url` matches the requested ceremony type,
/// challenge, canonical origin, and `crossOrigin: false`.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn verify_client_data_json_b64url(
    client_data_json_b64url: &str,
    expected_type: &str,
    expected_challenge_b64url: &str,
    expected_origin: &str,
) -> Result<(), PasskeyError> {
    let expected_canonical = canonicalize_webauthn_origin(expected_origin)?;
    let raw = URL_SAFE_NO_PAD
        .decode(client_data_json_b64url)
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let parsed: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let Some(obj) = parsed.as_object() else {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    };
    let actual_type = obj.get("type").and_then(serde_json::Value::as_str);
    let actual_challenge = obj.get("challenge").and_then(serde_json::Value::as_str);
    let actual_origin = obj
        .get("origin")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw_origin| canonicalize_webauthn_origin(raw_origin).ok());
    let cross_origin_ok = match obj.get("crossOrigin") {
        None => true,
        Some(serde_json::Value::Bool(false)) => true,
        Some(_) => false,
    };
    if actual_type != Some(expected_type)
        || actual_challenge != Some(expected_challenge_b64url)
        || actual_origin.as_deref() != Some(expected_canonical.as_str())
        || !cross_origin_ok
    {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    Ok(())
}

/// Verify that an assertion's returned credential identifier belongs to `allow_credential_ids_b64url`
/// when an explicit allow-list was provided.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn verify_allowed_credential(
    credential_id_b64url: &str,
    allow_credential_ids_b64url: &[String],
) -> Result<(), PasskeyError> {
    if allow_credential_ids_b64url.is_empty()
        || allow_credential_ids_b64url
            .iter()
            .any(|allowed| allowed == credential_id_b64url)
    {
        return Ok(());
    }
    Err(PasskeyError::Internal {
        code: "bridge_invalid_response",
    })
}

/// Verify W3C WebAuthn `authenticatorData` (`rpIdHash` == SHA-256(`expected_rp_id`), User Presence
/// bit `0x01`, User Verification bit `0x04` when `Required`, and Attested Credential Data bit
/// `0x40` for registration).
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn verify_authenticator_data_bytes(
    auth_data: &[u8],
    expected_rp_id: &str,
    user_verification: UserVerificationRequirement,
    require_attested_cred: bool,
) -> Result<(), PasskeyError> {
    use sha2::{Digest, Sha256};

    const FLAG_UP: u8 = 0x01;
    const FLAG_UV: u8 = 0x04;
    const FLAG_AT: u8 = 0x40;

    if auth_data.len() < 37 {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    let expected_hash = Sha256::digest(expected_rp_id.as_bytes());
    if auth_data[..32] != expected_hash[..] {
        return Err(PasskeyError::OriginRpIdMismatch);
    }
    let flags = auth_data[32];
    if (flags & FLAG_UP) == 0 {
        return Err(PasskeyError::HumanPresenceRequired);
    }
    if user_verification == UserVerificationRequirement::Required && (flags & FLAG_UV) == 0 {
        return Err(PasskeyError::HumanPresenceRequired);
    }
    if require_attested_cred && ((flags & FLAG_AT) == 0 || auth_data.len() < 55) {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    Ok(())
}

/// Decode and validate `authenticator_data_b64url` from an assertion response.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn verify_assertion_authenticator_data(
    authenticator_data_b64url: &str,
    expected_rp_id: &str,
    user_verification: UserVerificationRequirement,
) -> Result<(), PasskeyError> {
    let auth_data = URL_SAFE_NO_PAD
        .decode(authenticator_data_b64url)
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    verify_authenticator_data_bytes(&auth_data, expected_rp_id, user_verification, false)
}

/// Extract the `authData` byte string from a CBOR-encoded WebAuthn `attestationObject` map.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn extract_cbor_attestation_auth_data(cbor: &[u8]) -> Result<&[u8], PasskeyError> {
    fn invalid() -> PasskeyError {
        PasskeyError::Internal {
            code: "bridge_invalid_response",
        }
    }
    fn read_head(buf: &[u8], pos: &mut usize) -> Result<(u8, usize), PasskeyError> {
        let first = *buf.get(*pos).ok_or_else(invalid)?;
        *pos += 1;
        let major = first >> 5;
        let info = first & 0x1f;
        let val = match info {
            0..=23 => info as usize,
            24 => {
                let b = *buf.get(*pos).ok_or_else(invalid)?;
                *pos += 1;
                b as usize
            }
            25 => {
                let s = buf.get(*pos..*pos + 2).ok_or_else(invalid)?;
                *pos += 2;
                u16::from_be_bytes([s[0], s[1]]) as usize
            }
            26 => {
                let s = buf.get(*pos..*pos + 4).ok_or_else(invalid)?;
                *pos += 4;
                u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize
            }
            27 => {
                let s = buf.get(*pos..*pos + 8).ok_or_else(invalid)?;
                *pos += 8;
                usize::try_from(u64::from_be_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
                .map_err(|_| invalid())?
            }
            _ => return Err(invalid()),
        };
        Ok((major, val))
    }
    fn skip_item(buf: &[u8], pos: &mut usize, depth: usize) -> Result<(), PasskeyError> {
        if depth > 16 {
            return Err(invalid());
        }
        let (major, len) = read_head(buf, pos)?;
        match major {
            0 | 1 | 7 => Ok(()),
            2 | 3 => {
                let end = pos.checked_add(len).ok_or_else(invalid)?;
                if end > buf.len() {
                    return Err(invalid());
                }
                *pos = end;
                Ok(())
            }
            4 => {
                for _ in 0..len {
                    skip_item(buf, pos, depth + 1)?;
                }
                Ok(())
            }
            5 => {
                for _ in 0..len {
                    skip_item(buf, pos, depth + 1)?;
                    skip_item(buf, pos, depth + 1)?;
                }
                Ok(())
            }
            6 => skip_item(buf, pos, depth + 1),
            _ => Err(invalid()),
        }
    }

    let mut pos = 0;
    let (major, entries) = read_head(cbor, &mut pos)?;
    if major != 5 || entries > 32 {
        return Err(invalid());
    }
    for _ in 0..entries {
        let (k_major, k_len) = read_head(cbor, &mut pos)?;
        if k_major != 3 {
            return Err(invalid());
        }
        let k_end = pos.checked_add(k_len).ok_or_else(invalid)?;
        let key = cbor.get(pos..k_end).ok_or_else(invalid)?;
        pos = k_end;
        if key == b"authData" {
            let (v_major, v_len) = read_head(cbor, &mut pos)?;
            if v_major != 2 {
                return Err(invalid());
            }
            let v_end = pos.checked_add(v_len).ok_or_else(invalid)?;
            return cbor.get(pos..v_end).ok_or_else(invalid);
        }
        skip_item(cbor, &mut pos, 1)?;
    }
    Err(invalid())
}

/// Decode and validate `authenticatorData` inside `attestation_object_b64url` from a registration response.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub(super) fn verify_registration_attestation_object(
    attestation_object_b64url: &str,
    expected_rp_id: &str,
    user_verification: UserVerificationRequirement,
) -> Result<(), PasskeyError> {
    let att_obj = URL_SAFE_NO_PAD
        .decode(attestation_object_b64url)
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let auth_data = extract_cbor_attestation_auth_data(&att_obj)?;
    verify_authenticator_data_bytes(auth_data, expected_rp_id, user_verification, true)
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
pub(super) const BRIDGE_TIMEOUT_SLACK_MS: u64 = 5_000;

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
    #[cfg(target_os = "windows")]
    {
        Arc::new(PasskeyBackendWindows::system())
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(PasskeyBackendLinux::system())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Arc::new(UnsupportedPasskeyBackend::for_current_platform())
    }
}
