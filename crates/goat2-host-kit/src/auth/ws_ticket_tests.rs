use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn store_rejects_invalid_config() {
    assert_eq!(
        WsTicketStore::new(Duration::ZERO, 10).unwrap_err(),
        WsTicketError::InvalidConfig("ttl must be > 0 and <= MAX_WS_TICKET_TTL")
    );
    assert_eq!(
        WsTicketStore::new(MAX_WS_TICKET_TTL + Duration::from_secs(1), 10).unwrap_err(),
        WsTicketError::InvalidConfig("ttl must be > 0 and <= MAX_WS_TICKET_TTL")
    );
    assert_eq!(
        WsTicketStore::new(Duration::from_secs(10), 0).unwrap_err(),
        WsTicketError::InvalidConfig("max_tickets must be >= 1")
    );
}

#[test]
fn mint_consume_and_immediate_replay_rejection() {
    let store = WsTicketStore::default();
    let t0 = Instant::now();
    let minted = store
        .mint_at(WsTicketPrincipal::new("ui-client", "ws"), t0)
        .unwrap();

    assert_eq!(minted.ticket.len(), WS_TICKET_ENCODED_LEN);
    assert_eq!(minted.expires_in_secs, DEFAULT_WS_TICKET_TTL.as_secs());
    assert!(minted.expires_at_ms > 0);
    // Debug redacts ticket material.
    assert!(!format!("{minted:?}").contains(&minted.ticket));

    // Raw ticket is never stored verbatim; only its keyed digest is in the map.
    {
        let map = store.inner.tickets.lock().unwrap();
        assert_eq!(map.len(), 1);
        let stored_key = *map.keys().next().unwrap();
        assert_ne!(stored_key.as_slice(), &minted.ticket.as_bytes()[..32]);
    }

    // First consume succeeds.
    let principal = store
        .consume_at(&minted.ticket, t0 + Duration::from_secs(5))
        .unwrap();
    assert_eq!(principal.subject, "ui-client");
    assert_eq!(principal.scope, "ws");

    // Second consume immediately fails (single-use).
    assert_eq!(
        store
            .consume_at(&minted.ticket, t0 + Duration::from_secs(5))
            .unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );
}

#[test]
fn deterministic_expiry_is_strict() {
    let store = WsTicketStore::new(Duration::from_secs(30), 16).unwrap();
    let t0 = Instant::now();

    let exact = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
    // Exact boundary (now == expires_at) is accepted.
    assert!(
        store
            .consume_at(&exact.ticket, t0 + Duration::from_secs(30))
            .is_ok()
    );

    let expired = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
    // 1 millisecond past expires_at is rejected as expired and consumed.
    assert_eq!(
        store
            .consume_at(
                &expired.ticket,
                t0 + Duration::from_secs(30) + Duration::from_millis(1)
            )
            .unwrap_err(),
        WsTicketError::Expired
    );
    // Retrying even at an earlier time sees InvalidOrConsumed because entry was removed.
    assert_eq!(
        store.consume_at(&expired.ticket, t0).unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );
}

#[test]
fn malformed_and_mismatched_tickets_are_rejected() {
    let store = WsTicketStore::default();
    let t0 = Instant::now();
    let minted = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();

    assert_eq!(
        store.consume_at("", t0).unwrap_err(),
        WsTicketError::MalformedTicket
    );
    assert_eq!(
        store.consume_at("short", t0).unwrap_err(),
        WsTicketError::MalformedTicket
    );
    assert_eq!(
        store.consume_at(&"a".repeat(128), t0).unwrap_err(),
        WsTicketError::MalformedTicket
    );
    assert_eq!(
        store
            .consume_at(&format!("{}!", &minted.ticket[..42]), t0)
            .unwrap_err(),
        WsTicketError::MalformedTicket
    );

    // Well-formed but different 43-char ticket returns InvalidOrConsumed.
    let mut altered = minted.ticket.clone().into_bytes();
    altered[0] = if altered[0] == b'A' { b'B' } else { b'A' };
    let altered = String::from_utf8(altered).unwrap();
    assert_eq!(
        store.consume_at(&altered, t0).unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );
    // Original ticket is still valid until actually consumed.
    assert!(store.consume_at(&minted.ticket, t0).is_ok());
}

