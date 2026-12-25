use super::*;

#[test]
fn media_capability_embeds_are_read_only_and_narrow() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
    let headers = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "cross-site")]);
    let token = "a".repeat(64);
    let uri: Uri = format!("/api/media-gen/file/{token}").parse().unwrap();
    assert_eq!(guard.check_request(&Method::GET, &uri, &headers), Ok(()));
    assert!(guard.check_request(&Method::POST, &uri, &headers).is_err());
    for path in [
        format!("/api/media-gen/file/{token}/extra"),
        "/api/media-gen/file/short".into(),
        "/api/media-gen/library".into(),
    ] {
        assert!(
            guard
                .check_request(&Method::GET, &path.parse().unwrap(), &headers)
                .is_err()
        );
    }
}

#[test]
fn media_file_route_label_never_includes_capability() {
    for path in [
        "/api/media-gen/file",
        "/api/media-gen/file/secret-token",
        "/api/media-gen/file/secret-token/extra",
    ] {
        assert_eq!(log_route_label(path), "/api/media-gen/file/<redacted>");
    }
    assert_eq!(
        log_route_label("/api/media-gen/files/secret"),
        "/api/<redacted>"
    );
}

fn req_headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.append(
            HeaderName::from_bytes(k.as_bytes()).unwrap(),
            HeaderValue::from_str(v).unwrap(),
        );
    }
    map
}

#[test]
fn layer1_host_allowlist_accepts_loopback_and_rejects_dns_rebinding() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
    let uri: Uri = "/health".parse().unwrap();

    for valid_host in [
        "127.0.0.1",
        "127.0.0.1:3873",
        "localhost",
        "localhost:3873",
        "LOCALHOST:3873",
        "[::1]",
        "[::1]:3873",
        "[0:0:0:0:0:0:0:1]:3873",
    ] {
        let h = req_headers(&[("host", valid_host)]);
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &h),
            Ok(()),
            "expected valid host {valid_host}"
        );
    }

    // DNS-rebinding & malformed hosts fail closed.
    for bad_host in [
        "evil.com",
        "evil.com:3873",
        "127.0.0.1.evil.com:3873",
        "localhost.evil.com:3873",
        "sub.localhost:3873",
        "localhost.:3873",
        "127.0.0.2:3873",
        "0.0.0.0:3873",
        "[::]:3873",
        "127.1:3873",
        "0177.0.0.1:3873",
        "2130706433:3873",
        "127.0.0.1:9999",
        "127.0.0.1:0",
        "127.0.0.1:03873",
        "::1",
        "127.0.0.1@evil.com",
        "127.0.0.1/path",
        "127.0.0.1 ",
        "",
    ] {
        let h = req_headers(&[("host", bad_host)]);
        assert!(
            guard.check_request(&Method::GET, &uri, &h).is_err(),
            "expected bad host {bad_host:?} to be rejected"
        );
    }

    // Missing Host and duplicate Host headers are rejected.
    assert_eq!(
        guard.check_request(&Method::GET, &uri, &HeaderMap::new()),
        Err(GuardRejection::MissingHost)
    );
    let dup = req_headers(&[("host", "127.0.0.1:3873"), ("host", "evil.com:3873")]);
    assert_eq!(
        guard.check_request(&Method::GET, &uri, &dup),
        Err(GuardRejection::DuplicateHost)
    );

    // X-Forwarded-Host is never trusted to bypass Host check.
    let fwd = req_headers(&[
        ("host", "evil.com:3873"),
        ("x-forwarded-host", "127.0.0.1:3873"),
    ]);
    assert_eq!(
        guard.check_request(&Method::GET, &uri, &fwd),
        Err(GuardRejection::HostNotAllowed)
    );

    // Absolute-form URI authority mismatch is rejected.
    let abs_uri: Uri = "http://evil.com:3873/health".parse().unwrap();
    let good_host = req_headers(&[("host", "127.0.0.1:3873")]);
    assert_eq!(
        guard.check_request(&Method::GET, &abs_uri, &good_host),
        Err(GuardRejection::UriAuthorityMismatch)
    );
}

#[test]
fn layer1_configured_exact_hostname_is_allowed_without_wildcards() {
    let mut cfg = HttpGuardConfig::base(Some(3873), false);
    cfg.allow_host("goat-local.internal").unwrap();
    assert!(cfg.allow_host("*.internal").is_err());
    assert!(cfg.allow_host("goat-local.internal:3873").is_err());
    let guard = HttpGuard::new(cfg);
    let uri: Uri = "/health".parse().unwrap();
    assert_eq!(
        guard.check_request(
            &Method::GET,
            &uri,
            &req_headers(&[("host", "goat-local.internal:3873")])
        ),
        Ok(())
    );
    assert_eq!(
        guard.check_request(
            &Method::GET,
            &uri,
            &req_headers(&[("host", "other.goat-local.internal:3873")])
        ),
        Err(GuardRejection::HostNotAllowed)
    );
}

