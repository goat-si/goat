use super::*;
use crate::secrets::blocked_hosts::{BlockedHostCategory, NEEDS_HUMAN_STATUS};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};

fn b64(byte: u8, len: usize) -> String {
    URL_SAFE_NO_PAD.encode(vec![byte; len])
}

fn auth_data_for(rp_id: &str, flags: u8, attested: bool) -> Vec<u8> {
    let mut out = Sha256::digest(rp_id.as_bytes()).to_vec();
    out.push(flags);
    out.extend_from_slice(&1u32.to_be_bytes());
    if attested {
        out.extend_from_slice(&[0xAB; 16]);
        out.extend_from_slice(&16u16.to_be_bytes());
        out.extend_from_slice(&[0x51; 16]);
    }
    out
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
    MissingUp,
    MissingUv,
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
        let d = Self {
            transport,
            mode,
            calls: Arc::clone(&calls),
        };
        (d, calls)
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
        req: PasskeyAssertionRequest,
        cd: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (mut cred, mut cd_b64, mut ad) = (
            b64(0x11, 16),
            URL_SAFE_NO_PAD.encode(&cd),
            auth_data_for(&req.rp_id, 0x05, false),
        );
        match self.mode {
            MockLinuxMode::Slow(delay) => {
                // discipline-allow: test-fixed-sleep test runs under tokio paused clock
                tokio::time::sleep(delay).await;
                return Err(PasskeyError::TimedOut);
            }
            MockLinuxMode::WrongCredentialId => cred = b64(0x88, 16),
            MockLinuxMode::TamperedOrigin => {
                cd_b64 = URL_SAFE_NO_PAD.encode(format!(
                    r#"{{"type":"webauthn.get","challenge":"{}","origin":"https://attacker.example","crossOrigin":false}}"#,
                    req.challenge_b64url
                ));
            }
            MockLinuxMode::TamperedCrossOrigin => {
                cd_b64 = URL_SAFE_NO_PAD.encode(format!(
                    r#"{{"type":"webauthn.get","challenge":"{}","origin":"https://app.example.com","crossOrigin":true}}"#,
                    req.challenge_b64url
                ));
            }
            MockLinuxMode::MissingUp => ad = auth_data_for(&req.rp_id, 0x04, false),
            MockLinuxMode::MissingUv => ad = auth_data_for(&req.rp_id, 0x01, false),
            MockLinuxMode::Success => {}
        }
        Ok(PasskeyAssertionResponse {
            credential_id_b64url: cred,
            client_data_json_b64url: cd_b64,
            authenticator_data_b64url: URL_SAFE_NO_PAD.encode(&ad),
            signature_b64url: b64(0x30, 64),
            user_handle_b64url: Some(b64(0x41, 16)),
        })
    }

    async fn register(
        &self,
        req: PasskeyRegistrationRequest,
        cd: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let ad = auth_data_for(&req.rp_id, 0x45, true);
        let att_obj =
            apply_attestation_conveyance(req.attestation, "packed", &[0xA1, 0x61, 0x61, 0x01], &ad);
        Ok(PasskeyRegistrationResponse {
            credential_id_b64url: b64(0x51, 16),
            client_data_json_b64url: URL_SAFE_NO_PAD.encode(&cd),
            attestation_object_b64url: URL_SAFE_NO_PAD.encode(&att_obj),
            transports: vec!["usb".to_owned()],
        })
    }
}

