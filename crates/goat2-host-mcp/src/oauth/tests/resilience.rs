//! Acceptance and negative proofs for MCP OAuth & transport resilience:
//! single-flight coalescing, auth-session epoch fencing, shared per-issuer 429 backoff,
//! automatic CIMD 4xx-DCR fallback, SSE connect deadline vs 401/403 separation,
//! unresolved `${...}` secret placeholder refusal without dialing, and idle early renewal.

use std::time::Duration;

use goat2_contracts::{McpOAuthClientKind, McpSecretInput, McpServerInput, ProjectMcpServerEntry};
use goat2_host_gateway::mcp_servers::{ResolveCallerContext, SkipReason};

use super::*;

#[tokio::test]
async fn concurrent_refreshes_coalesce_to_single_flight_for_success_and_transient_error() {
    let e = env().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();

    // Hold the single leader at `/token` until all concurrent callers are awaiting it.
    let (release, gate) = tokio::sync::oneshot::channel();
    *e.fake.refresh_gate.lock().unwrap() = Some(gate);
    *e.fake.refresh_override.lock().unwrap() = Some((503, "overloaded".to_owned()));

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let broker = e.broker.clone();
        let rejected = current.clone();
        tasks.push(tokio::spawn(async move {
            broker.refresh("fake", &rejected).await
        }));
    }
    tokio::time::timeout(Duration::from_secs(10), e.fake.refresh_entered.notified())
        .await
        .expect("leader reached token endpoint");
    tokio::task::yield_now().await;
    let _ = release.send(());

    for task in tasks {
        assert!(task.await.unwrap().is_err());
    }
    assert_eq!(
        e.fake.refreshes.load(Ordering::SeqCst),
        1,
        "transient failure across 8 concurrent callers must hit /token once"
    );

    // Repeat with a succeeding refresh: 8 concurrent callers share one rotated token.
    let (release_ok, gate_ok) = tokio::sync::oneshot::channel();
    *e.fake.refresh_override.lock().unwrap() = None;
    *e.fake.refresh_gate.lock().unwrap() = Some(gate_ok);
    let mut ok_tasks = Vec::new();
    for _ in 0..8 {
        let broker = e.broker.clone();
        let rejected = current.clone();
        ok_tasks.push(tokio::spawn(async move {
            broker.refresh("fake", &rejected).await
        }));
    }
    tokio::time::timeout(Duration::from_secs(10), e.fake.refresh_entered.notified())
        .await
        .expect("second leader reached token endpoint");
    tokio::task::yield_now().await;
    let _ = release_ok.send(());

    let mut tokens = Vec::new();
    for task in ok_tasks {
        tokens.push(task.await.unwrap().unwrap());
    }
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 2);
    let first = &tokens[0];
    assert_ne!(first, &current);
    assert!(tokens.iter().all(|t| t == first));
}