#[test]
fn layer2_origin_allows_desktop_dev_and_same_origin_and_rejects_cross_origin() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), true));
    let ws_uri: Uri = "/ws?token=abc".parse().unwrap();
    let post_uri: Uri = "/lifecycle/stop".parse().unwrap();
    let mcp_uri: Uri = "/mcp".parse().unwrap();
    let challenge_uri: Uri = MCP_RUNTIME_CHALLENGE_PATH.parse().unwrap();

    // Valid Electron desktop & Vite dev & same-origin origins pass on WS and HTTP mutations.
    for origin in [
        "goat2://app",
        "goat2-dev://app",
        "goat2-nightly://app",
        "http://localhost:5733",
        "http://127.0.0.1:5733",
        "http://[::1]:5733",
        "http://127.0.0.1:3873",
        "http://localhost:3873",
        "http://[::1]:3873",
    ] {
        let ws_h = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("upgrade", "websocket"),
            ("origin", origin),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &ws_uri, &ws_h),
            Ok(()),
            "expected origin {origin} allowed on /ws"
        );
        let post_h = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("origin", origin),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert_eq!(
            guard.check_request(&Method::POST, &post_uri, &post_h),
            Ok(()),
            "expected origin {origin} allowed on POST /lifecycle/stop"
        );
    }

    // Cross-origin, null, other-port localhost, and malformed origins are rejected.
    for bad_origin in [
        "https://evil.example",
        "http://evil.example:3873",
        "http://localhost:3000",
        "http://127.0.0.1:8080",
        "null",
        "NULL",
        "file://",
        "file:///etc/passwd",
        "goat2://evil",
        "goat2://app.evil.com",
        "goat2://app/",
        "goat2://app:80",
        "http://localhost:5733/extra",
        "http://user@localhost:5733",
    ] {
        let ws_h = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("upgrade", "websocket"),
            ("origin", bad_origin),
        ]);
        assert!(
            guard.check_request(&Method::GET, &ws_uri, &ws_h).is_err(),
            "expected bad origin {bad_origin:?} rejected on /ws"
        );
        let post_h = req_headers(&[("host", "127.0.0.1:3873"), ("origin", bad_origin)]);
        assert!(
            guard
                .check_request(&Method::POST, &post_uri, &post_h)
                .is_err(),
            "expected bad origin {bad_origin:?} rejected on POST"
        );
    }

    // Duplicate Origin headers are rejected.
    let dup_origin = req_headers(&[
        ("host", "127.0.0.1:3873"),
        ("origin", "goat2://app"),
        ("origin", "https://evil.example"),
    ]);
    assert_eq!(
        guard.check_request(&Method::POST, &post_uri, &dup_origin),
        Err(GuardRejection::DuplicateOrigin)
    );

    // /mcp and /mcp/runtime-challenge reject ANY Origin header fail-closed.
    for origin in [
        "https://evil.example",
        "goat2://app",
        "http://127.0.0.1:3873",
    ] {
        let h = req_headers(&[("host", "127.0.0.1:3873"), ("origin", origin)]);
        assert_eq!(
            guard.check_request(&Method::POST, &mcp_uri, &h),
            Err(GuardRejection::OriginNotAllowed)
        );
        assert_eq!(
            guard.check_request(&Method::POST, &challenge_uri, &h),
            Err(GuardRejection::OriginNotAllowed)
        );
    }

    // Non-browser loopback clients (no Origin, no Sec-Fetch-Site) pass.
    let non_browser = req_headers(&[("host", "127.0.0.1:3873")]);
    assert_eq!(
        guard.check_request(&Method::GET, &ws_uri, &non_browser),
        Ok(())
    );
    assert_eq!(
        guard.check_request(&Method::POST, &post_uri, &non_browser),
        Ok(())
    );
    assert_eq!(
        guard.check_request(&Method::POST, &mcp_uri, &non_browser),
        Ok(())
    );
}

