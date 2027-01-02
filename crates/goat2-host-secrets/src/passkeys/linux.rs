//! Linux Desktop Portal & FIDO2/CTAP2 (`libfido2.so.1`) passkey backend.
//!
//! Enforces the same RP-ID, origin, and blocked-host validation as macOS and Windows before
//! probing or invoking either a Linux Desktop Credentials Portal over D-Bus or a dynamically
//! loaded `libfido2.so.1` (>= 1.14) CTAP2 hardware authenticator. Fails closed on headless hosts.

use super::*;
use zeroize::Zeroizing;

/// Minimum supported `libfido2.so.1` release providing raw authenticator-data accessors.
pub const MIN_LIBFIDO2_VERSION: &str = "1.14";

/// Transport backing a Linux passkey ceremony.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxPasskeyTransport {
    DesktopPortal,
    Fido2Hid,
    Unavailable,
}

/// Map a `libfido2` (`fido/err.h`) status code to a value-free [`PasskeyError`].
pub fn map_fido2_error(code: i32) -> PasskeyError {
    match code {
        0x27 | 0x2d => PasskeyError::UserCancelled,
        0x05 | 0x2f | 0x3a => PasskeyError::TimedOut,
        0x2e => PasskeyError::CredentialNotFound,
        0x35 | 0x36 | 0x3b | 0x3c | 0x3f | -8 => PasskeyError::HumanPresenceRequired,
        0x02 | 0x03 | -7 => PasskeyError::InvalidRequest {
            reason: "FIDO2 authenticator rejected request parameters",
        },
        0x19 => PasskeyError::Internal {
            code: "fido2_credential_exists",
        },
        0x26 | 0x2b => PasskeyError::BridgeUnavailable {
            detail: "FIDO2 authenticator does not support the requested algorithm or option"
                .to_owned(),
        },
        _ => PasskeyError::Internal {
            code: "linux_fido2_error",
        },
    }
}

/// Encode a canonical W3C WebAuthn CBOR `attestationObject` map `{fmt, attStmt, authData}` from
/// raw `libfido2` attestation parts (`att_stmt_cbor` must already be a valid CBOR map, or empty
/// for an empty map `{}`).
pub fn encode_cbor_attestation_object(
    fmt: &str,
    att_stmt_cbor: &[u8],
    auth_data: &[u8],
) -> Vec<u8> {
    fn write_cbor_head(out: &mut Vec<u8>, major: u8, len: usize) {
        let prefix = major << 5;
        if len < 24 {
            out.push(prefix | (len as u8));
        } else if len <= u8::MAX as usize {
            out.push(prefix | 24);
            out.push(len as u8);
        } else if len <= u16::MAX as usize {
            out.push(prefix | 25);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(prefix | 26);
            out.extend_from_slice(&(len as u32).to_be_bytes());
        }
    }

    let mut out = Vec::with_capacity(fmt.len() + att_stmt_cbor.len() + auth_data.len() + 40);
    write_cbor_head(&mut out, 5, 3);
    write_cbor_head(&mut out, 3, 3);
    out.extend_from_slice(b"fmt");
    write_cbor_head(&mut out, 3, fmt.len());
    out.extend_from_slice(fmt.as_bytes());

    write_cbor_head(&mut out, 3, 7);
    out.extend_from_slice(b"attStmt");
    if att_stmt_cbor.is_empty() {
        write_cbor_head(&mut out, 5, 0);
    } else {
        out.extend_from_slice(att_stmt_cbor);
    }

    write_cbor_head(&mut out, 3, 8);
    out.extend_from_slice(b"authData");
    write_cbor_head(&mut out, 2, auth_data.len());
    out.extend_from_slice(auth_data);
    out
}

