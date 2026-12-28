//! Sign-in lifecycle around the gateway: a disabled server, needs-sign-in announcements and a
//! token the server refuses even after a refresh.

use super::*;

fn set_server(e: &Env, enabled: bool, url: Option<String>) {
    let url = url.unwrap_or_else(|| format!("{}/mcp", base(&e.fake)));
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "fake".into(),
                McpServerConfig::Http {
                    enabled,
                    url,
                    headers: BTreeMap::new(),
                },
            );
        })
        .unwrap();
}

#[tokio::test]
async fn the_gateway_refuses_a_server_turned_off_during_a_session() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200, "{body}");
    let seen = e.fake.upstream_auth_seen.lock().unwrap().len();
    set_server(&e, false, None);
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("mcp_gateway_server_disabled"), "{body}");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), seen);
}

#[tokio::test]
async fn a_refused_refresh_is_announced() {
    let e = env().await;
    signed_in(&e).await;
    let mut rx = e.broker.watch_changes();
    rx.borrow_and_update();
    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    let current = e.broker.access_token("fake").await.unwrap();
    assert!(e.broker.refresh("fake", &current).await.is_err());
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
    assert!(
        rx.has_changed().unwrap(),
        "the UI hears that the server needs a new sign-in"
    );
}

#[tokio::test]
async fn a_server_refusing_even_a_fresh_token_needs_sign_in() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let mut rx = e.broker.watch_changes();
    rx.borrow_and_update();
    e.fake.mcp_always_unauthorized.store(true, Ordering::SeqCst);
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["data"]["reason"], "mcp_oauth_sign_in_required");
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
    assert!(rx.has_changed().unwrap());
    // The next call does not refresh again: the person has to sign in.
    let _ = call(&g, &g.token, &[]).await;
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn external_disabled_prevents_oauth_discovery_and_token_use_until_reenabled() {
    let e = env().await;
    signed_in(&e).await;
    let login_started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let callback = browser(&login_started.authorization_url).await;
    set_server(&e, false, None);
    assert_eq!(
        e.broker.complete_login(callback).await,
        Err(McpOAuthErrorCode::InvalidState)
    );
    assert!(matches!(
        e.broker.begin_login(login("fake"), REDIRECT).await,
        Err(McpOAuthErrorCode::NotHttpServer)
    ));
    assert!(e.broker.access_token("fake").await.is_err());
    set_server(&e, true, None);
    assert!(e.broker.access_token("fake").await.is_ok());
}

#[tokio::test]
async fn unreachable_oauth_discovery_enters_cooldown_and_avoids_repeated_probes() {
    let e = env().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let url = format!("http://{addr}/mcp");
    set_server(&e, true, Some(url.clone()));

    assert_eq!(
        e.broker
            .discover_sign_in("fake", &url, None)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    let after_first = hits.load(Ordering::SeqCst);
    assert!(after_first >= 1, "expected initial probe to hit server");

    // Second discovery within cooldown must short-circuit without touching the network.
    assert_eq!(
        e.broker
            .discover_sign_in("fake", &url, None)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        after_first,
        "unreachable OAuth discovery endpoint must be served from cooldown cache without stalling"
    );

    // Explicit retry/reconnect clears the cooldown and probes again immediately.
    e.broker.clear_discovery_cooldown("fake");
    assert_eq!(
        e.broker
            .discover_sign_in("fake", &url, None)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    let after_retry = hits.load(Ordering::SeqCst);
    assert!(
        after_retry > after_first,
        "clearing cooldown on explicit retry must allow re-probing"
    );

    // Explicit discover_sign_in_fresh also clears cooldown immediately.
    assert_eq!(
        e.broker
            .discover_sign_in_fresh("fake", &url, None)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    let after_fresh = hits.load(Ordering::SeqCst);
    assert!(
        after_fresh > after_retry,
        "explicit fresh discovery must bypass and clear cooldown"
    );

    // Revoking/reconnecting also clears cooldown.
    e.broker.revoke("fake").await.unwrap();
    assert_eq!(
        e.broker
            .discover_sign_in("fake", &url, None)
            .await
            .unwrap_err(),
        McpOAuthErrorCode::Discovery
    );
    assert!(
        hits.load(Ordering::SeqCst) > after_fresh,
        "revoke/reconnect must clear discovery cooldown"
    );
    srv.abort();
}