#[test]
fn layer3_sec_fetch_site_rejects_cross_site_and_untrusted_same_site() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(3873), false));
    let health: Uri = "/health".parse().unwrap();
    let ws: Uri = "/ws".parse().unwrap();
    let stop: Uri = "/lifecycle/stop".parse().unwrap();
    let mcp: Uri = "/mcp".parse().unwrap();
    let asset: Uri = "/api/assets/tok123/img.png".parse().unwrap();

    // Cross-site browser requests without a trusted Origin are rejected everywhere except
    // read-only capability-token /api/assets/... embeds.
    for (method, uri) in [
        (Method::GET, &health),
        (Method::GET, &ws),
        (Method::POST, &stop),
        (Method::POST, &mcp),
    ] {
        let h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "cross-site")]);
        assert_eq!(
            guard.check_request(&method, uri, &h),
            Err(GuardRejection::CrossSiteRejected),
            "expected cross-site rejected for {method} {uri}"
        );
    }

    // Same-site without a trusted Origin (e.g. another localhost port) is rejected.
    let same_site_no_origin =
        req_headers(&[("host", "localhost:3873"), ("sec-fetch-site", "same-site")]);
    assert_eq!(
        guard.check_request(&Method::GET, &ws, &same_site_no_origin),
        Err(GuardRejection::SameSiteRejected)
    );
    assert_eq!(
        guard.check_request(&Method::POST, &stop, &same_site_no_origin),
        Err(GuardRejection::SameSiteRejected)
    );

    // Unknown / duplicate Sec-Fetch-Site fails closed.
    let bogus = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "bogus")]);
    assert_eq!(
        guard.check_request(&Method::GET, &health, &bogus),
        Err(GuardRejection::InvalidSecFetchSite)
    );
    let dup = req_headers(&[
        ("host", "127.0.0.1:3873"),
        ("sec-fetch-site", "same-origin"),
        ("sec-fetch-site", "cross-site"),
    ]);
    assert_eq!(
        guard.check_request(&Method::GET, &health, &dup),
        Err(GuardRejection::DuplicateSecFetchSite)
    );

    // Sec-Fetch-Site: none is allowed for GET /health, rejected for mutating POST / WS without Origin.
    let none_h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", "none")]);
    assert_eq!(guard.check_request(&Method::GET, &health, &none_h), Ok(()));
    assert_eq!(
        guard.check_request(&Method::POST, &stop, &none_h),
        Err(GuardRejection::FetchMetadataRejected)
    );
    assert_eq!(
        guard.check_request(&Method::GET, &ws, &none_h),
        Err(GuardRejection::FetchMetadataRejected)
    );

    // Read-only capability asset embeds (<img>/<iframe> from goat2://app or Vite dev on
    // 127.0.0.1:5733) pass GET /api/assets/ for both cross-site and same-site when Host is
    // valid, while POST or WebSocket upgrade attempts on /api/assets/... are rejected.
    for (sfs, expected_err) in [
        ("cross-site", GuardRejection::CrossSiteRejected),
        ("same-site", GuardRejection::SameSiteRejected),
    ] {
        let asset_h = req_headers(&[("host", "127.0.0.1:3873"), ("sec-fetch-site", sfs)]);
        assert_eq!(guard.check_request(&Method::GET, &asset, &asset_h), Ok(()));
        assert_eq!(
            guard.check_request(&Method::POST, &asset, &asset_h),
            Err(expected_err)
        );
        let ws_on_asset = req_headers(&[
            ("host", "127.0.0.1:3873"),
            ("sec-fetch-site", sfs),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &asset, &ws_on_asset),
            Err(expected_err)
        );
    }
}

#[test]
fn layer4_constant_time_eq_and_token_eq() {
    assert!(constant_time_eq(b"secret-token", b"secret-token"));
    assert!(constant_time_eq(b"", b""));
    assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
    assert!(!constant_time_eq(b"secret-token", b"secret"));
    assert!(!constant_time_token_eq("", ""));
    assert!(constant_time_token_eq("abc123", "abc123"));
    assert!(!constant_time_token_eq("abc123", "abc124"));
}

