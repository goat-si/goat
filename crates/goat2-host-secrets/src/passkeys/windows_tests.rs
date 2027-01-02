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
        out.extend_from_slice(&[0xAA; 16]);
        out.extend_from_slice(&16u16.to_be_bytes());
        out.extend_from_slice(&[0x50; 16]);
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

enum MockWinMode {
    Ok,
    BadOrigin,
    CrossOrigin,
    WrongCred,
    MissingUp,
    MissingUv,
    WrongRpHash,
    Cancel,
    Slow(Duration),
}

struct MockWinDriver(MockWinMode, Arc<AtomicUsize>);

fn mock_cd(challenge: &str, origin: &str, cross: bool) -> String {
    URL_SAFE_NO_PAD.encode(format!(
        r#"{{"type":"webauthn.get","challenge":"{challenge}","origin":"{origin}","crossOrigin":{cross}}}"#
    ))
}

#[async_trait]
impl WindowsWebAuthnDriver for MockWinDriver {
    fn api_version(&self) -> Option<u32> {
        Some(7)
    }
    fn is_platform_authenticator_available(&self) -> bool {
        true
    }
    fn unavailable_reason(&self) -> Option<String> {
        None
    }

    async fn get_assertion(
        &self,
        req: PasskeyAssertionRequest,
        cd: Vec<u8>,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        let (mut cred, mut cd_b64, mut ad) = (
            b64(0x11, 16),
            URL_SAFE_NO_PAD.encode(&cd),
            auth_data_for(&req.rp_id, 0x05, false),
        );
        match self.0 {
            MockWinMode::Cancel => return Err(PasskeyError::UserCancelled),
            MockWinMode::Slow(d) => {
                // discipline-allow: test-fixed-sleep test runs under tokio paused clock
                tokio::time::sleep(d).await;
                return Err(PasskeyError::TimedOut);
            }
            MockWinMode::BadOrigin => {
                cd_b64 = mock_cd(&req.challenge_b64url, "https://evil.example", false);
            }
            MockWinMode::CrossOrigin => {
                cd_b64 = mock_cd(&req.challenge_b64url, "https://app.example.com", true);
            }
            MockWinMode::WrongCred => cred = b64(0x99, 16),
            MockWinMode::MissingUp => ad = auth_data_for(&req.rp_id, 0x04, false),
            MockWinMode::MissingUv => ad = auth_data_for(&req.rp_id, 0x01, false),
            MockWinMode::WrongRpHash => ad = auth_data_for("evil.example", 0x05, false),
            MockWinMode::Ok => {}
        }
        Ok(PasskeyAssertionResponse {
            credential_id_b64url: cred,
            client_data_json_b64url: cd_b64,
            authenticator_data_b64url: URL_SAFE_NO_PAD.encode(&ad),
            signature_b64url: b64(0x30, 64),
            user_handle_b64url: Some(b64(0x40, 16)),
        })
    }

    async fn make_credential(
        &self,
        req: PasskeyRegistrationRequest,
        cd: Vec<u8>,
    ) -> Result<PasskeyRegistrationResponse, PasskeyError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        let ad = auth_data_for(&req.rp_id, 0x45, true);
        let att_obj = apply_attestation_conveyance(req.attestation, "none", &[], &ad);
        Ok(PasskeyRegistrationResponse {
            credential_id_b64url: b64(0x50, 16),
            client_data_json_b64url: URL_SAFE_NO_PAD.encode(&cd),
            attestation_object_b64url: URL_SAFE_NO_PAD.encode(&att_obj),
            transports: vec!["internal".to_owned(), "hybrid".to_owned()],
        })
    }
}

fn win_backend(mode: MockWinMode) -> (PasskeyBackendWindows, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let b = PasskeyBackendWindows::with_driver(Arc::new(MockWinDriver(mode, Arc::clone(&calls))));
    (b, calls)
}

