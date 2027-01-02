use super::*;
use crate::secrets::blocked_hosts::{BlockedHostCategory, NEEDS_HUMAN_STATUS};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn rp_and_origin_psl_policy() {
    for (rp, origin) in [
        ("com", "https://com"),
        ("com", "https://example.com"),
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
        let assertion = validate_assertion_request(&assertion_request_for(rp, origin));
        let registration = validate_registration_request(&registration_request_for(rp, origin));
        for (check, result) in [
            ("rp_id", validate_rp_id(rp)),
            ("assertion request", assertion),
            ("registration request", registration),
        ] {
            assert_invalid_request(&format!("{check} {rp} {origin}"), result);
        }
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
        let assertion = validate_assertion_request(&assertion_request_for(rp, origin));
        assert!(assertion.is_ok(), "assertion request {rp} {origin}");
    }
    for (rp, origin) in [
        ("example.com", "https://evil-example.com"),
        ("a.example.com", "https://b.example.com"),
        ("sub.example.com", "https://example.com"),
        ("localhost", "https://example.com"),
    ] {
        let policy = validate_origin_and_policy(origin, rp);
        let assertion = validate_assertion_request(&assertion_request_for(rp, origin));
        for (check, result) in [("origin", policy), ("assertion request", assertion)] {
            let mismatch = Err(PasskeyError::OriginRpIdMismatch);
            assert_eq!(result, mismatch, "{check} {rp} {origin}");
        }
    }
    for origin in [
        "https://app.localhost",
        "http://example.com",
        "https://example.com/a/..",
        "https://127.0.0.1",
        "https://[::1]",
        "https://192.168.1.5",
    ] {
        assert_invalid_request(origin, validate_origin_and_policy(origin, "localhost"));
    }
}

#[track_caller]
fn assert_invalid_request(case: &str, result: Result<(), PasskeyError>) {
    assert!(
        matches!(result, Err(PasskeyError::InvalidRequest { .. })),
        "{case}: {result:?}"
    );
}

#[track_caller]
fn assert_bridge_unavailable<T: fmt::Debug>(case: &str, result: Result<T, PasskeyError>) {
    assert!(
        matches!(result, Err(PasskeyError::BridgeUnavailable { .. })),
        "{case}: {result:?}"
    );
}

/// Marked value for a field that must never be rendered. The marker makes any leak detectable.
fn canary(field: &str) -> String {
    format!("CANARY {field}")
}

#[track_caller]
fn assert_no_canary_leaks(rendered_outputs: &[String]) {
    for rendered in rendered_outputs {
        assert!(!rendered.contains("CANARY"), "canary leaked: {rendered}");
    }
}

#[track_caller]
fn assert_protocol_mismatch(case: &str, result: Result<(), PasskeyError>) {
    let code = "bridge_protocol_mismatch";
    assert_eq!(result, Err(PasskeyError::Internal { code }), "{case}");
}

fn b64_fill(byte: u8, len: usize) -> String {
    URL_SAFE_NO_PAD.encode(vec![byte; len])
}

fn assertion_request_for(rp_id: &str, origin: &str) -> PasskeyAssertionRequest {
    PasskeyAssertionRequest {
        rp_id: rp_id.to_owned(),
        origin: origin.to_owned(),
        challenge_b64url: b64_fill(0x42, 32),
        allow_credential_ids_b64url: vec![b64_fill(0x11, 16)],
        user_verification: UserVerificationRequirement::Required,
        timeout_ms: 30_000,
    }
}

fn sample_assertion_request() -> PasskeyAssertionRequest {
    assertion_request_for("example.com", "https://app.example.com")
}

fn registration_request_for(rp_id: &str, origin: &str) -> PasskeyRegistrationRequest {
    PasskeyRegistrationRequest {
        rp_id: rp_id.to_owned(),
        rp_name: "Example Corp".to_owned(),
        origin: origin.to_owned(),
        challenge_b64url: b64_fill(0x42, 32),
        user_id_b64url: b64_fill(0x77, 16),
        user_name: "alice@example.com".to_owned(),
        user_display_name: "Alice Example".to_owned(),
        resident_key: ResidentKeyRequirement::Preferred,
        user_verification: UserVerificationRequirement::Required,
        attestation: AttestationConveyance::None,
        timeout_ms: 30_000,
    }
}