#[test]
fn layer4_runtime_challenge_hmac_verifies_once_and_rejects_tampering_replay_expiry_and_wrong_token()
{
    let store = McpChallengeStore::with_limits(Duration::from_secs(30), 4);
    let token = "mcp-token-alpha";
    let other_token = "mcp-token-beta";

    // Happy path: valid HMAC passes once; replay is rejected.
    let c1 = store.issue(token);
    let mac1 = compute_runtime_challenge_mac(token, &c1.challenge_id, &c1.nonce, "POST", "/mcp");
    assert_eq!(
        store.verify(&c1.challenge_id, &mac1, token, "POST", "/mcp"),
        Ok(())
    );
    assert_eq!(
        store.verify(&c1.challenge_id, &mac1, token, "POST", "/mcp"),
        Err(ChallengeError::UnknownChallenge)
    );

    // Wrong token cannot use another token's challenge.
    let c2 = store.issue(token);
    let mac2 =
        compute_runtime_challenge_mac(other_token, &c2.challenge_id, &c2.nonce, "POST", "/mcp");
    assert_eq!(
        store.verify(&c2.challenge_id, &mac2, other_token, "POST", "/mcp"),
        Err(ChallengeError::TokenMismatch)
    );

    // Method or path tampering fails and burns the single-use challenge.
    let c3 = store.issue(token);
    let mac3 = compute_runtime_challenge_mac(token, &c3.challenge_id, &c3.nonce, "POST", "/mcp");
    assert_eq!(
        store.verify(&c3.challenge_id, &mac3, token, "DELETE", "/mcp"),
        Err(ChallengeError::InvalidMac)
    );
    assert_eq!(
        store.verify(&c3.challenge_id, &mac3, token, "POST", "/mcp"),
        Err(ChallengeError::UnknownChallenge)
    );

    // Expired challenge is rejected.
    let expiring = McpChallengeStore::with_limits(Duration::from_millis(1), 4);
    let c4 = expiring.issue(token);
    let mac4 = compute_runtime_challenge_mac(token, &c4.challenge_id, &c4.nonce, "POST", "/mcp");
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        expiring.verify(&c4.challenge_id, &mac4, token, "POST", "/mcp"),
        Err(ChallengeError::ExpiredChallenge)
    );

    // Bounded store evicts oldest when full.
    let bounded = McpChallengeStore::with_limits(Duration::from_secs(30), 2);
    let a = bounded.issue(token);
    let b = bounded.issue(token);
    let c = bounded.issue(token);
    let mac_a = compute_runtime_challenge_mac(token, &a.challenge_id, &a.nonce, "POST", "/mcp");
    let mac_b = compute_runtime_challenge_mac(token, &b.challenge_id, &b.nonce, "POST", "/mcp");
    let mac_c = compute_runtime_challenge_mac(token, &c.challenge_id, &c.nonce, "POST", "/mcp");
    assert_eq!(
        bounded.verify(&a.challenge_id, &mac_a, token, "POST", "/mcp"),
        Err(ChallengeError::UnknownChallenge)
    );
    assert_eq!(
        bounded.verify(&b.challenge_id, &mac_b, token, "POST", "/mcp"),
        Ok(())
    );
    assert_eq!(
        bounded.verify(&c.challenge_id, &mac_c, token, "POST", "/mcp"),
        Ok(())
    );
}

#[test]
fn layer4_precheck_headers_non_breaking_by_default_and_strict_when_required_or_present() {
    let store = McpChallengeStore::new();
    let token = "mcp-secret";

    // No headers + non-strict -> non-breaking Ok.
    assert!(
        store
            .precheck_headers(&HeaderMap::new(), token, &Method::POST, "/mcp", false)
            .is_ok()
    );

    // No headers + strict -> 401 with X-Goat-Challenge-Required.
    let err = store
        .precheck_headers(&HeaderMap::new(), token, &Method::POST, "/mcp", true)
        .unwrap_err()
        .into_response();
    assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        err.headers().get(HEADER_CHALLENGE_REQUIRED).unwrap(),
        CHALLENGE_ALGORITHM
    );

    // Partial headers (even in non-strict mode) -> 401 fail-closed.
    let partial = req_headers(&[(HEADER_CHALLENGE_ID, "deadbeef")]);
    assert_eq!(
        store
            .precheck_headers(&partial, token, &Method::POST, "/mcp", false)
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Valid headers pass in both strict and non-strict modes.
    let c = store.issue(token);
    let mac = compute_runtime_challenge_mac(token, &c.challenge_id, &c.nonce, "POST", "/mcp");
    let ok_headers = req_headers(&[
        (HEADER_CHALLENGE_ID, &c.challenge_id),
        (HEADER_CHALLENGE_MAC, &mac),
    ]);
    assert!(
        store
            .precheck_headers(&ok_headers, token, &Method::POST, "/mcp", true)
            .is_ok()
    );
}