/// Apply W3C WebAuthn attestation conveyance preference when building a registration
/// `attestationObject`. For [`AttestationConveyance::None`], replaces `fmt` with `"none"`, clears
/// `attStmt` to `{}`, and zeros the 16-byte AAGUID (`auth_data[37..53]`) per WebAuthn §6.5.4.
pub fn apply_attestation_conveyance(
    conveyance: AttestationConveyance,
    fmt: &str,
    att_stmt_cbor: &[u8],
    auth_data: &[u8],
) -> Vec<u8> {
    match conveyance {
        AttestationConveyance::None => {
            let mut sanitized = Zeroizing::new(auth_data.to_vec());
            if sanitized.len() >= 53 && (sanitized[32] & 0x40) != 0 {
                sanitized[37..53].fill(0);
            }
            encode_cbor_attestation_object("none", &[], sanitized.as_slice())
        }
        AttestationConveyance::Indirect | AttestationConveyance::Direct => {
            let effective_fmt = if fmt.is_empty() { "none" } else { fmt };
            encode_cbor_attestation_object(effective_fmt, att_stmt_cbor, auth_data)
        }
    }
}

/// Build the WebAuthn `PublicKeyCredentialRequestOptions` JSON string passed in the
/// Linux Desktop Credentials Portal `options.public_key` field.
pub fn build_linux_portal_assertion_request_json(request: &PasskeyAssertionRequest) -> String {
    let allow_creds: Vec<serde_json::Value> = request
        .allow_credential_ids_b64url
        .iter()
        .map(|id| serde_json::json!({"type": "public-key", "id": id}))
        .collect();
    serde_json::json!({
        "challenge": request.challenge_b64url,
        "rpId": request.rp_id,
        "timeout": request.timeout_ms,
        "userVerification": request.user_verification,
        "allowCredentials": allow_creds,
    })
    .to_string()
}

/// Build the WebAuthn `PublicKeyCredentialCreationOptions` JSON string passed in the
/// Linux Desktop Credentials Portal `options.public_key` field.
pub fn build_linux_portal_registration_request_json(
    request: &PasskeyRegistrationRequest,
) -> String {
    serde_json::json!({
        "challenge": request.challenge_b64url,
        "rp": {"id": request.rp_id, "name": request.rp_name},
        "user": {
            "id": request.user_id_b64url,
            "name": request.user_name,
            "displayName": request.user_display_name,
        },
        "pubKeyCredParams": [
            {"type": "public-key", "alg": -7},
            {"type": "public-key", "alg": -257},
        ],
        "authenticatorSelection": {
            "residentKey": request.resident_key,
            "userVerification": request.user_verification,
        },
        "attestation": request.attestation,
        "timeout": request.timeout_ms,
    })
    .to_string()
}

/// Map an XDG Desktop Portal / `credentialsd` `(response: u32, results.error)` status into a
/// value-free [`PasskeyError`]. `0` = Success, `1` = Cancelled, `2` = Other error.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub fn map_linux_portal_response_code(
    response_code: u32,
    error_name: Option<&str>,
) -> Result<(), PasskeyError> {
    match response_code {
        0 => Ok(()),
        1 => Err(PasskeyError::UserCancelled),
        _ => {
            let lowered = error_name.unwrap_or_default().to_ascii_lowercase();
            if lowered.contains("abort")
                || lowered.contains("cancel")
                || lowered.contains("notallowed")
            {
                Err(PasskeyError::UserCancelled)
            } else if lowered.contains("security") {
                Err(PasskeyError::OriginRpIdMismatch)
            } else if lowered.contains("typeerror") || lowered.contains("type") {
                Err(PasskeyError::InvalidRequest {
                    reason: "Linux Desktop Credentials Portal rejected request parameters",
                })
            } else if lowered.contains("constraint") {
                Err(PasskeyError::HumanPresenceRequired)
            } else if lowered.contains("invalidstate") {
                Err(PasskeyError::Internal {
                    code: "portal_credential_exists",
                })
            } else if lowered.contains("notsupported") {
                Err(PasskeyError::BridgeUnavailable {
                    detail: "Linux Desktop Credentials Portal does not support the requested algorithm or option"
                        .to_owned(),
                })
            } else {
                Err(PasskeyError::BridgeUnavailable {
                    detail: "Linux Desktop Credentials Portal request failed".to_owned(),
                })
            }
        }
    }
}