#[test]
fn origin_binding_enforced_when_present() {
    let store = WsTicketStore::default();
    let t0 = Instant::now();
    let minted = store
        .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
        .unwrap();

    // Wrong origin fails AND consumes the ticket (no probing oracle).
    assert_eq!(
        store
            .consume_for_origin_at(&minted.ticket, Some("http://evil.example"), t0)
            .unwrap_err(),
        WsTicketError::OriginMismatch
    );
    assert_eq!(
        store
            .consume_for_origin_at(&minted.ticket, Some("goat2://app"), t0)
            .unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );

    // Matching origin succeeds.
    let minted2 = store
        .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
        .unwrap();
    assert!(
        store
            .consume_for_origin_at(&minted2.ticket, Some("GOAT2://APP"), t0)
            .is_ok()
    );
}

#[test]
fn originless_request_does_not_burn_origin_bound_ticket() {
    let store = WsTicketStore::new(Duration::from_secs(30), 16).unwrap();
    let t0 = Instant::now();
    let minted = store
        .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
        .unwrap();

    // Missing Origin header fails without consuming the bound one-time ticket.
    assert_eq!(
        store
            .consume_for_origin_at(&minted.ticket, None, t0)
            .unwrap_err(),
        WsTicketError::OriginMismatch
    );
    assert_eq!(store.pending_count_at(t0), 1);

    // Subsequent legitimate request with the bound origin succeeds once, then replay fails.
    assert!(
        store
            .consume_for_origin_at(&minted.ticket, Some("goat2://app"), t0)
            .is_ok()
    );
    assert_eq!(
        store
            .consume_for_origin_at(&minted.ticket, Some("goat2://app"), t0)
            .unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );

    // Expired ticket presented without Origin is still evicted and reports Expired.
    let expiring = store
        .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
        .unwrap();
    assert_eq!(
        store
            .consume_for_origin_at(&expiring.ticket, None, t0 + Duration::from_secs(31))
            .unwrap_err(),
        WsTicketError::Expired
    );
    assert_eq!(store.pending_count_at(t0), 0);

    // Malformed explicit Origin (e.g., "null") still burns the ticket (anti-probing oracle).
    let malformed = store
        .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
        .unwrap();
    assert_eq!(
        store
            .consume_for_origin_at(&malformed.ticket, Some("null"), t0)
            .unwrap_err(),
        WsTicketError::OriginMismatch
    );
    assert_eq!(
        store
            .consume_for_origin_at(&malformed.ticket, Some("goat2://app"), t0)
            .unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );
}

#[test]
fn concurrent_consume_admits_exactly_one_thread() {
    let store = WsTicketStore::default();
    let minted = store.mint(WsTicketPrincipal::ui()).unwrap();
    let ticket = Arc::new(minted.ticket);
    let wins = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(std::sync::Barrier::new(8));

    let mut handles = Vec::new();
    for _ in 0..8 {
        let store = store.clone();
        let ticket = ticket.clone();
        let wins = wins.clone();
        let barrier = barrier.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            if store.consume(&ticket).is_ok() {
                wins.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(wins.load(Ordering::SeqCst), 1);
}

#[test]
fn capacity_limit_fails_closed_and_reclaims_after_expiry() {
    let store = WsTicketStore::new(Duration::from_secs(10), 2).unwrap();
    let t0 = Instant::now();

    let first = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
    let _second = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
    assert_eq!(store.pending_count_at(t0), 2);

    // At capacity with live tickets -> fail closed without evicting valid user tickets.
    assert_eq!(
        store
            .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(5))
            .unwrap_err(),
        WsTicketError::CapacityExceeded
    );
    // Existing live ticket is untouched.
    assert!(
        store
            .consume_at(&first.ticket, t0 + Duration::from_secs(5))
            .is_ok()
    );
    // Freeing one slot allows minting again.
    let _third = store
        .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        store
            .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(6))
            .unwrap_err(),
        WsTicketError::CapacityExceeded
    );

    // Once old tickets expire (t0 + 16 > t0 + 5 + 10), minting prunes expired entries.
    let reclaimed = store
        .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(16))
        .unwrap();
    assert_eq!(store.pending_count_at(t0 + Duration::from_secs(16)), 1);
    assert!(
        store
            .consume_at(&reclaimed.ticket, t0 + Duration::from_secs(16))
            .is_ok()
    );
}

