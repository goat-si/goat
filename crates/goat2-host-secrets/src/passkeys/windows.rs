//! Windows native WebAuthn (`webauthn.dll`) passkey backend.
//!
//! Enforces the same RP-ID, origin, and blocked-host validation as macOS before touching any
//! OS API, delegates live Win32 calls to `windows_ffi::NativeWindowsWebAuthnDriver`, and verifies
//! returned `clientDataJSON` and `allowCredentials` before handing credentials back to callers.

use super::*;

/// Windows HRESULT constants documented in `webauthn.h` and `winerror.h`.
pub(super) const WIN_S_OK: i32 = 0x0000_0000_u32 as i32;
pub(super) const WIN_E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;
pub(super) const WIN_E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
pub(super) const WIN_HRESULT_ERROR_NOT_SUPPORTED: i32 = 0x8007_0032_u32 as i32;
pub(super) const WIN_HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
pub(super) const WIN_HRESULT_ERROR_TIMEOUT: i32 = 0x8007_05B4_u32 as i32;
pub(super) const WIN_NTE_EXISTS: i32 = 0x8009_000F_u32 as i32;
pub(super) const WIN_NTE_NOT_FOUND: i32 = 0x8009_0011_u32 as i32;
pub(super) const WIN_NTE_TOKEN_KEYSET_STORAGE_FULL: i32 = 0x8009_0023_u32 as i32;
pub(super) const WIN_NTE_INVALID_PARAMETER: i32 = 0x8009_0027_u32 as i32;
pub(super) const WIN_NTE_NOT_SUPPORTED: i32 = 0x8009_0029_u32 as i32;
pub(super) const WIN_NTE_DEVICE_NOT_FOUND: i32 = 0x8009_0035_u32 as i32;
pub(super) const WIN_NTE_USER_CANCELLED: i32 = 0x8009_0036_u32 as i32;

/// Map a Windows `webauthn.dll` HRESULT to a value-free [`PasskeyError`].
pub fn map_windows_hresult(hr: i32) -> PasskeyError {
    match hr {
        WIN_NTE_USER_CANCELLED | WIN_HRESULT_ERROR_CANCELLED => PasskeyError::UserCancelled,
        WIN_HRESULT_ERROR_TIMEOUT => PasskeyError::TimedOut,
        WIN_NTE_NOT_FOUND | WIN_NTE_DEVICE_NOT_FOUND => PasskeyError::CredentialNotFound,
        WIN_E_ACCESSDENIED => PasskeyError::HumanPresenceRequired,
        WIN_NTE_INVALID_PARAMETER | WIN_E_INVALIDARG => PasskeyError::InvalidRequest {
            reason: "Windows WebAuthn rejected request parameters",
        },
        WIN_NTE_NOT_SUPPORTED | WIN_HRESULT_ERROR_NOT_SUPPORTED => {
            PasskeyError::BridgeUnavailable {
                detail: "Windows WebAuthn operation is not supported on this device".to_owned(),
            }
        }
        WIN_NTE_TOKEN_KEYSET_STORAGE_FULL => PasskeyError::Internal {
            code: "windows_webauthn_storage_full",
        },
        WIN_NTE_EXISTS => PasskeyError::Internal {
            code: "windows_webauthn_credential_exists",
        },
        _ => PasskeyError::Internal {
            code: "windows_webauthn_error",
        },
    }
}

/// Convert a `WEBAUTHN_CTAP_TRANSPORT_*` bitmask into W3C WebAuthn transport names.
pub fn decode_windows_transports(mask: u32) -> Vec<String> {
    let mut transports = Vec::new();
    for (bit, name) in [
        (0x0000_0001_u32, "usb"),
        (0x0000_0002_u32, "nfc"),
        (0x0000_0004_u32, "ble"),
        (0x0000_0010_u32, "internal"),
        (0x0000_0020_u32, "hybrid"),
    ] {
        if (mask & bit) != 0 {
            transports.push(name.to_owned());
        }
    }
    transports
}

/// Returns `true` only when running in a non-Session-0 Windows session attached to a visible
/// interactive window station (never a background service or Session 0 daemon).
pub fn is_interactive_windows_session(session_id: u32, winsta_visible: bool) -> bool {
    session_id != 0 && winsta_visible
}