/// Parse a Linux Desktop Credentials Portal JSON assertion payload (`authentication_response_json`)
/// into a [`PasskeyAssertionResponse`]. Requires the portal to return `clientDataJSON` verbatim;
/// omitted or empty values fail closed.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub fn parse_linux_portal_assertion_json(
    raw_json: &str,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let parsed: serde_json::Value =
        serde_json::from_str(raw_json).map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let resp = parsed.get("response").unwrap_or(&parsed);
    let credential_id = parsed
        .get("rawId")
        .or_else(|| parsed.get("id"))
        .or_else(|| resp.get("credentialId"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let client_data_json_b64url = resp
        .get("clientDataJSON")
        .or_else(|| resp.get("clientDataJson"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?
        .to_owned();
    let authenticator_data = resp
        .get("authenticatorData")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let signature = resp
        .get("signature")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let user_handle_b64url = resp
        .get("userHandle")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(PasskeyAssertionResponse {
        credential_id_b64url: credential_id.to_owned(),
        client_data_json_b64url,
        authenticator_data_b64url: authenticator_data.to_owned(),
        signature_b64url: signature.to_owned(),
        user_handle_b64url,
    })
}

/// Parse a Linux Desktop Credentials Portal JSON registration payload (`registration_response_json`)
/// into a [`PasskeyRegistrationResponse`]. Requires the portal to return `clientDataJSON` verbatim;
/// omitted or empty values fail closed.
// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
pub fn parse_linux_portal_registration_json(
    raw_json: &str,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let parsed: serde_json::Value =
        serde_json::from_str(raw_json).map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let resp = parsed.get("response").unwrap_or(&parsed);
    let credential_id = parsed
        .get("rawId")
        .or_else(|| parsed.get("id"))
        .or_else(|| resp.get("credentialId"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let client_data_json_b64url = resp
        .get("clientDataJSON")
        .or_else(|| resp.get("clientDataJson"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?
        .to_owned();
    let attestation_object = resp
        .get("attestationObject")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    let transports = resp
        .get("transports")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(PasskeyRegistrationResponse {
        credential_id_b64url: credential_id.to_owned(),
        client_data_json_b64url,
        attestation_object_b64url: attestation_object.to_owned(),
        transports,
    })
}

/// Low-level Linux passkey driver contract (Desktop Portal over D-Bus or FIDO2/CTAP2 authenticator).
#[async_trait]
pub trait LinuxPasskeyDriver: Send + Sync {
    fn transport(&self) -> LinuxPasskeyTransport;

    fn unavailable_reason(&self) -> Option<String>;

    async fn is_ready_async(&self) -> bool {
        self.transport() != LinuxPasskeyTransport::Unavailable
    }

    async fn assert(
        &self,
        request: PasskeyAssertionRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError>;

    async fn register(
        &self,
        request: PasskeyRegistrationRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError>;
}

/// Linux passkey backend backed by Desktop Portal (D-Bus) or FIDO2/CTAP2 hardware authenticators.
pub struct PasskeyBackendLinux {
    driver: Option<Arc<dyn LinuxPasskeyDriver>>,
}

impl fmt::Debug for PasskeyBackendLinux {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let transport = self
            .driver
            .as_ref()
            .map_or(LinuxPasskeyTransport::Unavailable, |d| d.transport());
        f.debug_struct("PasskeyBackendLinux")
            .field("configured", &self.driver.is_some())
            .field("transport", &transport)
            .finish()
    }
}

impl PasskeyBackendLinux {
    /// Construct an unconfigured Linux backend that fails closed after request validation.
    pub fn unconfigured() -> Self {
        Self { driver: None }
    }

    /// Construct a Linux backend connected to an explicit [`LinuxPasskeyDriver`].
    pub fn with_driver(driver: Arc<dyn LinuxPasskeyDriver>) -> Self {
        Self {
            driver: Some(driver),
        }
    }

    /// Construct the system Linux backend (Desktop Credentials Portal D-Bus + `libfido2.so.1` CTAP2).
    #[cfg(target_os = "linux")]
    pub fn system() -> Self {
        Self::with_driver(Arc::new(super::linux_fido2::NativeLinuxPasskeyDriver::new()))
    }

    async fn ready_driver(&self) -> Result<&Arc<dyn LinuxPasskeyDriver>, PasskeyError> {
        let Some(driver) = self.driver.as_ref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "Linux Desktop Portal / FIDO2 passkey driver is not configured".to_owned(),
            });
        };
        if !driver.is_ready_async().await {
            return Err(PasskeyError::BridgeUnavailable {
                detail: driver.unavailable_reason().unwrap_or_else(|| {
                    "Linux Desktop Portal and FIDO2 authenticators are unavailable".to_owned()
                }),
            });
        }
        Ok(driver)
    }
}

#[async_trait]
impl PasskeyBackend for PasskeyBackendLinux {
    fn status(&self) -> PasskeyBackendStatus {
        match self.driver.as_ref() {
            None => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::Linux,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some(
                    "Linux Desktop Portal / FIDO2 passkey driver is not configured".to_owned(),
                ),
            },
            Some(driver) if driver.transport() == LinuxPasskeyTransport::Unavailable => {
                PasskeyBackendStatus {
                    available: false,
                    platform: PasskeyPlatform::Linux,
                    supports_assertion: false,
                    supports_registration: false,
                    requires_user_presence: true,
                    unavailable_reason: Some(driver.unavailable_reason().unwrap_or_else(|| {
                        "Linux Desktop Portal and FIDO2 authenticators are unavailable".to_owned()
                    })),
                }
            }
            Some(_) => PasskeyBackendStatus {
                available: true,
                platform: PasskeyPlatform::Linux,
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
        let driver = self.ready_driver().await?;
        let client_data_json =
            build_client_data_json("webauthn.get", &request.challenge_b64url, &request.origin)?;
        let expected_rp_id = request.rp_id.clone();
        let expected_challenge = request.challenge_b64url.clone();
        let expected_origin = request.origin.clone();
        let expected_uv = request.user_verification;
        let allow_ids = request.allow_credential_ids_b64url.clone();
        let timeout = Duration::from_millis(
            u64::from(request.timeout_ms).saturating_add(BRIDGE_TIMEOUT_SLACK_MS),
        );
        let response = tokio::time::timeout(timeout, driver.assert(request, client_data_json))
            .await
            .map_err(|_| PasskeyError::TimedOut)??;
        validate_assertion_response(&response)?;
        verify_client_data_json_b64url(
            &response.client_data_json_b64url,
            "webauthn.get",
            &expected_challenge,
            &expected_origin,
        )?;
        verify_allowed_credential(&response.credential_id_b64url, &allow_ids)?;
        verify_assertion_authenticator_data(
            &response.authenticator_data_b64url,
            &expected_rp_id,
            expected_uv,
        )?;
        Ok(response)
    }

    async fn register(
        &self,
        request: PasskeyRegistrationRequest,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        validate_registration_request(&request)?;
        let driver = self.ready_driver().await?;
        let client_data_json = build_client_data_json(
            "webauthn.create",
            &request.challenge_b64url,
            &request.origin,
        )?;
        let expected_rp_id = request.rp_id.clone();
        let expected_challenge = request.challenge_b64url.clone();
        let expected_origin = request.origin.clone();
        let expected_uv = request.user_verification;
        let timeout = Duration::from_millis(
            u64::from(request.timeout_ms).saturating_add(BRIDGE_TIMEOUT_SLACK_MS),
        );
        let response = tokio::time::timeout(timeout, driver.register(request, client_data_json))
            .await
            .map_err(|_| PasskeyError::TimedOut)??;
        validate_registration_response(&response)?;
        verify_client_data_json_b64url(
            &response.client_data_json_b64url,
            "webauthn.create",
            &expected_challenge,
            &expected_origin,
        )?;
        verify_registration_attestation_object(
            &response.attestation_object_b64url,
            &expected_rp_id,
            expected_uv,
        )?;
        Ok(response)
    }
}
