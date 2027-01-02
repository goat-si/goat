//! What the OAuth broker's own requests carry and to whom, which addresses it takes, how long discovery may last, and
//! a client registration the authorization server forgot.

use std::time::Duration;

use goat2_contracts::{McpSecretInput, McpServerInput};

use super::*;

fn set_headers(e: &Env, headers: &[(&str, &str)]) {
    let headers = headers
        .iter()
        .map(|(name, value)| {
            let value = (*value).to_owned();
            ((*name).to_owned(), McpSecretInput::Value { value })
        })
        .collect();
    let input = McpServerInput::Http {
        enabled: true,
        url: format!("{}/mcp", base(&e.fake)),
        headers,
    };
    McpServerStore::open(e.dir.path())
        .unwrap()
        .upsert(&e.settings, "fake", input)
        .unwrap();
}

/// [env] with the broker the host opens, which finds the configured header values.
async fn opened() -> Env {
    let mut e = env().await;
    e.broker = Arc::new(McpOAuthBroker::open(e.dir.path(), e.settings.clone()).unwrap());
    e.broker.set_scope(e.scope.clone());
    e
}

fn requests(e: &Env, path: &str) -> Vec<HeaderMap> {
    let seen = e.fake.requests.lock().unwrap();
    let of = seen.iter().filter(|(p, _)| p == path);
    of.map(|(_, headers)| headers.clone()).collect()
}

#[tokio::test]
async fn configured_headers_go_with_oauth_requests_to_the_servers_own_origin() {
    let e = opened().await;
    // Allowed non-forbidden headers reach the server's own origin; auth/cookie/oversized are stripped.
    set_headers(
        &e,
        &[
            ("User-Agent", "acme-proxy/7"),
            ("X-Tenant", "blue"),
            ("X-Api-Key", "k-hunter2"),
            ("Cookie", "sid=hunter2"),
            ("X-Huge", &"h".repeat(64 * 1024)),
        ],
    );
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    e.broker.refresh("fake", &current).await.unwrap();
    e.broker.revoke("fake").await.unwrap();
    let host = base(&e.fake).strip_prefix("http://").unwrap().to_owned();
    for path in [
        "/mcp",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/register",
        "/token",
        "/revoke",
    ] {
        let seen = requests(&e, path);
        assert!(!seen.is_empty(), "{path}");
        for headers in seen {
            assert_eq!(headers["user-agent"], "acme-proxy/7", "{path}");
            assert_eq!(headers["x-tenant"], "blue", "{path}");
            assert_eq!(headers["host"], host, "{path}");
            for gone in ["x-api-key", "cookie", "authorization", "x-huge"] {
                assert!(!headers.contains_key(gone), "{path} got {gone}");
            }
        }
    }
    // Forbidden framing/protocol headers are rejected at config save time before any OAuth call.
    let store = McpServerStore::open(e.dir.path()).unwrap();
    let url = format!("{}/mcp", base(&e.fake));
    for n in "Host Content-Length Transfer-Encoding Connection TE Upgrade".split(' ') {
        let headers = BTreeMap::from([(n.into(), McpSecretInput::Value { value: "x".into() })]);
        let input = McpServerInput::Http {
            enabled: true,
            url: url.clone(),
            headers,
        };
        assert!(store.upsert(&e.settings, "fake", input).is_err(), "{n}");
    }
}

#[tokio::test]
async fn another_origin_gets_none_of_the_configured_headers() {
    let e = opened().await;
    set_headers(&e, &[("User-Agent", "acme-proxy/7"), ("X-Tenant", "blue")]);
    let seen: Arc<Mutex<Vec<HeaderMap>>> = Arc::default();
    let log = seen.clone();
    // The same host on another port is another origin.
    let other = Router::new().route(
        "/token",
        post(move |headers: HeaderMap| async move {
            log.lock().unwrap().push(headers);
            axum::Json(json!({"access_token": "at-x", "token_type": "Bearer"}))
        }),
    );
    let addr = serve(other).await;
    *e.fake.token_endpoint.lock().unwrap() = Some(format!("http://{addr}/token"));
    signed_in(&e).await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].contains_key("x-tenant"));
    let agent = seen[0]["user-agent"].to_str().unwrap();
    assert!(agent.starts_with("goat2-mcp-oauth/"), "{agent}");
    assert_eq!(requests(&e, "/register")[0]["x-tenant"], "blue");
}

#[tokio::test]
async fn an_address_that_reads_two_ways_is_refused_unnamed() {
    let e = env().await;
    let port = base(&e.fake).rsplit(':').next().unwrap().to_owned();
    for url in [
        format!("http://user:hunter2@127.0.0.1:{port}/mcp"),
        "http://127.0.0.1:/hunter2".to_owned(),
        format!("http://b\u{fc}cher.localhost:{port}/hunter2"),
        format!("http://127.0.0.1\\@localhost:{port}/hunter2"),
    ] {
        e.settings
            .update(|s| {
                let config = McpServerConfig::Http {
                    enabled: true,
                    url: url.clone(),
                    headers: BTreeMap::new(),
                };
                s.mcp_servers.insert("fake".into(), config);
            })
            .unwrap();
        let refused = e.broker.begin_login(login("fake"), REDIRECT).await;
        let code = refused.unwrap_err();
        assert_eq!(code, McpOAuthErrorCode::InvalidRequest, "{url}");
        assert!(!format!("{code:?} {}", code.message()).contains("hunter2"));
    }
    assert!(e.fake.requests.lock().unwrap().is_empty());
}