/// Low-level Windows WebAuthn driver contract enabling deterministic unit tests on every OS
/// alongside the live `webauthn.dll` implementation on Windows.
#[async_trait]
pub trait WindowsWebAuthnDriver: Send + Sync {
    /// Returns the supported `webauthn.dll` API version (`>= 1`), or `None` when unavailable.
    fn api_version(&self) -> Option<u32>;

    /// Returns whether a user-verifying platform authenticator (e.g. Windows Hello) is available.
    fn is_platform_authenticator_available(&self) -> bool;

    /// Returns a human-readable diagnostic when the driver cannot run ceremonies.
    fn unavailable_reason(&self) -> Option<String>;

    /// Execute `WebAuthNAuthenticatorGetAssertion` with pre-built UTF-8 `client_data_json`.
    async fn get_assertion(
        &self,
        request: PasskeyAssertionRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError>;

    /// Execute `WebAuthNAuthenticatorMakeCredential` with pre-built UTF-8 `client_data_json`.
    async fn make_credential(
        &self,
        request: PasskeyRegistrationRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError>;
}

/// Native Windows passkey backend backed by `webauthn.dll` or an injected [`WindowsWebAuthnDriver`].
pub struct PasskeyBackendWindows {
    driver: Option<Arc<dyn WindowsWebAuthnDriver>>,
}

impl fmt::Debug for PasskeyBackendWindows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let api_version = self.driver.as_ref().and_then(|d| d.api_version());
        let platform_uv = self
            .driver
            .as_ref()
            .is_some_and(|d| d.is_platform_authenticator_available());
        f.debug_struct("PasskeyBackendWindows")
            .field("configured", &self.driver.is_some())
            .field("api_version", &api_version)
            .field("platform_uv_available", &platform_uv)
            .finish()
    }
}

impl PasskeyBackendWindows {
    /// Construct an unconfigured Windows backend that fails closed after request validation.
    pub fn unconfigured() -> Self {
        Self { driver: None }
    }

    /// Construct a Windows backend connected to an explicit [`WindowsWebAuthnDriver`].
    pub fn with_driver(driver: Arc<dyn WindowsWebAuthnDriver>) -> Self {
        Self {
            driver: Some(driver),
        }
    }

    /// Construct the system Windows backend backed by `webauthn.dll`.
    #[cfg(target_os = "windows")]
    pub fn system() -> Self {
        Self::with_driver(Arc::new(
            super::windows_ffi::NativeWindowsWebAuthnDriver::load_system(),
        ))
    }

    // discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
    #[allow(clippy::result_large_err)]
    fn ready_driver(&self) -> Result<&Arc<dyn WindowsWebAuthnDriver>, PasskeyError> {
        let Some(driver) = self.driver.as_ref() else {
            return Err(PasskeyError::BridgeUnavailable {
                detail: "Windows WebAuthn driver is not configured".to_owned(),
            });
        };
        if driver.api_version().is_none_or(|v| v < 1) {
            return Err(PasskeyError::BridgeUnavailable {
                detail: driver.unavailable_reason().unwrap_or_else(|| {
                    "Windows WebAuthn (webauthn.dll) is not available".to_owned()
                }),
            });
        }
        Ok(driver)
    }
}

#[async_trait]
impl PasskeyBackend for PasskeyBackendWindows {
    fn status(&self) -> PasskeyBackendStatus {
        match self.driver.as_ref() {
            None => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::Windows,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some("Windows WebAuthn driver is not configured".to_owned()),
            },
            Some(driver) if driver.api_version().is_none_or(|v| v < 1) => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::Windows,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some(driver.unavailable_reason().unwrap_or_else(|| {
                    "Windows WebAuthn (webauthn.dll) is not available".to_owned()
                })),
            },
            Some(driver) if !driver.is_platform_authenticator_available() => PasskeyBackendStatus {
                available: false,
                platform: PasskeyPlatform::Windows,
                supports_assertion: false,
                supports_registration: false,
                requires_user_presence: true,
                unavailable_reason: Some(driver.unavailable_reason().unwrap_or_else(|| {
                    "Windows Hello platform authenticator is not configured".to_owned()
                })),
            },
            Some(_) => PasskeyBackendStatus {
                available: true,
                platform: PasskeyPlatform::Windows,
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
        let driver = self.ready_driver()?;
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
        let response =
            tokio::time::timeout(timeout, driver.get_assertion(request, client_data_json))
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
        let driver = self.ready_driver()?;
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
        let response =
            tokio::time::timeout(timeout, driver.make_credential(request, client_data_json))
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
