use super::*;
use crate::secrets::blocked_hosts::{BlockedHostCategory, NEEDS_HUMAN_STATUS};
use std::sync::atomic::{AtomicUsize, Ordering};

fn b64(byte: u8, len: usize) -> String {
    URL_SAFE_NO_PAD.encode(vec![byte; len])
}

fn assertion_req(rp_id: &str, origin: &str) -> PasskeyAssertionRequest {
    PasskeyAssertionRequest {
        rp_id: rp_id.to_owned(),
        origin: origin.to_owned(),
        challenge_b64url: b64(0x42, 32),
        allow_credential_ids_b64url: vec![b64(0x11, 16)],
        user_verification: UserVerificationRequirement::Required,
        timeout_ms: 30_000,
    }
}

fn registration_req(rp_id: &str, origin: &str) -> PasskeyRegistrationRequest {
    PasskeyRegistrationRequest {
        rp_id: rp_id.to_owned(),
        rp_name: "Example Corp".to_owned(),
        origin: origin.to_owned(),
        challenge_b64url: b64(0x42, 32),
        user_id_b64url: b64(0x77, 16),
        user_name: "alice@example.com".to_owned(),
        user_display_name: "Alice Example".to_owned(),
        resident_key: ResidentKeyRequirement::Preferred,
        user_verification: UserVerificationRequirement::Required,
        attestation: AttestationConveyance::None,
        timeout_ms: 30_000,
    }
}

enum MockLinuxMode {
    Success,
    TamperedOrigin,
    TamperedCrossOrigin,
    WrongCredentialId,
    Slow(Duration),
}

struct MockLinuxDriver {
    transport: LinuxPasskeyTransport,
    mode: MockLinuxMode,
    calls: Arc<AtomicUsize>,
}

impl MockLinuxDriver {
    fn new(transport: LinuxPasskeyTransport, mode: MockLinuxMode) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                transport,
                mode,
                calls: Arc::clone(&calls),
            },
            calls,
        )
    }
}

#[async_trait]
impl LinuxPasskeyDriver for MockLinuxDriver {
    fn transport(&self) -> LinuxPasskeyTransport {
        self.transport
    }

    fn unavailable_reason(&self) -> Option<String> {
        (self.transport == LinuxPasskeyTransport::Unavailable)
            .then(|| "no portal or FIDO2 device".to_owned())
    }

    async fn assert(
        &self,
        request: PasskeyAssertionRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            MockLinuxMode::Slow(delay) => {
                // discipline-allow: test-fixed-sleep test runs under tokio paused clock
                tokio::time::sleep(delay).await;
                Err(PasskeyError::TimedOut)
            }
            MockLinuxMode::WrongCredentialId => Ok(PasskeyAssertionResponse {
                credential_id_b64url: b64(0x88, 16),
                client_data_json_b64url: URL_SAFE_NO_PAD.encode(&client_data_json),
                authenticator_data_b64url: b64(0x20, 37),
                signature_b64url: b64(0x30, 64),
                user_handle_b64url: None,
            }),
            MockLinuxMode::TamperedOrigin => Ok(PasskeyAssertionResponse {
                credential_id_b64url: b64(0x11, 16),
                client_data_json_b64url: URL_SAFE_NO_PAD.encode(
                    serde_json::json!({
                        "type": "webauthn.get",
                        "challenge": request.challenge_b64url,
                        "origin": "https://attacker.example",
                        "crossOrigin": false,
                    })
                    .to_string(),
                ),
                authenticator_data_b64url: b64(0x20, 37),
                signature_b64url: b64(0x30, 64),
                user_handle_b64url: None,
            }),
            MockLinuxMode::TamperedCrossOrigin => Ok(PasskeyAssertionResponse {
                credential_id_b64url: b64(0x11, 16),
                client_data_json_b64url: URL_SAFE_NO_PAD.encode(
                    serde_json::json!({
                        "type": "webauthn.get",
                        "challenge": request.challenge_b64url,
                        "origin": "https://app.example.com",
                        "crossOrigin": true,
                    })
                    .to_string(),
                ),
                authenticator_data_b64url: b64(0x20, 37),
                signature_b64url: b64(0x30, 64),
                user_handle_b64url: None,
            }),
            MockLinuxMode::Success => Ok(PasskeyAssertionResponse {
                credential_id_b64url: b64(0x11, 16),
                client_data_json_b64url: URL_SAFE_NO_PAD.encode(&client_data_json),
                authenticator_data_b64url: b64(0x20, 37),
                signature_b64url: b64(0x30, 64),
                user_handle_b64url: Some(b64(0x41, 16)),
            }),
        }
    }

    async fn register(
        &self,
        _request: PasskeyRegistrationRequest,
        client_data_json: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let att_obj = encode_cbor_attestation_object("none", &[], &[0xAA; 37]);
        Ok(PasskeyRegistrationResponse {
            credential_id_b64url: b64(0x51, 16),
            client_data_json_b64url: URL_SAFE_NO_PAD.encode(&client_data_json),
            attestation_object_b64url: URL_SAFE_NO_PAD.encode(&att_obj),
            transports: vec!["usb".to_owned()],
        })
    }
}

