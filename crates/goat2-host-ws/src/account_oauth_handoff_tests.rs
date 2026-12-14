use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::extract::State as AxumState;
use axum::http::StatusCode as AxumStatus;
use axum::routing::post;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::account_http::{
    AccountHttpEnv, DEFAULT_LOGIN_URL, PenAccountClient, PenAccountError, router_with_client,
};
use crate::http_guard::HttpGuard;

#[path = "account_oauth_fence_tests.rs"]
mod fence;

/// Answers /v1/device/complete-handoff with 503 for the first `failures` calls, then 200.
async fn spawn_flaky_auth_server(
    failures: usize,
) -> (String, Arc<Mutex<usize>>, tokio::task::JoinHandle<()>) {
    let calls = Arc::new(Mutex::new(0usize));
    let app = Router::new()
        .route(
            "/v1/device/complete-handoff",
            post(
                move |AxumState(calls): AxumState<Arc<Mutex<usize>>>| async move {
                    let n = {
                        let mut guard = calls.lock().unwrap();
                        *guard += 1;
                        *guard
                    };
                    if n <= failures {
                        (
                            AxumStatus::SERVICE_UNAVAILABLE,
                            axum::Json(json!({ "error": "unavailable" })),
                        )
                    } else {
                        (AxumStatus::OK, axum::Json(json!({ "ok": true })))
                    }
                },
            ),
        )
        .with_state(calls.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), calls, handle)
}