#[test]
fn ws_ticket_and_speech_ws_routes_are_labeled_and_guarded() {
    assert_eq!(log_route_label("/auth/ws-ticket"), "/auth/ws-ticket");
    assert_eq!(
        log_route_label("/ws/speech/session-secret-123"),
        "/ws/speech/<session>"
    );
    assert_eq!(log_route_label("/ws/speech"), "/ws/speech/<session>");

    let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
    let ticket_uri: Uri = "/auth/ws-ticket".parse().unwrap();
    let speech_uri: Uri = "/ws/speech/sess-1".parse().unwrap();

    // OPTIONS /auth/ws-ticket with allowlisted Origin + cross-site / same-site passes.
    for (origin, sfs) in [
        ("goat2://app", "cross-site"),
        ("http://localhost:5733", "cross-site"),
        ("http://127.0.0.1:5733", "same-site"),
    ] {
        let h = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("origin", origin),
            ("sec-fetch-site", sfs),
        ]);
        assert_eq!(
            guard.check_request(&Method::OPTIONS, &ticket_uri, &h),
            Ok(())
        );
        assert_eq!(guard.check_request(&Method::POST, &ticket_uri, &h), Ok(()));
    }

    // Bad origin on OPTIONS and POST /auth/ws-ticket is rejected fail-closed.
    let bad_origin = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "https://evil.example"),
        ("sec-fetch-site", "cross-site"),
    ]);
    assert_eq!(
        guard.check_request(&Method::OPTIONS, &ticket_uri, &bad_origin),
        Err(GuardRejection::OriginNotAllowed)
    );
    assert_eq!(
        guard.check_request(&Method::POST, &ticket_uri, &bad_origin),
        Err(GuardRejection::OriginNotAllowed)
    );

    // POST /auth/ws-ticket with Sec-Fetch-Site: none and no Origin is rejected.
    let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
    assert_eq!(
        guard.check_request(&Method::POST, &ticket_uri, &sfs_none),
        Err(GuardRejection::FetchMetadataRejected)
    );

    // /ws/speech/{session_id} is treated as a WebSocket path even without Upgrade header:
    // Sec-Fetch-Site: none without Origin must be rejected.
    assert_eq!(
        guard.check_request(&Method::GET, &speech_uri, &sfs_none),
        Err(GuardRejection::FetchMetadataRejected)
    );
    // Cross-site /ws/speech with allowlisted Origin passes; disallowed Origin is rejected.
    let speech_good = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "goat2://app"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);
    assert_eq!(
        guard.check_request(&Method::GET, &speech_uri, &speech_good),
        Ok(())
    );
    let speech_bad = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "https://evil.example"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);
    assert_eq!(
        guard.check_request(&Method::GET, &speech_uri, &speech_bad),
        Err(GuardRejection::OriginNotAllowed)
    );
    // Cross-site /ws/speech without Origin is rejected.
    let speech_no_origin =
        req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
    assert_eq!(
        guard.check_request(&Method::GET, &speech_uri, &speech_no_origin),
        Err(GuardRejection::CrossSiteRejected)
    );
}

#[test]
fn log_route_label_recognizes_lifecycle_cua_routes() {
    for path in [
        "/lifecycle/cua/session-lock",
        "/lifecycle/cua/invalidate-readiness",
        "/lifecycle/cua/emergency-stop",
        "/lifecycle/cua/status",
        "/lifecycle/cua/events",
        "/lifecycle/cua/permissions",
    ] {
        assert_eq!(log_route_label(path), path);
    }
}

#[test]
fn device_hub_routes_redact_logs_guard_ws_and_reject_traversal_and_cross_site_posts() {
    assert_eq!(
        log_route_label("/api/device-hub"),
        "/api/device-hub/<redacted>"
    );
    assert_eq!(
        log_route_label("/api/device-hub/vendor/serve-sim/mjpeg/secret-ticket"),
        "/api/device-hub/<redacted>"
    );
    assert_eq!(log_route_label("/api/device"), "/api/device/<redacted>");
    assert_eq!(
        log_route_label("/api/device/sessions/secret-id"),
        "/api/device/<redacted>"
    );

    let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
    let helper_ws: Uri = "/api/device-hub/vendor/serve-sim/helper/ws"
        .parse()
        .unwrap();
    let devices_ws: Uri = "/api/device-hub/api/devices/ws".parse().unwrap();
    let mjpeg_uri: Uri = "/api/device-hub/vendor/serve-sim/stream/mjpeg"
        .parse()
        .unwrap();
    let sse_uri: Uri = "/api/device-hub/vendor/serve-sim/events".parse().unwrap();

    // Both device-hub WebSocket paths are detected as WS paths even without Upgrade header:
    // Sec-Fetch-Site: none and cross-site without Origin are rejected, bad Origin rejected,
    // and allowlisted Origin passes.
    let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
    let sfs_cross = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
    let ws_bad_origin = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "https://evil.example"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);
    let ws_good_origin = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "goat2-dev://app"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);
    for ws_uri in [&helper_ws, &devices_ws] {
        assert!(is_ws_path(ws_uri.path()), "expected WS path for {ws_uri}");
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &sfs_none),
            Err(GuardRejection::FetchMetadataRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &sfs_cross),
            Err(GuardRejection::CrossSiteRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &ws_bad_origin),
            Err(GuardRejection::OriginNotAllowed)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &ws_good_origin),
            Ok(())
        );
    }

    // Read-only GET/HEAD serve-sim embeds (<img> MJPEG / EventSource SSE) pass cross-site and
    // same-site without Origin when Host is valid, while POST and WS upgrades are rejected.
    for (sfs, expected_err) in [
        ("cross-site", GuardRejection::CrossSiteRejected),
        ("same-site", GuardRejection::SameSiteRejected),
    ] {
        let h = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", sfs)]);
        assert_eq!(guard.check_request(&Method::GET, &mjpeg_uri, &h), Ok(()));
        assert_eq!(guard.check_request(&Method::HEAD, &sse_uri, &h), Ok(()));
        assert_eq!(
            guard.check_request(&Method::POST, &mjpeg_uri, &h),
            Err(expected_err)
        );
        let ws_upgrade = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", sfs),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &mjpeg_uri, &ws_upgrade),
            Err(expected_err)
        );
    }

    // Traversal segments and encoded dots/slashes inside /api/device-hub/vendor/serve-sim/
    // must never bypass the cross-site guard.
    for traversal in [
        "/api/device-hub/vendor/serve-sim/../api/devices",
        "/api/device-hub/vendor/serve-sim/./mjpeg",
        "/api/device-hub/vendor/serve-sim/%2e%2e/api/devices",
        "/api/device-hub/vendor/serve-sim/stream%2fsecret",
        "/api/device-hub/vendor/serve-sim/stream%5csecret",
    ] {
        let uri: Uri = traversal.parse().unwrap();
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &sfs_cross),
            Err(GuardRejection::CrossSiteRejected),
            "traversal path should be rejected: {traversal}"
        );
    }
}