#[tokio::test]
async fn linux_backend_portal_fido2_policy_tamper_and_fail_closed() {
    for transport in [
        LinuxPasskeyTransport::DesktopPortal,
        LinuxPasskeyTransport::Fido2Hid,
    ] {
        let (driver, calls) = MockLinuxDriver::new(transport, MockLinuxMode::Success);
        let backend = PasskeyBackendLinux::with_driver(Arc::new(driver));
        assert_eq!(
            backend
                .assert(assertion_req("example.com", "https://evil-example.com"))
                .await
                .unwrap_err(),
            PasskeyError::OriginRpIdMismatch
        );
        let err = backend
            .assert(assertion_req("google.com", "https://www.google.com"))
            .await
            .unwrap_err();
        assert!(err.needs_human() && err.code() == BLOCKED_HOST_CODE);
        let PasskeyError::BlockedOrigin { signal } = err else {
            panic!("expected BlockedOrigin, got {err:?}");
        };
        assert_eq!(signal.status, NEEDS_HUMAN_STATUS);
        assert_eq!(signal.category, BlockedHostCategory::IdentityProvider);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let status = backend.status();
        assert!(
            status.available
                && status.platform == PasskeyPlatform::Linux
                && status.requires_user_presence
        );
        backend
            .assert(assertion_req("example.com", "https://app.example.com"))
            .await
            .expect("Linux assertion should succeed");
        let reg = backend
            .register(registration_req("example.com", "https://app.example.com"))
            .await
            .expect("Linux registration should succeed");
        assert_eq!(reg.transports, vec!["usb"]);
    }

    for mode in [
        MockLinuxMode::TamperedOrigin,
        MockLinuxMode::TamperedCrossOrigin,
        MockLinuxMode::WrongCredentialId,
    ] {
        let (driver, _) = MockLinuxDriver::new(LinuxPasskeyTransport::Fido2Hid, mode);
        let err = PasskeyBackendLinux::with_driver(Arc::new(driver))
            .assert(assertion_req("example.com", "https://app.example.com"))
            .await
            .unwrap_err();
        assert_eq!(
            err,
            PasskeyError::Internal {
                code: "bridge_invalid_response"
            }
        );
    }

    let (unavail_driver, _) =
        MockLinuxDriver::new(LinuxPasskeyTransport::Unavailable, MockLinuxMode::Success);
    let unavail = PasskeyBackendLinux::with_driver(Arc::new(unavail_driver));
    assert!(!unavail.status().available);
    assert!(matches!(
        unavail
            .assert(assertion_req("example.com", "https://app.example.com"))
            .await,
        Err(PasskeyError::BridgeUnavailable { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn linux_backend_timeout_fido2_errors_and_cbor_attestation() {
    let (lin_d, _) = MockLinuxDriver::new(
        LinuxPasskeyTransport::DesktopPortal,
        MockLinuxMode::Slow(Duration::from_secs(120)),
    );
    let mut req = assertion_req("example.com", "https://app.example.com");
    req.timeout_ms = MIN_TIMEOUT_MS;
    assert_eq!(
        PasskeyBackendLinux::with_driver(Arc::new(lin_d))
            .assert(req)
            .await
            .unwrap_err(),
        PasskeyError::TimedOut
    );
    assert_eq!(map_fido2_error(0x2d), PasskeyError::UserCancelled);
    assert_eq!(map_fido2_error(0x2f), PasskeyError::TimedOut);
    assert_eq!(map_fido2_error(0x2e), PasskeyError::CredentialNotFound);
    assert_eq!(map_fido2_error(0x36), PasskeyError::HumanPresenceRequired);
    assert!(matches!(
        map_fido2_error(0x02),
        PasskeyError::InvalidRequest { .. }
    ));
    assert!(matches!(
        map_fido2_error(0x26),
        PasskeyError::BridgeUnavailable { .. }
    ));

    let cbor = encode_cbor_attestation_object("none", &[], &[1, 2, 3, 4]);
    assert_eq!(cbor[0], 0xA3);
    assert!(cbor.windows(3).any(|w| w == b"fmt"));
    assert!(cbor.windows(7).any(|w| w == b"attStmt"));
    assert!(cbor.windows(8).any(|w| w == b"authData"));
    assert!(cbor.ends_with(&[0x44, 1, 2, 3, 4]));
}