/// Takes nine seconds for every name.
struct SlowNames;

#[async_trait::async_trait]
impl super::super::net_guard::Resolve for SlowNames {
    async fn resolve(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        // discipline-allow: test-fixed-sleep the slow lookup itself, on a paused clock
        tokio::time::sleep(Duration::from_secs(9)).await;
        Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])
    }
}

#[tokio::test]
async fn discovery_ends_within_twenty_seconds_whatever_the_server_does() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let held = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.push(stream);
        }
    });
    let guard = NetGuard::new(Arc::new(SlowNames));
    let url = format!("http://slow.example:{port}/mcp");
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let found = super::super::discovery::discover(&guard, &url).await;
    let took = started.elapsed();
    assert_eq!(found.unwrap_err(), McpOAuthErrorCode::Discovery);
    // Timers end on the next full millisecond.
    assert!(took <= Duration::from_millis(20_010), "{took:?}");
    held.abort();
}

async fn numbered() -> Env {
    let e = env().await;
    e.fake.numbered_clients.store(true, Ordering::SeqCst);
    e
}

fn forget(e: &Env, client: &str) {
    let mut forgotten = e.fake.forgotten_clients.lock().unwrap();
    forgotten.insert(client.to_owned());
}

#[tokio::test]
async fn a_refresh_registers_again_once_when_the_server_forgot_the_client() {
    let e = numbered().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    forget(&e, "dyn-client-1");
    let fresh = e.broker.refresh("fake", &current).await.unwrap();
    assert_ne!(fresh, current);
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 2);
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    assert_eq!(
        store.load("fake").unwrap().unwrap().client_id,
        "dyn-client-2"
    );

    // A server that knows none of them is asked for one more and no further.
    forget(&e, "dyn-client-2");
    forget(&e, "dyn-client-3");
    assert!(e.broker.refresh("fake", &fresh).await.is_err());
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 3);
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
}

#[tokio::test]
async fn a_sign_in_never_reuses_a_client_the_server_forgot() {
    let e = numbered().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    forget(&e, "dyn-client-1");
    // No new registration now either.
    e.fake.dcr.store(false, Ordering::SeqCst);
    assert!(e.broker.refresh("fake", &current).await.is_err());
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
    e.fake.dcr.store(true, Ordering::SeqCst);
    signed_in(&e).await;
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_code_exchange_registers_again_once_when_the_server_forgot_the_client() {
    for (outlives, registered) in [(true, 2), (false, 2)] {
        let e = numbered().await;
        e.fake
            .codes_outlive_clients
            .store(outlives, Ordering::SeqCst);
        let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
        let cb = browser(&started.authorization_url).await;
        forget(&e, "dyn-client-1");
        let done = e.broker.complete_login(cb).await;
        assert_eq!(done.is_ok(), outlives, "{done:?}");
        assert_eq!(e.fake.registrations.load(Ordering::SeqCst), registered);
        if !outlives {
            assert_eq!(done.unwrap_err(), McpOAuthErrorCode::TokenExchange);
            signed_in(&e).await;
        }
        assert_eq!(state_of(&e), McpOAuthState::Connected);
    }
}

#[tokio::test]
async fn a_client_the_authorization_page_refused_is_not_used_again() {
    let e = numbered().await;
    signed_in(&e).await;
    for (error, registered) in [("access_denied", 1), ("invalid_client", 2)] {
        let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
        let mut cb = browser(&started.authorization_url).await;
        cb.error = Some(error.into());
        let refused = e.broker.complete_login(cb).await.unwrap_err();
        assert_eq!(refused, McpOAuthErrorCode::AccessDenied);
        e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
        let count = e.fake.registrations.load(Ordering::SeqCst);
        assert_eq!(count, registered, "{error}");
    }
}

#[tokio::test]
async fn a_refresh_after_a_dropped_client_never_registers_without_a_redirect_address() {
    let e = numbered().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let mut cb = browser(&started.authorization_url).await;
    cb.error = Some("invalid_client".into());
    e.broker.complete_login(cb).await.unwrap_err();
    // The old sign-in still works until its token has to be renewed.
    assert_eq!(e.broker.access_token("fake").await.unwrap(), current);
    forget(&e, "dyn-client-1");
    assert!(e.broker.refresh("fake", &current).await.is_err());
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 1);
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
}

#[tokio::test]
async fn a_client_id_a_person_entered_is_never_replaced() {
    let e = numbered().await;
    let mut request = login("fake");
    request.client_id = Some("static-client-9".into());
    let started = e.broker.begin_login(request, REDIRECT).await.unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    let current = e.broker.access_token("fake").await.unwrap();
    forget(&e, "static-client-9");
    assert!(e.broker.refresh("fake", &current).await.is_err());
    assert_eq!(e.fake.registrations.load(Ordering::SeqCst), 0);
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
}