#[tokio::test]
async fn linux_backend_portal_fido2_policy_flags_tamper_and_fail_closed() {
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
        assert!(
            signal.status == NEEDS_HUMAN_STATUS
                && signal.category == BlockedHostCategory::IdentityProvider
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let st = backend.status();
        assert!(st.available && st.platform == PasskeyPlatform::Linux && st.requires_user_presence);
        backend
            .assert(assertion_req("example.com", "https://app.example.com"))
            .await
            .unwrap();
        let reg = backend
            .register(registration_req("example.com", "https://app.example.com"))
            .await
            .unwrap();
        assert_eq!(reg.transports, vec!["usb"]);
    }

    let bad = PasskeyError::Internal {
        code: "bridge_invalid_response",
    };
    for (mode, expected) in [
        (MockLinuxMode::TamperedOrigin, bad.clone()),
        (MockLinuxMode::TamperedCrossOrigin, bad.clone()),
        (MockLinuxMode::WrongCredentialId, bad),
        (
            MockLinuxMode::MissingUp,
            PasskeyError::HumanPresenceRequired,
        ),
        (
            MockLinuxMode::MissingUv,
            PasskeyError::HumanPresenceRequired,
        ),
    ] {
        let (driver, _) = MockLinuxDriver::new(LinuxPasskeyTransport::Fido2Hid, mode);
        let err = PasskeyBackendLinux::with_driver(Arc::new(driver))
            .assert(assertion_req("example.com", "https://app.example.com"))
            .await
            .unwrap_err();
        assert_eq!(err, expected);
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
async fn linux_backend_timeout_conveyance_portal_json_and_fido2_errors() {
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
    for (code, want) in [
        (0x2d, PasskeyError::UserCancelled),
        (0x2f, PasskeyError::TimedOut),
        (0x2e, PasskeyError::CredentialNotFound),
        (0x36, PasskeyError::HumanPresenceRequired),
    ] {
        assert_eq!(map_fido2_error(code), want);
    }

    // AttestationConveyance::None strips fmt/attStmt and zeros AAGUID bytes 37..53.
    let raw_ad = auth_data_for("example.com", 0x45, true);
    let stmt = [0xA1, 0x61, 0x78, 0x01];
    let none_cbor =
        apply_attestation_conveyance(AttestationConveyance::None, "packed", &stmt, &raw_ad);
    assert!(
        none_cbor.windows(4).any(|w| w == b"none") && !none_cbor.windows(6).any(|w| w == b"packed")
    );
    let none_ad = extract_cbor_attestation_auth_data(&none_cbor).unwrap();
    assert_eq!(&none_ad[37..53], &[0u8; 16]);
    let direct_cbor =
        apply_attestation_conveyance(AttestationConveyance::Direct, "packed", &stmt, &raw_ad);
    assert!(direct_cbor.windows(6).any(|w| w == b"packed"));
    assert_eq!(
        &extract_cbor_attestation_auth_data(&direct_cbor).unwrap()[37..53],
        &[0xAB; 16]
    );

    // Linux Desktop Portal request JSON, status mapping, and response parsing (requires clientDataJSON).
    let req_a = assertion_req("example.com", "https://app.example.com");
    let req_r = registration_req("example.com", "https://app.example.com");
    let a_json: serde_json::Value =
        serde_json::from_str(&build_linux_portal_assertion_request_json(&req_a)).unwrap();
    assert_eq!(a_json["rpId"], "example.com");
    assert_eq!(a_json["allowCredentials"][0]["type"], "public-key");
    let r_json: serde_json::Value =
        serde_json::from_str(&build_linux_portal_registration_request_json(&req_r)).unwrap();
    assert_eq!(r_json["rp"]["id"], "example.com");
    assert_eq!(r_json["attestation"], "none");
    assert!(map_linux_portal_response_code(0, None).is_ok());
    assert_eq!(
        map_linux_portal_response_code(1, None).unwrap_err(),
        PasskeyError::UserCancelled
    );
    assert_eq!(
        map_linux_portal_response_code(2, Some("xyz.iinuwa.credentialsd.SecurityError"))
            .unwrap_err(),
        PasskeyError::OriginRpIdMismatch
    );
    assert_eq!(
        map_linux_portal_response_code(2, Some("xyz.iinuwa.credentialsd.ConstraintError"))
            .unwrap_err(),
        PasskeyError::HumanPresenceRequired
    );

    let cd_get = URL_SAFE_NO_PAD.encode(
        build_client_data_json("webauthn.get", &req_a.challenge_b64url, &req_a.origin).unwrap(),
    );
    let cd_create = URL_SAFE_NO_PAD.encode(
        build_client_data_json("webauthn.create", &req_r.challenge_b64url, &req_r.origin).unwrap(),
    );
    let portal_assert = serde_json::json!({
        "rawId": b64(0x11, 16),
        "response": {
            "clientDataJSON": cd_get,
            "authenticatorData": URL_SAFE_NO_PAD.encode(auth_data_for("example.com", 0x05, false)),
            "signature": b64(0x30, 64),
            "userHandle": b64(0x41, 16)
        }
    })
    .to_string();
    let parsed_assert = parse_linux_portal_assertion_json(&portal_assert).unwrap();
    assert_eq!(parsed_assert.credential_id_b64url, b64(0x11, 16));
    assert_eq!(parsed_assert.client_data_json_b64url, cd_get);
    let missing_cd_assert = serde_json::json!({
        "rawId": b64(0x11, 16),
        "response": {
            "authenticatorData": URL_SAFE_NO_PAD.encode(auth_data_for("example.com", 0x05, false)),
            "signature": b64(0x30, 64)
        }
    })
    .to_string();
    assert_eq!(
        parse_linux_portal_assertion_json(&missing_cd_assert).unwrap_err(),
        PasskeyError::Internal {
            code: "bridge_invalid_response"
        }
    );

    let portal_reg = serde_json::json!({
        "id": b64(0x51, 16),
        "response": {
            "clientDataJSON": cd_create,
            "attestationObject": URL_SAFE_NO_PAD.encode(&none_cbor),
            "transports": ["internal", "hybrid"]
        }
    })
    .to_string();
    let parsed_reg = parse_linux_portal_registration_json(&portal_reg).unwrap();
    assert_eq!(parsed_reg.transports, vec!["internal", "hybrid"]);
    assert_eq!(parsed_reg.client_data_json_b64url, cd_create);
    let missing_cd_reg = serde_json::json!({
        "id": b64(0x51, 16),
        "response": {
            "attestationObject": URL_SAFE_NO_PAD.encode(&none_cbor)
        }
    })
    .to_string();
    assert_eq!(
        parse_linux_portal_registration_json(&missing_cd_reg).unwrap_err(),
        PasskeyError::Internal {
            code: "bridge_invalid_response"
        }
    );
}