#[tokio::test]
async fn in_flight_refresh_is_fenced_and_discarded_after_sign_out_or_session_switch() {
    let e = env().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();

    // Case 1: Sign-out (`revoke`) while refresh is held at `/token`.
    let (release, gate) = tokio::sync::oneshot::channel();
    *e.fake.refresh_gate.lock().unwrap() = Some(gate);
    let broker_ref = e.broker.clone();
    let rejected = current.clone();
    let refreshing = tokio::spawn(async move { broker_ref.refresh("fake", &rejected).await });

    tokio::time::timeout(Duration::from_secs(10), e.fake.refresh_entered.notified())
        .await
        .expect("refresh entered /token");

    // Start sign-out concurrently — it immediately bumps the auth-session epoch before waiting on
    // the record lock.
    let broker_rev = e.broker.clone();
    let revoking = tokio::spawn(async move { broker_rev.revoke("fake").await });
    tokio::task::yield_now().await;
    let _ = release.send(());

    assert_eq!(
        refreshing.await.unwrap().unwrap_err(),
        McpOAuthErrorCode::Refresh,
        "stale refresh result must be discarded after sign-out"
    );
    revoking.await.unwrap().unwrap();
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    assert!(store.load("fake").unwrap().is_none());
    assert!(
        e.fake.revocations.load(Ordering::SeqCst) >= 2,
        "superseded tokens must be revoked upstream"
    );

    // Case 2: New login (`begin_login`) bumps epoch while a refresh is in flight.
    signed_in(&e).await;
    let before = e.broker.access_token("fake").await.unwrap();
    let (release2, gate2) = tokio::sync::oneshot::channel();
    *e.fake.refresh_gate.lock().unwrap() = Some(gate2);
    let broker_ref2 = e.broker.clone();
    let rejected2 = before.clone();
    let refreshing2 = tokio::spawn(async move { broker_ref2.refresh("fake", &rejected2).await });

    tokio::time::timeout(Duration::from_secs(10), e.fake.refresh_entered.notified())
        .await
        .expect("second refresh entered /token");

    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let _ = release2.send(());
    assert_eq!(
        refreshing2.await.unwrap().unwrap_err(),
        McpOAuthErrorCode::Refresh,
        "refresh started before new sign-in epoch must be discarded"
    );
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

#[tokio::test]
async fn shared_per_issuer_429_backoff_pauses_sibling_servers_on_same_issuer() {
    let e = env().await;
    let url = format!("{}/mcp", base(&e.fake));
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "sibling".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: url.clone(),
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();

    // Sign in both `fake` and `sibling` against the same issuer.
    signed_in(&e).await;
    let started = e
        .broker
        .begin_login(login("sibling"), REDIRECT)
        .await
        .unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();

    let tok_a = e.broker.access_token("fake").await.unwrap();
    let tok_b = e.broker.access_token("sibling").await.unwrap();

    *e.fake.refresh_override.lock().unwrap() = Some((429, r#"{"error":"slow_down"}"#.to_owned()));
    *e.fake.retry_after_override.lock().unwrap() = Some("45".to_owned());

    // First server hits 429 and records shared per-issuer backoff.
    assert!(e.broker.refresh("fake", &tok_a).await.is_err());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);

    // Sibling server sharing the same issuer is immediately deferred without hitting `/token`.
    *e.fake.refresh_override.lock().unwrap() = None;
    *e.fake.retry_after_override.lock().unwrap() = None;
    assert!(e.broker.refresh("sibling", &tok_b).await.is_err());
    assert_eq!(
        e.fake.refreshes.load(Ordering::SeqCst),
        1,
        "sibling server on same issuer must honor shared 429 backoff without dialing"
    );

    // Once backoff clears/expires, refresh succeeds.
    assert!(e.broker.clear_issuer_backoff(&base(&e.fake)));
    assert!(e.broker.refresh("sibling", &tok_b).await.is_ok());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cimd_fallback_activates_on_non_429_4xx_dcr_refusal_but_never_on_429() {
    let e = env().await;
    // Server does NOT advertise `client_id_metadata_document_supported` and refuses DCR with 403.
    e.fake.cimd.store(false, Ordering::SeqCst);
    *e.fake.dcr_override.lock().unwrap() = Some((403, r#"{"error":"access_denied"}"#.to_owned()));

    // Without a configured HTTPS CIMD URL, 403 returns DcrForbidden as before.
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::DcrForbidden
    );

    // Non-HTTPS CIMD URL is ignored (still DcrForbidden).
    e.broker
        .set_cimd_client_id_url(Some("http://insecure.example/client.json".to_owned()));
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::DcrForbidden
    );

    // Valid HTTPS CIMD URL automatically takes over on non-429 4xx (403, 400, 404).
    let cimd = "https://clients.example.com/goat-mcp-client.json";
    e.broker.set_cimd_client_id_url(Some(cimd.to_owned()));
    for status in [400, 401, 403, 404, 422] {
        *e.fake.dcr_override.lock().unwrap() = Some((
            status,
            r#"{"error":"registration_not_supported"}"#.to_owned(),
        ));
        let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
        let parsed = url::Url::parse(&started.authorization_url).unwrap();
        let cid = parsed
            .query_pairs()
            .find(|(k, _)| k == "client_id")
            .map(|(_, v)| v.into_owned());
        assert_eq!(
            cid.as_deref(),
            Some(cimd),
            "DCR HTTP {status} must fall back to configured HTTPS CIMD client_id"
        );
        let cb = browser(&started.authorization_url).await;
        e.broker.complete_login(cb).await.unwrap();
        let conn = e.broker.connection(&e.settings.get(), "fake");
        assert_eq!(conn.client, Some(McpOAuthClientKind::Cimd));
        e.broker.revoke("fake").await.unwrap();
    }

    // 429 from DCR must NOT fall back to CIMD (must propagate error & arm issuer backoff).
    *e.fake.dcr_override.lock().unwrap() = Some((429, r#"{"error":"slow_down"}"#.to_owned()));
    *e.fake.retry_after_override.lock().unwrap() = Some("20".to_owned());
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Registration
    );
    assert!(e.broker.issuer_backoff_remaining(&base(&e.fake)).is_some());

    // 5xx from DCR must NOT fall back to CIMD either.
    *e.fake.dcr_override.lock().unwrap() = Some((503, "down".to_owned()));
    assert_eq!(
        e.broker
            .begin_login(login("fake"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Registration
    );
}

#[tokio::test]
async fn sse_connect_deadline_separates_stream_open_timeout_from_401_and_403_challenges() {
    let e = env().await;
    signed_in(&e).await;
    e.broker
        .set_sse_connect_deadline(Duration::from_millis(120));
    let g = session(&e, "codex", "thr-sse").await.unwrap();

    // 1. Hanging SSE GET open hits the dedicated SSE connect deadline (504 transport error),
    // leaving the OAuth session Connected (NOT NeedsSignIn).
    e.fake.mcp_get_hang.store(true, Ordering::SeqCst);
    let resp = reqwest::Client::new()
        .get(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 504);
    let body = resp.text().await.unwrap();
    assert!(body.contains("mcp_gateway_sse_connect_timeout"), "{body}");
    assert_eq!(state_of(&e), McpOAuthState::Connected);

    // 2. When GET returns 403 insufficient_scope before the deadline, it surfaces as a step-up
    // challenge (NOT a transport timeout).
    e.fake.mcp_get_hang.store(false, Ordering::SeqCst);
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        r#"Bearer error="insufficient_scope", scope="mcp:stream""#.to_owned(),
    ));
    let resp_403 = reqwest::Client::new()
        .get(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(resp_403.status().as_u16(), 401);
    let body_403 = resp_403.text().await.unwrap();
    assert!(
        body_403.contains("mcp_oauth_insufficient_scope"),
        "{body_403}"
    );
    let pending = e
        .broker
        .pending_challenge("fake", None)
        .expect("403 step-up challenge recorded");
    assert_eq!(pending.scopes, vec!["mcp:stream"]);
}

#[tokio::test]
async fn unresolved_secret_placeholders_never_dial_http_mcp_servers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);
    let srv = tokio::spawn(async move {
        while let Ok((_stream, _)) = listener.accept().await {
            accepts_srv.fetch_add(1, Ordering::SeqCst);
        }
    });

    let e = env().await;
    let url_with_placeholder = format!("http://{addr}/${{MCP_TOKEN}}/mcp");
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "bad-url".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: url_with_placeholder.clone(),
                    headers: BTreeMap::new(),
                },
            );
            s.mcp_servers.insert(
                "bad-hdr".into(),
                McpServerConfig::Http {
                    enabled: true,
                    url: format!("http://{addr}/mcp"),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        goat2_contracts::McpSecretSlot::default(),
                    )]),
                },
            );
        })
        .unwrap();

    // 1. OAuth login refuses unresolved URL placeholder before dialing.
    assert_eq!(
        e.broker
            .begin_login(login("bad-url"), REDIRECT)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::InvalidRequest
    );

    // 2. Gateway refuses both URL and header unresolved placeholders before dialing.
    let g_url =
        e.broker
            .mint_gateway_token("thr-ph", "bad-url", &url_with_placeholder, &BTreeMap::new());
    let g_hdr = e.broker.mint_gateway_token(
        "thr-ph",
        "bad-hdr",
        &format!("http://{addr}/mcp"),
        &BTreeMap::from([("Authorization".into(), "Bearer ${API_SECRET}".into())]),
    );
    let gw_addr = serve(gateway_router(e.broker.clone())).await;
    for (srv_name, tok) in [("bad-url", g_url), ("bad-hdr", g_hdr)] {
        let resp = reqwest::Client::new()
            .post(format!("http://{gw_addr}/mcp/gateway/{srv_name}"))
            .header("authorization", format!("Bearer {tok}"))
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400);
        let body = resp.text().await.unwrap();
        assert!(
            body.contains("mcp_gateway_unresolved_placeholder"),
            "{body}"
        );
        assert!(!body.contains("API_SECRET") && !body.contains("MCP_TOKEN"));
    }

    // 3. McpServerStore validation and session resolution reject unresolved placeholders too.
    let store = McpServerStore::open(e.dir.path()).unwrap();
    assert!(
        store
            .upsert(
                &e.settings,
                "bad-input",
                McpServerInput::Http {
                    enabled: true,
                    url: format!("http://{addr}/mcp"),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: "Bearer ${ENV_TOKEN}".into(),
                        },
                    )]),
                },
            )
            .is_err()
    );
    let bundle = store
        .resolve_for_driver_kind_with_project_overrides(
            "codex",
            &e.settings.get(),
            &BTreeMap::from([("fake".into(), ProjectMcpServerEntry::Disabled)]),
            None,
            &Arc::new(ApprovalValues::default()),
            &std::collections::BTreeSet::new(),
            &ResolveCallerContext::default(),
        )
        .await;
    assert!(
        bundle
            .servers
            .iter()
            .all(|s| s.name != "fake" && s.name != "bad-url"),
        "project {{ disabled: true }} tombstone must suppress inherited `fake`, and bad-url must be skipped"
    );
    assert!(
        bundle
            .skipped
            .iter()
            .any(|s| s.name == "bad-url" && s.reason == SkipReason::InvalidConfig)
    );

    // Proof: ZERO TCP connections were ever attempted to the placeholder host.
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        0,
        "unresolved placeholder servers must never dial"
    );
    srv.abort();
}

#[tokio::test]
async fn idle_early_renewal_refreshes_near_expiry_tokens_in_background() {
    let e = env().await;
    signed_in(&e).await;
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);

    // Fresh token (60 minutes remaining): outside idle early-renewal window -> no refresh.
    assert_eq!(e.broker.renew_expiring_records().await, 0);
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);

    // Age token to 2 minutes before expiry (inside 5-minute idle lead, outside 1-minute active skew).
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().unwrap();
    rec.updated_at_ms = super::super::now_ms() - 3_600_000;
    rec.expires_at_ms = Some(super::super::now_ms() + 120_000);
    store.save(&rec).unwrap();

    assert_eq!(e.broker.renew_expiring_records().await, 1);
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    let renewed = store.load("fake").unwrap().unwrap();
    assert_ne!(renewed.access_token, "at-1");
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}
