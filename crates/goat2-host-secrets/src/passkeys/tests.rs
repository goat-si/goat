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

        let bridge = UnixSocketMacPasskeyBridge::new(sock.clone(), Some(expected_token.to_owned()));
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
        let missing_bridge = UnixSocketMacPasskeyBridge::new(dir.path().join("nope.sock"), None);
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

    #[tokio::test]
    async fn the_bridge_checks_its_peer_only_in_a_free_place() {
        use crate::peer_check::PeerChecks;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bridge.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        let (stream, _peer) = tokio::net::UnixStream::pair().expect("pair");

        type Bridge = UnixSocketMacPasskeyBridge;
        let free = PeerChecks::new(1, Duration::from_secs(10));
        assert!(Bridge::verify_peer(&free, &stream).await.is_ok());
        let socket = Bridge::verify_socket_security_async(&free, path.clone()).await;
        assert!(socket.is_ok());

        // Every place is taken by a stalled check: the peer stays unverified, and the call ends.
        let taken = PeerChecks::new(0, Duration::from_millis(20));
        let refused = [
            Bridge::verify_peer(&taken, &stream).await,
            Bridge::verify_socket_security_async(&taken, path).await,
        ];
        for result in refused {
            assert!(matches!(
                result,
                Err(PasskeyError::BridgeUnavailable { .. })
            ));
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