async fn spawn_router(app: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

#[tokio::test]
async fn http_route_auth_headers_capacity_and_no_query_token_minting() {
    let token = "test-ui-token-secret-value".to_owned();
    let store = WsTicketStore::new(Duration::from_secs(30), 2).unwrap();
    let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
    let client = reqwest::Client::new();
    let base = format!("http://{addr}{WS_TICKET_PATH}");

    // 1. Missing Authorization -> 401 with Cache-Control: no-store.
    let r = client.post(&base).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // 2. Wrong Bearer token -> 401.
    let r = client
        .post(&base)
        .header(AUTHORIZATION, "Bearer wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // 3. Query-only ?token=<valid> MUST be rejected with 401 (never mint via query string).
    let r = client
        .post(format!("{base}?token={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // 4. Valid Bearer token -> 200 OK JSON with Cache-Control: no-store and Pragma: no-cache.
    let r = client
        .post(&base)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        r.headers().get(PRAGMA).and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let body: serde_json::Value = r.json().await.unwrap();
    let ticket1 = body["ticket"].as_str().unwrap().to_owned();
    assert_eq!(ticket1.len(), WS_TICKET_ENCODED_LEN);
    assert_eq!(body["expiresInSecs"], 30);
    assert!(body["expiresAtMs"].as_u64().unwrap() > 0);

    // Mint second ticket (fills capacity=2).
    let r2 = client
        .post(&base)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);

    // 5. Third mint hits capacity -> 429 Too Many Requests with Cache-Control: no-store.
    let r3 = client
        .post(&base)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        r3.headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // Consuming ticket1 works once and rejects replay.
    assert!(store.consume(&ticket1).is_ok());
    assert_eq!(
        store.consume(&ticket1).unwrap_err(),
        WsTicketError::InvalidOrConsumed
    );

    handle.abort();
}

#[tokio::test]
async fn cors_preflight_and_post_origin_headers_standalone_and_through_http_guard() {
    let token = "cors-test-ui-token".to_owned();
    let store = WsTicketStore::default();
    let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
    let client = reqwest::Client::new();
    let url = format!("http://{addr}{WS_TICKET_PATH}");

    // 1. Standalone OPTIONS preflight with valid Origin requires NO Authorization and returns 204 + CORS headers (never `*`).
    let preflight = client
        .request(axum::http::Method::OPTIONS, &url)
        .header(ORIGIN, "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("goat2://app")
    );
    assert_eq!(
        preflight.headers().get(VARY).and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert_eq!(
        preflight
            .headers()
            .get(ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|v| v.to_str().ok()),
        Some("POST, OPTIONS")
    );
    assert_eq!(
        preflight
            .headers()
            .get(ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|v| v.to_str().ok()),
        Some("Authorization, Content-Type")
    );
    assert!(preflight.headers().contains_key(ACCESS_CONTROL_MAX_AGE));
    assert_eq!(
        preflight
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // 2. Standalone OPTIONS preflight with invalid Origin ("null" or "*") is rejected with 403 and NO ACAO.
    for bad_origin in ["null", "*", "http://localhost:5733/path"] {
        let bad = client
            .request(axum::http::Method::OPTIONS, &url)
            .header(ORIGIN, bad_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::FORBIDDEN, "origin={bad_origin}");
        assert!(
            bad.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
            "must never echo invalid origin={bad_origin}"
        );
        assert_eq!(
            bad.headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
    }

    // 3. Standalone POST with valid Origin echoes canonical Origin + Vary: Origin + Cache-Control: no-store.
    let minted_resp = client
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(ORIGIN, "HTTP://LOCALHOST:5733")
        .send()
        .await
        .unwrap();
    assert_eq!(minted_resp.status(), StatusCode::OK);
    assert_eq!(
        minted_resp
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:5733")
    );
    assert_eq!(
        minted_resp
            .headers()
            .get(VARY)
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert_eq!(
        minted_resp
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let minted: MintedWsTicket = minted_resp.json().await.unwrap();
    assert!(
        store
            .consume_for_origin(&minted.ticket, Some("http://localhost:5733"))
            .is_ok()
    );

    // 4. Standalone POST with invalid Origin rejects without ACAO.
    let bad_post = client
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(ORIGIN, "null")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_post.status(), StatusCode::UNAUTHORIZED);
    assert!(
        bad_post
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    handle.abort();

    // 5. End-to-end through http_guard middleware: allowlisted origins pass OPTIONS + POST,
    //    non-allowlisted origins are blocked fail-closed with 403 and no ACAO.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let guarded_addr = listener.local_addr().unwrap();
    let guard = crate::http_guard::HttpGuard::new(crate::http_guard::HttpGuardConfig::base(
        Some(guarded_addr.port()),
        true,
    ));
    let guarded_store = WsTicketStore::default();
    let guarded_app = router_with_guard(token.clone(), guarded_store.clone(), guard.clone()).layer(
        axum::middleware::from_fn_with_state(guard, crate::http_guard::middleware),
    );
    let guarded_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, guarded_app).await;
    });
    let guarded_url = format!("http://{guarded_addr}{WS_TICKET_PATH}");

    for allowed in ["goat2://app", "http://localhost:5733"] {
        let opt = client
            .request(axum::http::Method::OPTIONS, &guarded_url)
            .header(ORIGIN, allowed)
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(opt.status(), StatusCode::NO_CONTENT, "origin={allowed}");
        assert_eq!(
            opt.headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(allowed)
        );
        assert_eq!(
            opt.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Origin")
        );

        let post_resp = client
            .post(&guarded_url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, allowed)
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(post_resp.status(), StatusCode::OK, "origin={allowed}");
        assert_eq!(
            post_resp
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(allowed)
        );
        assert_eq!(
            post_resp.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
        assert_eq!(
            post_resp
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
    }

    // Disallowed origin is rejected by http_guard before reaching ws_ticket (403, no ACAO).
    for method in [axum::http::Method::OPTIONS, axum::http::Method::POST] {
        let blocked = client
            .request(method.clone(), &guarded_url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, "https://evil.example")
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN, "method={method}");
        assert!(blocked.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    }

    guarded_handle.abort();
}

#[tokio::test]
async fn standalone_ws_ticket_router_rejects_non_allowlisted_origin() {
    let token = "standalone-origin-guard-token".to_owned();
    let store = WsTicketStore::default();
    let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
    let client = reqwest::Client::new();
    let url = format!("http://{addr}{WS_TICKET_PATH}");

    // 1. Standalone OPTIONS with non-allowlisted origin MUST return 403 and never reflect ACAO.
    let evil_opt = client
        .request(axum::http::Method::OPTIONS, &url)
        .header(ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil_opt.status(), StatusCode::FORBIDDEN);
    assert!(
        evil_opt
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "standalone OPTIONS must never reflect non-allowlisted Origin"
    );

    // 2. Standalone unauthenticated POST with non-allowlisted origin returns 401 and no ACAO.
    let evil_unauth = client
        .post(&url)
        .header(ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil_unauth.status(), StatusCode::UNAUTHORIZED);
    assert!(
        evil_unauth
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "standalone unauthenticated POST must never reflect non-allowlisted Origin"
    );

    // 3. Standalone authenticated POST with non-allowlisted origin rejects without ACAO or minting.
    let evil_auth = client
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil_auth.status(), StatusCode::FORBIDDEN);
    assert!(
        evil_auth
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "standalone authenticated POST must never reflect non-allowlisted Origin"
    );
    assert_eq!(store.pending_count(), 0);

    handle.abort();

    // 4. Standalone router_with_guard enforces the explicit guard's allowlist (including bound
    //    port loopback origin) while rejecting non-allowlisted origins without ACAO.
    let mut cfg = crate::http_guard::HttpGuardConfig::base(Some(4321), false);
    cfg.allow_origin("http://localhost:5999").unwrap();
    let custom_guard = crate::http_guard::HttpGuard::new(cfg);
    let custom_store = WsTicketStore::default();
    let (custom_addr, custom_handle) = spawn_router(router_with_guard(
        token.clone(),
        custom_store.clone(),
        custom_guard,
    ))
    .await;
    let custom_url = format!("http://{custom_addr}{WS_TICKET_PATH}");

    for allowed in ["http://127.0.0.1:4321", "http://localhost:5999"] {
        let opt = client
            .request(axum::http::Method::OPTIONS, &custom_url)
            .header(ORIGIN, allowed)
            .send()
            .await
            .unwrap();
        assert_eq!(opt.status(), StatusCode::NO_CONTENT, "origin={allowed}");
        assert_eq!(
            opt.headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(allowed)
        );
        let post_ok = client
            .post(&custom_url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, allowed)
            .send()
            .await
            .unwrap();
        assert_eq!(post_ok.status(), StatusCode::OK, "origin={allowed}");
        assert_eq!(
            post_ok
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(allowed)
        );
    }

    // Dev origin 5733 is NOT allowlisted when include_default_dev_origins=false.
    let blocked_dev = client
        .request(axum::http::Method::OPTIONS, &custom_url)
        .header(ORIGIN, "http://localhost:5733")
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_dev.status(), StatusCode::FORBIDDEN);
    assert!(
        blocked_dev
            .headers()
            .get(ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    custom_handle.abort();
}