#[tokio::test]
async fn windows_backend_enforces_policy_flags_tamper_and_round_trip() {
    let (configured, calls) = win_backend(MockWinMode::Ok);
    let unconfigured = PasskeyBackendWindows::unconfigured();
    let (idp, pay) = (
        BlockedHostCategory::IdentityProvider,
        BlockedHostCategory::PaymentCheckout,
    );
    for backend in [&configured, &unconfigured] {
        let bad = assertion_req("example.com", "https://evil-example.com");
        assert_eq!(
            backend.assert(bad).await.unwrap_err(),
            PasskeyError::OriginRpIdMismatch
        );
        for (rp, origin, cat) in [
            ("accounts.google.com", "https://accounts.google.com", idp),
            ("google.com", "https://www.google.com", idp),
            ("stripe.com", "https://checkout.stripe.com", pay),
        ] {
            let err = backend.assert(assertion_req(rp, origin)).await.unwrap_err();
            assert!(err.needs_human() && err.code() == BLOCKED_HOST_CODE);
            let PasskeyError::BlockedOrigin { signal } = err else {
                panic!("expected BlockedOrigin, got {err:?}");
            };
            assert!(signal.status == NEEDS_HUMAN_STATUS && signal.category == cat);
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let st = configured.status();
    assert!(st.available && st.platform == PasskeyPlatform::Windows && st.requires_user_presence);
    let res = configured
        .assert(assertion_req("example.com", "https://app.example.com:443/"))
        .await
        .unwrap();
    let cd: serde_json::Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(&res.client_data_json_b64url)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cd["origin"], "https://app.example.com");
    let reg = configured
        .register(registration_req("example.com", "https://app.example.com"))
        .await
        .unwrap();
    assert_eq!(reg.transports, vec!["internal", "hybrid"]);

    let bad_resp = PasskeyError::Internal {
        code: "bridge_invalid_response",
    };
    for (mode, expected) in [
        (MockWinMode::BadOrigin, bad_resp.clone()),
        (MockWinMode::CrossOrigin, bad_resp.clone()),
        (MockWinMode::WrongCred, bad_resp),
        (MockWinMode::MissingUp, PasskeyError::HumanPresenceRequired),
        (MockWinMode::MissingUv, PasskeyError::HumanPresenceRequired),
        (MockWinMode::WrongRpHash, PasskeyError::OriginRpIdMismatch),
        (MockWinMode::Cancel, PasskeyError::UserCancelled),
    ] {
        let req = assertion_req("example.com", "https://app.example.com");
        assert_eq!(win_backend(mode).0.assert(req).await.unwrap_err(), expected);
    }
    let unavail = unconfigured
        .assert(assertion_req("example.com", "https://app.example.com"))
        .await;
    assert!(matches!(
        unavail,
        Err(PasskeyError::BridgeUnavailable { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn windows_backend_enforces_timeout_session0_and_hresult_mappers() {
    assert!(!is_interactive_windows_session(0, true));
    assert!(!is_interactive_windows_session(1, false));
    assert!(is_interactive_windows_session(1, true));

    let mut req = assertion_req("example.com", "https://app.example.com");
    req.timeout_ms = MIN_TIMEOUT_MS;
    let slow = win_backend(MockWinMode::Slow(Duration::from_secs(120))).0;
    assert_eq!(slow.assert(req).await.unwrap_err(), PasskeyError::TimedOut);
    for (hr, want) in [
        (WIN_NTE_USER_CANCELLED, PasskeyError::UserCancelled),
        (WIN_HRESULT_ERROR_CANCELLED, PasskeyError::UserCancelled),
        (WIN_HRESULT_ERROR_TIMEOUT, PasskeyError::TimedOut),
        (WIN_NTE_NOT_FOUND, PasskeyError::CredentialNotFound),
        (WIN_E_ACCESSDENIED, PasskeyError::HumanPresenceRequired),
    ] {
        assert_eq!(map_windows_hresult(hr), want);
    }
    assert!(matches!(
        map_windows_hresult(WIN_NTE_INVALID_PARAMETER),
        PasskeyError::InvalidRequest { .. }
    ));
    assert!(matches!(
        map_windows_hresult(WIN_NTE_NOT_SUPPORTED),
        PasskeyError::BridgeUnavailable { .. }
    ));
    assert_eq!(
        decode_windows_transports(0x01 | 0x10 | 0x20),
        vec!["usb", "internal", "hybrid"]
    );
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn windows_system_backend_loads_webauthn_dll_and_enforces_policy_without_prompting() {
    assert!(
        NativeWindowsWebAuthnDriver::load_system()
            .api_version()
            .is_some_and(|v| v >= 1)
    );
    let backend = default_passkey_backend();
    let st = backend.status();
    assert!(st.platform == PasskeyPlatform::Windows && st.requires_user_presence);
    let bad = assertion_req("example.com", "https://evil-example.com");
    assert_eq!(
        backend.assert(bad).await.unwrap_err(),
        PasskeyError::OriginRpIdMismatch
    );
    let idp = assertion_req("accounts.google.com", "https://accounts.google.com");
    let err = backend.assert(idp).await.unwrap_err();
    assert!(matches!(err, PasskeyError::BlockedOrigin { .. }) && err.needs_human());
}