#[test]
fn serve_emu_guard_preserves_websocket_and_asset_boundaries() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
    let cross = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
    let ws: Uri = "/api/device-hub/vendor/serve-emu/ws".parse().unwrap();
    assert!(is_ws_path(ws.path()));
    assert_eq!(
        guard.check_request(&Method::GET, &ws, &cross),
        Err(GuardRejection::CrossSiteRejected)
    );
    let asset: Uri = "/api/device-hub/vendor/serve-emu/client.js"
        .parse()
        .unwrap();
    for method in [Method::GET, Method::HEAD] {
        assert_eq!(guard.check_request(&method, &asset, &cross), Ok(()));
    }
    assert_eq!(
        guard.check_request(&Method::POST, &asset, &cross),
        Err(GuardRejection::CrossSiteRejected)
    );
    for suffix in ["../secret", "%2e%2e/secret", "foo%2fsecret", "foo%5csecret"] {
        let uri: Uri = format!("/api/device-hub/vendor/serve-emu/{suffix}")
            .parse()
            .unwrap();
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &cross),
            Err(GuardRejection::CrossSiteRejected)
        );
    }
    assert_eq!(
        log_route_label("/api/device-hub/vendor/serve-emu/secret"),
        "/api/device-hub/<redacted>"
    );
}