fn sample_registration_request() -> PasskeyRegistrationRequest {
    registration_request_for("example.com", "https://app.example.com")
}

fn sample_assertion_response() -> PasskeyAssertionResponse {
    PasskeyAssertionResponse {
        credential_id_b64url: b64_fill(0x10, 16),
        client_data_json_b64url: URL_SAFE_NO_PAD.encode(br#"{"type":"webauthn.get"}"#),
        authenticator_data_b64url: b64_fill(0x20, 37),
        signature_b64url: b64_fill(0x30, 64),
        user_handle_b64url: Some(b64_fill(0x40, 16)),
    }
}

fn sample_registration_response() -> PasskeyRegistrationResponse {
    PasskeyRegistrationResponse {
        credential_id_b64url: b64_fill(0x50, 16),
        client_data_json_b64url: URL_SAFE_NO_PAD.encode(br#"{"type":"webauthn.create"}"#),
        attestation_object_b64url: b64_fill(0x60, 48),
        transports: vec!["internal".to_owned(), "hybrid".to_owned()],
    }
}

fn assertion_reply(response: PasskeyAssertionResponse) -> MacPasskeyBridgeResponse {
    MacPasskeyBridgeResponse::Assertion {
        version: MAC_PASSKEY_BRIDGE_VERSION,
        response,
    }
}

fn registration_reply(response: PasskeyRegistrationResponse) -> MacPasskeyBridgeResponse {
    MacPasskeyBridgeResponse::Registration {
        version: MAC_PASSKEY_BRIDGE_VERSION,
        response,
    }
}

fn successful_reply(request: &MacPasskeyBridgeRequest) -> MacPasskeyBridgeResponse {
    match request {
        MacPasskeyBridgeRequest::Assert { .. } => assertion_reply(sample_assertion_response()),
        MacPasskeyBridgeRequest::Register { .. } => {
            registration_reply(sample_registration_response())
        }
    }
}

enum MockMacBridge {
    Success,
    UserCancelled,
    /// Reports `TimedOut` after `delay`, recording that the backend waited for the reply.
    TimesOutAfter {
        delay: Duration,
        replied: Arc<AtomicBool>,
    },
    MismatchedVariant,
    MismatchedVersion,
    NotReady,
}

#[async_trait]
impl MacPasskeyBridge for MockMacBridge {
    fn is_ready(&self) -> bool {
        !matches!(self, Self::NotReady)
    }

    async fn invoke(
        &self,
        request: MacPasskeyBridgeRequest,
    ) -> Result<MacPasskeyBridgeResponse, PasskeyError> {
        match self {
            Self::NotReady => Err(PasskeyError::BridgeUnavailable {
                detail: "not ready".to_owned(),
            }),
            Self::UserCancelled => Err(PasskeyError::UserCancelled),
            Self::TimesOutAfter { delay, replied } => {
                // discipline-allow: test-fixed-sleep every test that reaches this runs on a paused clock
                tokio::time::sleep(*delay).await;
                replied.store(true, Ordering::SeqCst);
                Err(PasskeyError::TimedOut)
            }
            Self::MismatchedVariant => Ok(match request {
                MacPasskeyBridgeRequest::Assert { .. } => {
                    registration_reply(sample_registration_response())
                }
                MacPasskeyBridgeRequest::Register { .. } => {
                    assertion_reply(sample_assertion_response())
                }
            }),
            Self::MismatchedVersion => Ok(MacPasskeyBridgeResponse::Assertion {
                version: MAC_PASSKEY_BRIDGE_VERSION + 1,
                response: sample_assertion_response(),
            }),
            Self::Success => {
                let (MacPasskeyBridgeRequest::Assert { version, .. }
                | MacPasskeyBridgeRequest::Register { version, .. }) = &request;
                assert_eq!(*version, MAC_PASSKEY_BRIDGE_VERSION);
                Ok(successful_reply(&request))
            }
        }
    }
}

fn mock_backend(bridge: MockMacBridge) -> PasskeyBackendMac {
    PasskeyBackendMac::with_bridge(Arc::new(bridge))
}

/// Run a valid assertion and a valid registration, keeping only how each one ended.
async fn run_both(backend: &dyn PasskeyBackend) -> [(&'static str, Result<(), PasskeyError>); 2] {
    let assertion = backend.assert(sample_assertion_request()).await;
    let registration = backend.register(sample_registration_request()).await;
    [
        ("assert", assertion.map(drop)),
        ("register", registration.map(drop)),
    ]
}

#[tokio::test]
async fn mac_backend_succeeds_for_assertion_and_registration() {
    let backend = mock_backend(MockMacBridge::Success);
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
    let err = mock_backend(MockMacBridge::UserCancelled)
        .assert(sample_assertion_request())
        .await
        .unwrap_err();
    assert_eq!(err, PasskeyError::UserCancelled);
    assert!(err.needs_human());
    assert_eq!(err.code(), "user_cancelled");

    for (case, backend) in [
        ("unconfigured", PasskeyBackendMac::unconfigured()),
        ("not ready", mock_backend(MockMacBridge::NotReady)),
    ] {
        assert!(!backend.status().available, "{case}");
        for (operation, result) in run_both(&backend).await {
            let code = result.as_ref().map_err(PasskeyError::code);
            assert_eq!(code, Err("bridge_unavailable"), "{case} {operation}");
            assert_bridge_unavailable(&format!("{case} {operation}"), result);
        }
    }

    let variant = mock_backend(MockMacBridge::MismatchedVariant);
    for (operation, result) in run_both(&variant).await {
        assert_protocol_mismatch(&format!("wrong reply kind to {operation}"), result);
    }
    let version = mock_backend(MockMacBridge::MismatchedVersion);
    let result = version.assert(sample_assertion_request()).await;
    assert_protocol_mismatch("newer reply version", result.map(drop));
}

/// Let a minimum-timeout assertion time out on a bridge that takes `delay` to report the timeout
/// itself, and return whether the backend waited for that report.
async fn waits_for_timeout_report_after(delay: Duration) -> bool {
    let replied = Arc::new(AtomicBool::new(false));
    let backend = mock_backend(MockMacBridge::TimesOutAfter {
        delay,
        replied: Arc::clone(&replied),
    });
    let mut req = sample_assertion_request();
    req.timeout_ms = MIN_TIMEOUT_MS;
    let err = backend.assert(req).await.unwrap_err();
    assert_eq!(err, PasskeyError::TimedOut, "{delay:?}");
    assert!(err.needs_human(), "{delay:?}");
    assert_eq!(err.code(), "timed_out", "{delay:?}");
    replied.load(Ordering::SeqCst)
}

#[tokio::test(start_paused = true)]
async fn mac_backend_enforces_request_timeout() {
    assert!(
        !waits_for_timeout_report_after(Duration::from_secs(120)).await,
        "timeout should cancel slow bridge call"
    );
}

#[test]
fn request_validation_rejects_invalid_inputs() {
    type Change = fn(&mut PasskeyAssertionRequest);
    let changes: [(&str, Change); 5] = [
        ("non-HTTPS origin", |req| {
            req.origin = "http://app.example.com".to_owned();
        }),
        ("short challenge (< 16 bytes)", |req| {
            req.challenge_b64url = b64_fill(0x01, 15);
        }),
        ("padded standard-alphabet challenge", |req| {
            req.challenge_b64url = "not+valid/base64url====".to_owned();
        }),
        ("timeout below minimum", |req| {
            req.timeout_ms = MIN_TIMEOUT_MS - 1;
        }),
        ("timeout above maximum", |req| {
            req.timeout_ms = MAX_TIMEOUT_MS + 1;
        }),
    ];
    for (case, change) in changes {
        let mut req = sample_assertion_request();
        change(&mut req);
        assert_invalid_request(case, validate_assertion_request(&req));
    }

    let mut req = sample_registration_request();
    req.user_id_b64url = b64_fill(0x55, 65);
    assert_invalid_request(
        "oversized user_id (> 64 bytes)",
        validate_registration_request(&req),
    );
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

    for (operation, result) in run_both(&backend).await {
        let err = result.expect_err(operation);
        assert_eq!(err.code(), "unsupported_platform", "{operation}");
        assert!(
            matches!(err, PasskeyError::UnsupportedPlatform { .. }),
            "{operation}: {err:?}"
        );
    }

    let default_status = default_passkey_backend().status();
    assert_eq!(default_status.platform, PasskeyPlatform::current());
    assert!(default_status.requires_user_presence);
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    assert!(!default_status.available);
}

#[test]
fn debug_redaction_never_exposes_sensitive_passkey_canaries() {
    let assert_req = PasskeyAssertionRequest {
        challenge_b64url: canary("challenge"),
        allow_credential_ids_b64url: vec![canary("allowed credential")],
        ..sample_assertion_request()
    };
    let reg_req = PasskeyRegistrationRequest {
        challenge_b64url: canary("challenge"),
        user_id_b64url: canary("user id"),
        user_name: canary("user name"),
        user_display_name: canary("user display name"),
        ..sample_registration_request()
    };
    let assert_res = PasskeyAssertionResponse {
        credential_id_b64url: canary("credential id"),
        client_data_json_b64url: canary("client data"),
        authenticator_data_b64url: canary("authenticator data"),
        signature_b64url: canary("signature"),
        user_handle_b64url: Some(canary("user handle")),
    };
    let reg_res = PasskeyRegistrationResponse {
        credential_id_b64url: canary("credential id"),
        client_data_json_b64url: canary("client data"),
        attestation_object_b64url: canary("attestation"),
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
    let validation_err = validate_assertion_request(&assert_req).unwrap_err();
    assert_no_canary_leaks(&[
        format!("{assert_req:?}"),
        format!("{reg_req:?}"),
        format!("{assert_res:?}"),
        format!("{reg_res:?}"),
        format!("{bridge_req_assert:?}"),
        format!("{bridge_req_reg:?}"),
        format!("{:?}", assertion_reply(assert_res)),
        format!("{:?}", registration_reply(reg_res)),
        format!("{validation_err:?}"),
        format!("{validation_err}"),
    ]);
}

#[test]
fn idp_and_payment_sites_are_blocked_including_through_a_parent_domain_rp_id() {
    let identity = BlockedHostCategory::IdentityProvider;
    let payment = BlockedHostCategory::PaymentCheckout;
    let google = "https://accounts.google.com";
    for (rp_id, origin, category) in [
        ("accounts.google.com", google, identity),
        ("google.com", "https://www.google.com", identity),
        ("apple.com", "https://www.apple.com", identity),
        ("microsoft.com", "https://www.microsoft.com", identity),
        ("stripe.com", "https://checkout.stripe.com", payment),
        ("amazon.com", "https://www.amazon.com", identity),
        ("shopify.com", "https://shop.shopify.com", identity),
    ] {
        let assertion = validate_assertion_request(&assertion_request_for(rp_id, origin));
        let registration = validate_registration_request(&registration_request_for(rp_id, origin));
        for (operation, result) in [("assert", assertion), ("register", registration)] {
            let case = format!("{operation} rp_id={rp_id} origin={origin}");
            let err = result.expect_err(&case);
            assert!(err.needs_human(), "{case}");
            assert_eq!(err.code(), BLOCKED_HOST_CODE, "{case}");
            let PasskeyError::BlockedOrigin { signal } = err else {
                panic!("expected BlockedOrigin for {case}, got {err:?}");
            };
            assert_eq!(signal.status, NEEDS_HUMAN_STATUS, "{case}");
            assert_eq!(signal.category, category, "{case}");
        }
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

    fn spawn_bridge_server(
        socket_path: &Path,
        handler: impl Fn(MacPasskeyBridgeWireRequest) -> Option<String> + Send + Sync + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let listener = UnixListener::bind(socket_path).expect("bind unix listener");
        set_owner_only_permissions(socket_path);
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
                    if let Some(reply_line) = handler(wire_req) {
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

    fn reply_line(response: &MacPasskeyBridgeWireResponse) -> Option<String> {
        let json = serde_json::to_string(response).expect("serialize wire response");
        Some(format!("{json}\n"))
    }

    fn ok_line(request_id: String, payload: MacPasskeyBridgeResponse) -> Option<String> {
        reply_line(&MacPasskeyBridgeWireResponse::Ok {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id,
            payload,
        })
    }

    /// Run one assertion through `bridge` against a server that answers with `handler`.
    async fn assert_against_server(
        bridge: UnixSocketMacPasskeyBridge,
        handler: impl Fn(MacPasskeyBridgeWireRequest) -> Option<String> + Send + Sync + 'static,
    ) -> Result<PasskeyAssertionResponse, PasskeyError> {
        let server = spawn_bridge_server(bridge.socket_path().expect("socket path"), handler);
        let backend = PasskeyBackendMac::with_bridge(Arc::new(bridge));
        let result = backend.assert(sample_assertion_request()).await;
        server.abort();
        result
    }

    async fn assert_not_ready(case: &str, bridge: &UnixSocketMacPasskeyBridge) {
        assert!(!bridge.is_ready(), "{case}");
        assert!(!bridge.is_ready_async().await, "{case}");
    }

    #[tokio::test]
    async fn unix_socket_bridge_assertion_and_registration_round_trip() {
        let dir = short_tempdir();
        let sock = dir.path().join("pk.sock");
        let expected_token = "session-token-abc123";

        let server = spawn_bridge_server(&sock, move |wire_req| {
            assert_eq!(wire_req.version, MAC_PASSKEY_BRIDGE_VERSION);
            assert_eq!(wire_req.auth_token.as_deref(), Some(expected_token));
            ok_line(wire_req.request_id, successful_reply(&wire_req.payload))
        });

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
        assert_eq!(assert_res.credential_id_b64url, b64_fill(0x10, 16));

        let reg_res = backend
            .register(sample_registration_request())
            .await
            .expect("registration over unix socket");
        assert_eq!(reg_res.transports, vec!["internal", "hybrid"]);

        server.abort();
    }

    #[tokio::test]
    async fn unix_socket_bridge_maps_auth_and_ceremony_errors_cleanly() {
        use PasskeyError::*;

        type ErrorMatcher = fn(&PasskeyError) -> bool;
        let cases: &[(&str, ErrorMatcher)] = &[
            ("user_cancelled", |e| *e == UserCancelled && e.needs_human()),
            ("timed_out", |e| *e == TimedOut && e.needs_human()),
            ("human_presence_required", |e| {
                *e == HumanPresenceRequired && e.needs_human()
            }),
            ("credential_not_found", |e| {
                *e == CredentialNotFound && !e.needs_human()
            }),
            ("origin_rp_id_mismatch", |e| *e == OriginRpIdMismatch),
            ("invalid_request", |e| matches!(e, InvalidRequest { .. })),
            ("blocked_origin", |e| {
                matches!(e, BlockedOrigin { .. }) && e.needs_human()
            }),
            ("unauthorized", |e| matches!(e, BridgeUnavailable { .. })),
            ("bridge_unavailable", |e| {
                matches!(e, BridgeUnavailable { .. })
            }),
            ("unsupported_platform", |e| {
                matches!(e, UnsupportedPlatform { .. })
            }),
            ("protocol_mismatch", |e| {
                let code = "bridge_protocol_mismatch";
                *e == Internal { code }
            }),
        ];

        let dir = short_tempdir();
        for (idx, (code, predicate)) in cases.iter().enumerate() {
            let sock = dir.path().join(format!("err-{idx}.sock"));
            let bridge = UnixSocketMacPasskeyBridge::new(sock, Some("tok".to_owned()));
            let result = assert_against_server(bridge, |wire_req| {
                reply_line(&MacPasskeyBridgeWireResponse::Error {
                    version: MAC_PASSKEY_BRIDGE_VERSION,
                    request_id: Some(wire_req.request_id),
                    error: MacPasskeyBridgeWireError {
                        code: (*code).to_owned(),
                        detail: Some("bridge detail".to_owned()),
                    },
                })
            });
            let err = result.await.expect_err(code);
            assert!(predicate(&err), "code={code} mapped to {err:?}");
        }
    }

    #[tokio::test]
    async fn unix_socket_bridge_rejects_malformed_oversized_and_mismatched_responses() {
        type Handler = fn(MacPasskeyBridgeWireRequest) -> Option<String>;
        let dir = short_tempdir();
        let bridge_at = |name| UnixSocketMacPasskeyBridge::new(dir.path().join(name), None);
        let cases: [(&str, UnixSocketMacPasskeyBridge, Handler, &str); 4] = [
            (
                "malformed JSON response",
                bridge_at("bad-json.sock"),
                |_| Some("{not valid json\n".to_owned()),
                "bridge_invalid_response",
            ),
            (
                "non-base64url signature in assertion response",
                bridge_at("bad-b64.sock"),
                |wire_req| {
                    let mut response = sample_assertion_response();
                    response.signature_b64url = "not+valid/base64===".to_owned();
                    ok_line(wire_req.request_id, assertion_reply(response))
                },
                "bridge_invalid_response",
            ),
            (
                "oversized response frame",
                bridge_at("big.sock").with_max_response_bytes(256),
                |_| Some(format!("{}\n", "a".repeat(2048))),
                "bridge_response_too_large",
            ),
            (
                "request_id mismatch",
                bridge_at("ver.sock"),
                |_| {
                    let mut response = sample_assertion_response();
                    response.user_handle_b64url = None;
                    let payload = assertion_reply(response);
                    ok_line("wrong-request-id".to_owned(), payload)
                },
                "bridge_protocol_mismatch",
            ),
        ];
        for (case, bridge, handler, code) in cases {
            let result = assert_against_server(bridge, handler).await;
            assert_eq!(result, Err(PasskeyError::Internal { code }), "{case}");
        }

        let result = assert_against_server(bridge_at("eof.sock"), |_| None).await;
        assert_bridge_unavailable("immediate EOF (bridge crashes mid-ceremony)", result);
    }

    #[tokio::test]
    async fn unix_socket_bridge_fails_closed_for_missing_stale_and_unsafe_sockets() {
        let dir = short_tempdir();
        let missing_path = dir.path().join("nope.sock");

        // Stale socket (the file remains on disk, nothing listens behind it)
        let stale_path = dir.path().join("stale.sock");
        make_stale_socket(&stale_path);

        let unsafe_path = dir.path().join("unsafe.sock");
        let _unsafe_listener = UnixListener::bind(&unsafe_path).expect("bind unsafe");
        std::fs::set_permissions(&unsafe_path, std::fs::Permissions::from_mode(0o660))
            .expect("chmod 0660");

        let regular_file = dir.path().join("regular.txt");
        std::fs::write(&regular_file, b"not a socket").expect("write regular file");
        set_owner_only_permissions(&regular_file);

        for (case, path) in [
            ("missing socket", missing_path),
            ("stale socket", stale_path),
            ("group/world-writable socket", unsafe_path),
            ("regular file instead of socket", regular_file),
        ] {
            let bridge = Arc::new(UnixSocketMacPasskeyBridge::new(path, None));
            assert_not_ready(case, &bridge).await;
            // The backend stops at readiness, so the transport is also called directly.
            let request = MacPasskeyBridgeRequest::Assert {
                version: MAC_PASSKEY_BRIDGE_VERSION,
                request: sample_assertion_request(),
            };
            assert_bridge_unavailable(case, bridge.invoke(request).await);
            let backend = PasskeyBackendMac::with_bridge(bridge);
            assert!(!backend.status().available, "{case}");
            let result = backend.assert(sample_assertion_request()).await;
            assert_bridge_unavailable(case, result);
        }

        // Env lookup parser trims empty values and loads configured values cleanly
        let env_empty = UnixSocketMacPasskeyBridge::from_env_lookup(|_| Some("   ".to_owned()));
        assert!(env_empty.socket_path().is_none());
        assert_not_ready("blank env values", &env_empty).await;

        let env_set = UnixSocketMacPasskeyBridge::from_env_lookup(|key| match key {
            PASSKEY_BRIDGE_SOCKET_ENV => Some("/tmp/example-passkey.sock".to_owned()),
            PASSKEY_BRIDGE_TOKEN_ENV => Some("tok-123".to_owned()),
            _ => None,
        });
        let got = env_set.socket_path();
        assert_eq!(got, Some(Path::new("/tmp/example-passkey.sock")));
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
        assert_not_ready("overlong path", &overlong_bridge).await;
    }

    #[test]
    fn unix_socket_bridge_and_wire_envelopes_redact_auth_token_and_canaries() {
        let bridge = UnixSocketMacPasskeyBridge::new(
            PathBuf::from("/tmp/redaction-test.sock"),
            Some(canary("auth token")),
        );
        let wire_req = MacPasskeyBridgeWireRequest {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id: "req-1".to_owned(),
            auth_token: Some(canary("auth token")),
            payload: MacPasskeyBridgeRequest::Assert {
                version: MAC_PASSKEY_BRIDGE_VERSION,
                request: PasskeyAssertionRequest {
                    challenge_b64url: canary("challenge"),
                    allow_credential_ids_b64url: vec![],
                    ..sample_assertion_request()
                },
            },
        };
        let wire_ok = MacPasskeyBridgeWireResponse::Ok {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id: "req-1".to_owned(),
            payload: assertion_reply(PasskeyAssertionResponse {
                signature_b64url: canary("signature"),
                ..sample_assertion_response()
            }),
        };
        let wire_err = MacPasskeyBridgeWireResponse::Error {
            version: MAC_PASSKEY_BRIDGE_VERSION,
            request_id: Some("req-1".to_owned()),
            error: MacPasskeyBridgeWireError {
                code: "bridge_unavailable".to_owned(),
                detail: Some(canary("detail")),
            },
        };
        assert_no_canary_leaks(&[
            format!("{bridge:?}"),
            format!("{wire_req:?}"),
            format!("{wire_ok:?}"),
            format!("{wire_err:?}"),
        ]);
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
        let peer = Bridge::verify_peer(&taken, &stream).await;
        assert_bridge_unavailable("peer check without a free place", peer);
        let socket = Bridge::verify_socket_security_async(&taken, path).await;
        assert_bridge_unavailable("socket check without a free place", socket);
    }

    #[test]
    fn verify_peer_uid_fails_closed_on_mismatched_owner() {
        assert!(verify_peer_uid(501, 501).is_ok());
        assert_bridge_unavailable("mismatched UID", verify_peer_uid(502, 501));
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
    fn sanitize_bridge_detail_strips_markup_and_redacts_split_secrets() {
        // Deeply nested or unclosed angle-bracket markup must fail closed to fallback.
        let (open, close) = ("<".repeat(12), ">".repeat(12));
        let deep = format!("{open}b{close}sk-ABCDEFGHIJKLMNOP1234");
        for (detail, expected) in [
            (
                "\u{1b}[31m<b>macOS</b>\u{1b}[0m rejected <i>entitlement</i>\r\n",
                "macOS rejected entitlement",
            ),
            ("\u{1b}[31m<b></b>\u{1b}[0m", "fallback"),
            (" clean detail ", "clean detail"),
            ("<scr<b>ipt>clean</scr<b>ipt>", "clean"),
            (deep.as_str(), "fallback"),
            ("<unclosed sk-ABCDEFGHIJKLMNOP1234", "fallback"),
            ("sk-\u{1b}[31mABCDEFGHIJKLMNOP1234", "[REDACTED]"),
            ("sk-\u{9b}31mABCDEFGHIJKLMNOP1234", "[REDACTED]"),
            ("sk-\u{9d}0;title\u{07}ABCDEFGHIJKLMNOP1234", "[REDACTED]"),
            ("ghp_<b>ABCDEFGHIJKLMNOP1234</b>", "[REDACTED]"),
            (
                "sk-ABCD<scr<b>ipt></scr<b>ipt>EFGHIJKLMNOP1234",
                "[REDACTED]",
            ),
            ("sk-ABCDEFGH\u{0}IJKL\u{85}MNOP1234", "[REDACTED]"),
            ("sk-ABCDEFGH\u{200b}IJKL\u{feff}MNOP1234", "[REDACTED]"),
        ] {
            let cleaned = sanitize_bridge_detail(Some(detail), "fallback");
            assert_eq!(cleaned, expected, "{detail:?}");
        }
        let diag = sanitize_bridge_detail(
            Some("bridge error token=deadbeef0123456789abcdef01234567"),
            "fallback",
        );
        assert!(diag.contains("[REDACTED]"), "got: {diag}");
        assert!(!diag.contains("deadbeef"), "got: {diag}");
    }

    #[tokio::test(start_paused = true)]
    async fn mac_backend_gives_bridge_slack_before_dropping_socket_on_timeout() {
        let request_timeout = Duration::from_millis(MIN_TIMEOUT_MS.into());
        // Simulate bridge expiring at request.timeout_ms plus Electron's 3.5 s SIGTERM+SIGKILL cleanup window.
        let cleanup_window = Duration::from_millis(3_500);
        assert!(
            waits_for_timeout_report_after(request_timeout + cleanup_window).await,
            "host must wait for bridge structured timed_out reply across the 3.5 s termination window"
        );

        // A truly hung bridge past timeout_ms + BRIDGE_TIMEOUT_SLACK_MS must still time out on the host.
        let past_slack = Duration::from_millis(BRIDGE_TIMEOUT_SLACK_MS + 1_000);
        assert!(
            !waits_for_timeout_report_after(request_timeout + past_slack).await,
            "host watchdog must cancel a hung bridge past the slack window"
        );
    }
}