type MockAuthState = (Arc<Mutex<Vec<Value>>>, Option<&'static str>);

struct RecordingPenClient {
    calls: Arc<Mutex<Vec<Value>>>,
    complete_notify: Arc<Notify>,
    device_code: String,
    user_code: String,
}

#[async_trait]
impl PenAccountClient for RecordingPenClient {
    async fn call(
        &self,
        request: Value,
        _timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        self.calls.lock().unwrap().push(request.clone());
        match request.get("op").and_then(Value::as_str).unwrap_or("") {
            "account.login" => Ok(json!({
                "provider": "google",
                "deviceCode": self.device_code,
                "userCode": self.user_code,
                "verificationUri": "https://auth.trygoat.ai/device",
                "expiresIn": 600,
                "interval": 2
            })),
            "account.login.complete" => {
                self.complete_notify.notify_waiters();
                Ok(json!({
                    "bound": true,
                    "accountId": "acct-onb3",
                    "email": "jun@trygoat.ai",
                    "provider": "google",
                    "earlyAccess": {
                        "status": "active",
                        "relayAllowed": true,
                        "tier": "ultra",
                        "maxHosts": 100
                    }
                }))
            }
            _ => Ok(json!({ "bound": false })),
        }
    }
}

async fn spawn_mock_auth_server(
    reject_code: Option<&'static str>,
) -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    let state: MockAuthState = (received.clone(), reject_code);
    let app = Router::new()
        .route(
            "/v1/device/complete-handoff",
            post(
                |AxumState((log, bad)): AxumState<MockAuthState>,
                 axum::Json(payload): axum::Json<Value>| async move {
                    log.lock().unwrap().push(payload.clone());
                    if let Some(expected_bad) = bad
                        && payload.get("handoffCode").and_then(Value::as_str) == Some(expected_bad)
                    {
                        return (
                            AxumStatus::BAD_REQUEST,
                            axum::Json(json!({
                                "error": "invalid_handoff_code",
                                "message": format!("bad handoff code {expected_bad}")
                            })),
                        );
                    }
                    (AxumStatus::OK, axum::Json(json!({ "ok": true })))
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("http://127.0.0.1:{}", addr.port()),
        received,
        handle,
    )
}

async fn spawn_guarded_app(
    client: Arc<dyn PenAccountClient>,
    env: AccountHttpEnv,
    token: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let guard = HttpGuard::for_server(addr.port());
    let app = router_with_client(client, env, token.to_owned(), guard.clone()).layer(
        axum::middleware::from_fn_with_state(guard, crate::http_guard::middleware),
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

fn test_http() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn login_start_generates_direct_oauth_url_and_rejects_non_loopback_callback() {
    let pen = Arc::new(RecordingPenClient {
        calls: Arc::new(Mutex::new(Vec::new())),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-start-111".to_owned(),
        user_code: "ABCD-EFGH".to_owned(),
    });
    let (base, handle) = spawn_guarded_app(
        pen,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = test_http();

    // Both /api/account/login and /api/account/login/start return directOAuthUrl.
    for (path, origin) in [
        ("/api/account/login", "http://127.0.0.1:4242"),
        ("/api/account/login/start", "http://localhost:5733"),
    ] {
        let resp = http
            .post(format!("{base}{path}"))
            .bearer_auth("tok")
            .json(&json!({
                "provider": "google",
                "localCallbackOrigin": origin
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: Value = resp.json().await.unwrap();
        let direct_url = body["directOAuthUrl"]
            .as_str()
            .expect("directOAuthUrl must be present with exact casing");
        let parsed = url::Url::parse(direct_url).unwrap();
        assert_eq!(parsed.scheme(), "https");
        assert_eq!(parsed.host_str(), Some("auth.trygoat.ai"));
        assert_eq!(parsed.path(), "/v1/oauth/google/start");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("code").map(String::as_str), Some("ABCD-EFGH"));
        assert_eq!(
            params.get("callback").map(String::as_str),
            Some(format!("{origin}/api/account/oauth/callback").as_str())
        );
        assert!(
            params.get("state").is_some_and(|s| s.len() >= 32),
            "state must be >= 128-bit CSPRNG nonce"
        );
        assert_eq!(body["userCode"], "ABCD-EFGH");
        assert_eq!(body["deviceCode"], "dev-start-111");
        assert_eq!(body["verificationUri"], "https://auth.trygoat.ai/device");
    }

    // Omitting localCallbackOrigin omits directOAuthUrl cleanly.
    let resp = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("tok")
        .json(&json!({ "provider": "google" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert!(body.get("directOAuthUrl").is_none());

    // Non-loopback or malformed localCallbackOrigin is rejected with 400.
    for bad_origin in [
        "https://evil.example",
        "https://127.0.0.1:4242",
        "http://10.0.0.1:4242",
        "http://127.0.0.1",
        "http://127.0.0.1:4242/extra",
        "http://user@127.0.0.1:4242",
        "http://127.0.0.1:4242?x=1",
        "http://127.0.0.1:4242#frag",
    ] {
        let resp = http
            .post(format!("{base}/api/account/login"))
            .bearer_auth("tok")
            .json(&json!({
                "provider": "google",
                "localCallbackOrigin": bad_origin
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "expected 400 for localCallbackOrigin={bad_origin}"
        );
        let err_body: Value = resp.json().await.unwrap();
        assert_eq!(err_body["error"], "invalid_local_callback_origin");
    }

    handle.abort();
}

#[tokio::test]
async fn oauth_callback_validates_state_redeems_at_auth_kicks_pen_and_rejects_replay() {
    let (auth_base, auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let pen = Arc::new(RecordingPenClient {
        calls: Arc::new(Mutex::new(Vec::new())),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-direct-secret-123".to_owned(),
        user_code: "WXYZ-1234".to_owned(),
    });
    let (base, app_handle) = spawn_guarded_app(
        pen.clone(),
        AccountHttpEnv::for_test(false, false, auth_base),
        "tok",
    )
    .await;
    let http = test_http();

    // 1. Start login with our guarded server's loopback origin.
    let start_resp = http
        .post(format!("{base}/api/account/login"))
        .header("origin", "goat2-nightly://app")
        .bearer_auth("tok")
        .json(&json!({
            "provider": "google",
            "localCallbackOrigin": base
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), reqwest::StatusCode::OK);
    let start_body: Value = start_resp.json().await.unwrap();
    let direct_url = url::Url::parse(start_body["directOAuthUrl"].as_str().unwrap()).unwrap();
    let state = direct_url
        .query_pairs()
        .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
        .unwrap();

    // 2. Cross-site non-navigate fetch probe is blocked by http_guard (403).
    let probe = http
        .get(format!(
            "{base}/api/account/oauth/callback?state={state}&handoff=hand-probe-999"
        ))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-dest", "empty")
        .send()
        .await
        .unwrap();
    assert_eq!(probe.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Bad state returns 400 Recessed Precision HTML with security headers.
    let bad_state = http
        .get(format!(
            "{base}/api/account/oauth/callback?state=00000000000000000000000000000000&handoff=hand-999"
        ))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_state.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_state.headers().get("cache-control").unwrap(),
        "no-store"
    );
    assert_eq!(bad_state.headers().get("x-frame-options").unwrap(), "DENY");
    assert!(auth_calls.lock().unwrap().is_empty());

    // 4. Valid top-level cross-site browser navigation (NO Bearer token) succeeds.
    let notified = pen.complete_notify.notified();
    let ok_resp = http
        .get(format!(
            "{base}/api/account/oauth/callback?state={state}&handoff=handoff-secret-xyz"
        ))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(ok_resp.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(ok_resp.headers().get("pragma").unwrap(), "no-cache");
    assert_eq!(ok_resp.headers().get("x-frame-options").unwrap(), "DENY");
    assert_eq!(
        ok_resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(
        ok_resp.headers().get("referrer-policy").unwrap(),
        "no-referrer"
    );
    let csp = ok_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("default-src 'none'"));
    assert!(csp.contains("frame-ancestors 'none'"));

    let html = ok_resp.text().await.unwrap();
    assert!(html.contains("로그인 완료 · GOAT 2 앱으로 돌아가세요"));
    assert!(html.contains("Signed in · Return to GOAT 2"));
    assert!(html.contains("#020203"));
    assert!(html.contains(r#"href="goat2-nightly://open""#));
    assert!(html.contains("GOAT 2 앱 열기") && html.contains("Open GOAT 2"));
    assert!(html.contains("location.assign"));
    assert!(!html.contains(&state));
    assert!(!html.contains("dev-direct-secret-123"));
    assert!(!html.contains("handoff-secret-xyz"));

    // Optional Chromium evidence uses the real callback body and CSP with synthetic input.
    if std::env::var_os("GOAT2_CAPTURE_OAUTH_PAGE").is_some() {
        println!("OAUTH_PAGE {}", json!({"html": html, "csp": csp}));
    }

    // Verify exact payload sent to /v1/device/complete-handoff.
    let calls = auth_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        json!({
            "deviceCode": "dev-direct-secret-123",
            "handoffCode": "handoff-secret-xyz"
        })
    );

    // Verify the shared Pen completion ran.
    tokio::time::timeout(std::time::Duration::from_secs(2), notified)
        .await
        .expect("Pen account.login.complete must be triggered");
    assert!(pen.calls.lock().unwrap().iter().any(|c| {
        c.get("op").and_then(Value::as_str) == Some("account.login.complete")
            && c.get("deviceCode").and_then(Value::as_str) == Some("dev-direct-secret-123")
    }));

    // 5. Replaying the same state nonce is rejected (400, single-use).
    let replay = http
        .get(format!(
            "{base}/api/account/oauth/callback?state={state}&handoff=handoff-secret-xyz"
        ))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(auth_calls.lock().unwrap().len(), 1);

    app_handle.abort();
    auth_handle.abort();
}

#[tokio::test]
async fn manual_paste_handoff_requires_auth_redeems_code_and_returns_authenticated_status() {
    let (auth_base, auth_calls, auth_handle) = spawn_mock_auth_server(Some("WRONG-HANDOFF")).await;
    let pen = Arc::new(RecordingPenClient {
        calls: Arc::new(Mutex::new(Vec::new())),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-ssh-456".to_owned(),
        user_code: "SSH1-2345".to_owned(),
    });
    let (base, app_handle) = spawn_guarded_app(
        pen,
        AccountHttpEnv::for_test(false, false, auth_base),
        "secret-ui-token",
    )
    .await;
    let http = test_http();

    // 1. Unauthenticated POST /api/account/login/handoff -> 401.
    let unauth = http
        .post(format!("{base}/api/account/login/handoff"))
        .json(&json!({ "handoffCode": "GOAT-HANDOFF-42" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(unauth.headers().get("cache-control").unwrap(), "no-store");

    // 2. Start headless/SSH login (no localCallbackOrigin).
    let start = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "provider": "google" }))
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), reqwest::StatusCode::OK);

    // 3. Wrong pasted code -> 400, redacted error message, pending handoff kept for retry.
    let bad = http
        .post(format!("{base}/api/account/login/handoff"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "handoffCode": "WRONG-HANDOFF" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    let bad_body: Value = bad.json().await.unwrap();
    assert_eq!(bad_body["error"], "handoff_rejected");
    assert!(
        !bad_body["message"]
            .as_str()
            .unwrap_or("")
            .contains("WRONG-HANDOFF"),
        "error response must not echo handoffCode"
    );

    // 4. Retry with valid pasted code (without deviceCode) -> 200 { ok: true, authenticated: true, ... }.
    let ok = http
        .post(format!("{base}/api/account/login/handoff"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "handoffCode": "GOAT-HANDOFF-42" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    assert_eq!(ok.headers().get("cache-control").unwrap(), "no-store");
    let ok_body: Value = ok.json().await.unwrap();
    assert_eq!(ok_body["ok"], true);
    assert_eq!(ok_body["authenticated"], true);
    assert_eq!(ok_body["status"], "signed_in");
    assert_eq!(ok_body["account"]["email"], "jun@trygoat.ai");
    assert_eq!(ok_body["earlyAccess"]["tier"], "ultra");

    let calls = auth_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1],
        json!({
            "deviceCode": "dev-ssh-456",
            "handoffCode": "GOAT-HANDOFF-42"
        })
    );

    app_handle.abort();
    auth_handle.abort();
}

// The auth service was briefly unreachable when the browser came back: the handoff code is still unused there, so
// reloading the callback tab must retry with the same single-use state instead of saying the link expired.
#[tokio::test]
async fn oauth_callback_keeps_state_after_a_transient_auth_failure_so_a_reload_retries() {
    let (auth_base, auth_calls, auth_handle) = spawn_flaky_auth_server(1).await;
    let pen = Arc::new(RecordingPenClient {
        calls: Arc::new(Mutex::new(Vec::new())),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-flaky-1".to_owned(),
        user_code: "FLKY-2345".to_owned(),
    });
    let (base, app_handle) = spawn_guarded_app(
        pen.clone(),
        AccountHttpEnv::for_test(false, false, auth_base),
        "tok",
    )
    .await;
    let http = test_http();
    let start_body: Value = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("tok")
        .json(&json!({ "provider": "google", "localCallbackOrigin": base }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let direct_url = url::Url::parse(start_body["directOAuthUrl"].as_str().unwrap()).unwrap();
    let state = direct_url
        .query_pairs()
        .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
        .unwrap();
    let callback = |handoff: &'static str| {
        http.get(format!(
            "{base}/api/account/oauth/callback?state={state}&handoff={handoff}"
        ))
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
    };

    let first = callback("g2h_flaky_handoff").await.unwrap();
    assert_eq!(first.status(), reqwest::StatusCode::BAD_GATEWAY);
    assert_eq!(*auth_calls.lock().unwrap(), 1);

    let notified = pen.complete_notify.notified();
    let reload = callback("g2h_flaky_handoff").await.unwrap();
    assert_eq!(reload.status(), reqwest::StatusCode::OK);
    assert_eq!(*auth_calls.lock().unwrap(), 2);
    tokio::time::timeout(std::time::Duration::from_secs(2), notified)
        .await
        .expect("Pen completion must start after the retried redemption");

    // Once redeemed, the state is single-use again.
    let replay = callback("g2h_flaky_handoff").await.unwrap();
    assert_eq!(replay.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(*auth_calls.lock().unwrap(), 2);

    app_handle.abort();
    auth_handle.abort();
}

#[test]
fn a_sign_out_between_take_and_restore_keeps_the_state_gone() {
    use super::{PendingHandoff, PendingHandoffStore};
    let store = PendingHandoffStore::default();
    let entry = PendingHandoff {
        nonce: "n".repeat(64),
        desktop: None,
        device_code: "dev-signed-out".to_owned(),
        provider: "google".to_owned(),
        login_url: DEFAULT_LOGIN_URL.to_owned(),
        expires_at_ms: 10_000,
    };
    store.insert(entry.clone(), 0);
    let generation = store.generation();
    let taken = store.take_by_nonce(&entry.nonce, 1).expect("entry");
    store.clear();
    store.restore(taken, generation, 2);
    assert!(store.take_by_nonce(&entry.nonce, 3).is_none());

    // Without a sign-out it comes back, and an expired one does not.
    store.insert(entry.clone(), 0);
    let generation = store.generation();
    let taken = store.take_by_nonce(&entry.nonce, 1).expect("entry");
    store.restore(taken.clone(), generation, 2);
    let again = store.take_by_nonce(&entry.nonce, 3).expect("restored");
    store.restore(again, generation, 10_000);
    assert!(store.take_by_nonce(&entry.nonce, 10_001).is_none());
}

#[test]
fn direct_oauth_url_adds_select_account_prompt_only_for_google() {
    use super::build_direct_oauth_url;
    let google = build_direct_oauth_url(
        DEFAULT_LOGIN_URL,
        "google",
        "ABCD-EFGH",
        "http://127.0.0.1:4193",
        "nonce123",
    )
    .expect("google url");
    let parsed_g = url::Url::parse(&google).unwrap();
    let params_g: HashMap<String, String> = parsed_g.query_pairs().into_owned().collect();
    assert_eq!(
        params_g.get("prompt").map(String::as_str),
        Some("select_account")
    );

    let github = build_direct_oauth_url(
        DEFAULT_LOGIN_URL,
        "github",
        "ABCD-EFGH",
        "http://127.0.0.1:4193",
        "nonce123",
    )
    .expect("github url");
    let parsed_gh = url::Url::parse(&github).unwrap();
    let params_gh: HashMap<String, String> = parsed_gh.query_pairs().into_owned().collect();
    assert!(!params_gh.contains_key("prompt"));
}

#[tokio::test]
async fn handoff_rejects_captive_portal_html_and_empty_200_responses() {
    for (label, content_type, body) in [
        (
            "captive_html",
            "text/html; charset=utf-8",
            "<html><body>Wi-Fi Login</body></html>",
        ),
        ("empty_200", "application/json", ""),
    ] {
        let ct = content_type.to_owned();
        let body_str = body.to_owned();
        let app = Router::new().route(
            "/v1/device/complete-handoff",
            post(move || {
                let ct = ct.clone();
                let body_str = body_str.clone();
                async move {
                    (
                        AxumStatus::OK,
                        [(axum::http::header::CONTENT_TYPE, ct)],
                        body_str,
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let auth_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let auth_base = format!("http://127.0.0.1:{}", addr.port());

        let pen = Arc::new(RecordingPenClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            complete_notify: Arc::new(Notify::new()),
            device_code: format!("dev-{label}"),
            user_code: "CAPT-1234".to_owned(),
        });
        let (base, app_handle) = spawn_guarded_app(
            pen,
            AccountHttpEnv::for_test(false, false, auth_base),
            "tok",
        )
        .await;
        let http = test_http();
        let start = http
            .post(format!("{base}/api/account/login"))
            .bearer_auth("tok")
            .json(&json!({ "provider": "google", "localCallbackOrigin": base }))
            .send()
            .await
            .unwrap();
        let start_body: Value = start.json().await.unwrap();
        assert_eq!(start_body["expiresInSec"], 600);
        let direct_url = url::Url::parse(start_body["directOAuthUrl"].as_str().unwrap()).unwrap();
        let state = direct_url
            .query_pairs()
            .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
            .unwrap();
        let cb = http
            .get(format!(
                "{base}/api/account/oauth/callback?state={state}&handoff=g2h_captive_test"
            ))
            .header("sec-fetch-dest", "document")
            .send()
            .await
            .unwrap();
        assert_eq!(
            cb.status(),
            reqwest::StatusCode::BAD_GATEWAY,
            "expected 502 for {label}"
        );
        app_handle.abort();
        auth_handle.abort();
    }
}

// The paste-the-code path must tell Pen about paired phones exactly like the loopback callback and
// login/complete do, so Pen's solo-mesh guard refuses the account join on this host too.
#[tokio::test]
async fn manual_paste_handoff_tells_pen_about_paired_phones() {
    let (auth_base, _auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let pen = Arc::new(RecordingPenClient {
        calls: calls.clone(),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-phones-1".to_owned(),
        user_code: "PHON-1234".to_owned(),
    });
    let data_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(data_dir.path().join("mesh")).unwrap();
    std::fs::write(
        data_dir.path().join("mesh").join("phones.json"),
        br#"{"phones":[{"id":"phone-1"}]}"#,
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let guard = HttpGuard::for_server(addr.port());
    let app = crate::account_http::router_with_client_and_host(
        pen,
        Some(data_dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, auth_base),
        "secret-ui-token".to_owned(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
        crate::http_guard::middleware,
    ));
    let app_handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    let base = format!("http://127.0.0.1:{}", addr.port());
    let http = test_http();
    let start = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "provider": "google" }))
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), reqwest::StatusCode::OK);
    let ok = http
        .post(format!("{base}/api/account/login/handoff"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "handoffCode": "GOAT-HANDOFF-77" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    let complete = calls
        .lock()
        .unwrap()
        .iter()
        .find(|c| c.get("op").and_then(Value::as_str) == Some("account.login.complete"))
        .cloned()
        .expect("the handoff completes the login at Pen");
    assert_eq!(complete["hasHostPhones"], json!(true));
    app_handle.abort();
    auth_handle.abort();
}
