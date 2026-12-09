//! The macOS bridge backend, the fail-closed unsupported backend and the per-OS default.

use super::*;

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
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(UnsupportedPasskeyBackend::for_current_platform())
    }
}