#[test]
fn physical_ios_guard_allowlists_ws_and_screenshot_and_rejects_traversal() {
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(4242), true));
    let udid = "00008130-001A2B3C4D5E6F7A";
    let stream_uri: Uri = format!("/api/device/physical-ios/{udid}/stream.hevc")
        .parse()
        .unwrap();
    let input_uri: Uri = format!("/api/device/physical-ios/{udid}/input")
        .parse()
        .unwrap();
    let screenshot_uri: Uri = format!("/api/device/physical-ios/{udid}/screenshot")
        .parse()
        .unwrap();

    assert_eq!(log_route_label(stream_uri.path()), "/api/device/<redacted>");
    assert_eq!(log_route_label(input_uri.path()), "/api/device/<redacted>");
    assert_eq!(
        log_route_label(screenshot_uri.path()),
        "/api/device/<redacted>"
    );

    let sfs_none = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "none")]);
    let sfs_cross = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]);
    let sfs_same = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "same-site")]);
    let ws_bad_origin = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "https://evil.example"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);
    let ws_good_origin = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "goat2://app"),
        ("sec-fetch-site", "cross-site"),
        ("upgrade", "websocket"),
    ]);

    // Physical iOS WebSocket routes (`stream.hevc`, `input`) are recognized as WS paths even
    // without an Upgrade header: require allowlisted Origin on cross-site/same-site and reject
    // Sec-Fetch-Site: none without Origin.
    for ws_uri in [&stream_uri, &input_uri] {
        assert!(is_ws_path(ws_uri.path()), "expected WS path for {ws_uri}");
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &sfs_none),
            Err(GuardRejection::FetchMetadataRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &sfs_cross),
            Err(GuardRejection::CrossSiteRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &sfs_same),
            Err(GuardRejection::SameSiteRejected)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &ws_bad_origin),
            Err(GuardRejection::OriginNotAllowed)
        );
        assert_eq!(
            guard.check_request(&Method::GET, ws_uri, &ws_good_origin),
            Ok(())
        );
    }

    // Physical iOS screenshot allows read-only GET/HEAD cross-site/same-site embeds without
    // Origin (<img> with wsTicket), while rejecting mutating methods and WS upgrades.
    assert!(!is_ws_path(screenshot_uri.path()));
    for (sfs, expected_err) in [
        ("cross-site", GuardRejection::CrossSiteRejected),
        ("same-site", GuardRejection::SameSiteRejected),
    ] {
        let h = req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", sfs)]);
        assert_eq!(
            guard.check_request(&Method::GET, &screenshot_uri, &h),
            Ok(())
        );
        assert_eq!(
            guard.check_request(&Method::HEAD, &screenshot_uri, &h),
            Ok(())
        );
        assert_eq!(
            guard.check_request(&Method::POST, &screenshot_uri, &h),
            Err(expected_err)
        );
        let ws_upgrade = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", sfs),
            ("upgrade", "websocket"),
        ]);
        assert_eq!(
            guard.check_request(&Method::GET, &screenshot_uri, &ws_upgrade),
            Err(expected_err)
        );
    }

    // Non-screenshot physical iOS routes must NOT receive the asset-read exemption.
    for other in [
        "/api/device/physical-ios/devices",
        &format!("/api/device/physical-ios/{udid}/pause"),
        &format!("/api/device/physical-ios/{udid}/resume"),
        &format!("/api/device/physical-ios/{udid}/apps"),
        &format!("/api/device/physical-ios/{udid}/control-mode"),
    ] {
        let uri: Uri = other.parse().unwrap();
        assert!(!is_ws_path(uri.path()), "unexpected WS path: {other}");
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &sfs_cross),
            Err(GuardRejection::CrossSiteRejected),
            "unexpected asset-read allowlist for {other}"
        );
    }

    // Strict single-segment safe UDID validation: reject traversal, percent-encoding,
    // empty/oversized/non-alphanumeric UDIDs, and extra path segments.
    let oversized = format!("/api/device/physical-ios/{}/screenshot", "A".repeat(65));
    for bad in [
        "/api/device/physical-ios/../screenshot",
        "/api/device/physical-ios/./screenshot",
        "/api/device/physical-ios/%2e%2e/screenshot",
        "/api/device/physical-ios/00008130%2fABCD/screenshot",
        "/api/device/physical-ios/00008130%5cABCD/screenshot",
        "/api/device/physical-ios/00008130-ABCD/screenshot/extra",
        "/api/device/physical-ios/a/b/screenshot",
        "/api/device/physical-ios//screenshot",
        "/api/device/physical-ios/---/screenshot",
        oversized.as_str(),
        "/api/device/physical-ios/../stream.hevc",
        "/api/device/physical-ios/00008130%2fABCD/stream.hevc",
        "/api/device/physical-ios/00008130-ABCD/stream.hevc/extra",
        "/api/device/physical-ios/%2e%2e/input",
        "/api/device/physical-ios/00008130-ABCD/input/extra",
    ] {
        let uri: Uri = bad.parse().unwrap();
        assert!(
            !is_ws_path(uri.path()),
            "bad physical-ios path must not match is_ws_path: {bad}"
        );
        assert_eq!(
            guard.check_request(&Method::GET, &uri, &sfs_cross),
            Err(GuardRejection::CrossSiteRejected),
            "bad physical-ios path must be rejected cross-site: {bad}"
        );
    }
}

#[test]
fn mcp_oauth_callback_and_gateway_follow_the_guard_rules() {
    let guard = HttpGuard::for_server(4242);
    let mcp_cb: Uri = "/api/mcp/oauth/callback?state=s&code=c".parse().unwrap();
    assert_eq!(log_route_label(mcp_cb.path()), "/api/mcp/oauth/callback");
    let nav = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
    ]);
    assert_eq!(guard.check_request(&Method::GET, &mcp_cb, &nav), Ok(()));
    for (mode, dest) in [
        ("cors", "empty"),
        ("navigate", "iframe"),
        ("no-cors", "image"),
    ] {
        let probe = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", mode),
            ("sec-fetch-dest", dest),
        ]);
        assert!(
            guard.check_request(&Method::GET, &mcp_cb, &probe).is_err(),
            "{mode}/{dest}"
        );
    }
    assert!(guard.check_request(&Method::POST, &mcp_cb, &nav).is_err());
    // The engine gateway is an MCP path: any Origin is refused before its handler.
    let gw: Uri = "/mcp/gateway/linear".parse().unwrap();
    let browser = req_headers(&[
        ("host", "127.0.0.1:4242"),
        ("origin", "http://127.0.0.1:4242"),
    ]);
    assert_eq!(
        guard.check_request(&Method::POST, &gw, &browser),
        Err(GuardRejection::OriginNotAllowed)
    );
}

#[test]
fn oauth_callback_allows_only_cross_site_top_level_document_navigation() {
    let guard = HttpGuard::for_server(4242);
    let uri: Uri = "/api/account/oauth/callback?state=nonce123&handoff=hand456"
        .parse()
        .unwrap();
    assert_eq!(log_route_label(uri.path()), "/api/account/oauth/callback");

    // Top-level cross-site and same-site document navigation succeeds.
    for sfs in ["cross-site", "same-site"] {
        let nav = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", sfs),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ]);
        assert_eq!(guard.check_request(&Method::GET, &uri, &nav), Ok(()));
    }

    // Non-navigate modes (fetch/cors/no-cors), non-document dests (image/iframe/empty),
    // missing mode/dest, POST, WS upgrade, untrusted Origin, and sibling paths MUST fail.
    for (method, path, headers, expected) in [
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "cors"),
                ("sec-fetch-dest", "empty"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "no-cors"),
                ("sec-fetch-dest", "image"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "iframe"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[("host", "127.0.0.1:4242"), ("sec-fetch-site", "cross-site")]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::POST,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
                ("upgrade", "websocket"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            "/api/account/oauth/callback?state=a&handoff=b",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("origin", "https://evil.example"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]),
            GuardRejection::OriginNotAllowed,
        ),
        (
            Method::GET,
            "/api/account/status",
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
    ] {
        let parsed: Uri = path.parse().unwrap();
        assert_eq!(
            guard.check_request(&method, &parsed, &headers),
            Err(expected),
            "expected {expected:?} for {method} {path}"
        );
    }
}

#[test]
fn channel_oauth_callback_allows_only_get_top_level_document_navigation() {
    let guard = HttpGuard::for_server(4242);
    let uri: Uri = "/api/channels/oauth/callback?state=nonce123&handoff=hand456"
        .parse()
        .unwrap();
    assert_eq!(log_route_label(uri.path()), "/api/channels/oauth/callback");

    for sfs in ["cross-site", "same-site"] {
        let nav = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", sfs),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ]);
        assert_eq!(guard.check_request(&Method::GET, &uri, &nav), Ok(()));
    }

    for (method, headers, expected) in [
        (
            Method::GET,
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "cors"),
                ("sec-fetch-dest", "empty"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "no-cors"),
                ("sec-fetch-dest", "image"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::GET,
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "iframe"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
        (
            Method::POST,
            req_headers(&[
                ("host", "127.0.0.1:4242"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ]),
            GuardRejection::CrossSiteRejected,
        ),
    ] {
        assert_eq!(
            guard.check_request(&method, &uri, &headers),
            Err(expected),
            "expected {expected:?} for {method} {uri}"
        );
    }
}

/// The page's own img and CSS send no Origin, so a picture must pass without one; nothing beside it may.
#[test]
fn theme_backgrounds_load_in_the_desktop_window_and_nothing_beside_them_does() {
    let guard = HttpGuard::for_server(4242);
    let check = |method: Method, uri: &str, site: &str| {
        let headers = req_headers(&[
            ("host", "127.0.0.1:4242"),
            ("sec-fetch-site", site),
            ("sec-fetch-mode", "no-cors"),
            ("sec-fetch-dest", "image"),
        ]);
        guard.check_request(&method, &uri.parse().unwrap(), &headers)
    };
    let picture =
        "/api/appearance/themes/custom-dusk/background?v=0123456789abcdef0123456789abcdef";
    for site in ["cross-site", "same-site"] {
        assert_eq!(check(Method::GET, picture, site), Ok(()));
        assert_eq!(check(Method::HEAD, picture, site), Ok(()));
        for method in [Method::PUT, Method::DELETE, Method::POST] {
            assert!(check(method, picture, site).is_err());
        }
        for other in [
            "/api/appearance/themes/custom-dusk",
            "/api/appearance/themes//background",
            "/api/appearance/themes/a/b/background",
            "/api/appearance/themes/../background",
            "/api/appearance/themes/%2e%2e/background",
            "/api/appearance/themes/custom-dusk/background/x",
            "/api/appearance/themes/open-vsx/search?q=x",
            "/api/appearance/themes/import/vscode",
        ] {
            assert!(check(Method::GET, other, site).is_err(), "{other}");
        }
    }
}
