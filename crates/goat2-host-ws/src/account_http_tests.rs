//! Tests for local account HTTP routes.
use super::*;
use std::net::SocketAddr;

struct MockPenClient {
    handler: Box<dyn Fn(Value) -> Result<Value, PenAccountError> + Send + Sync>,
}

#[async_trait]
impl PenAccountClient for MockPenClient {
    async fn call(&self, request: Value, _timeout: Duration) -> Result<Value, PenAccountError> {
        (self.handler)(request)
    }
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

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn unauthenticated_and_cross_origin_requests_are_rejected() {
    let client = Arc::new(MockPenClient {
        handler: Box::new(|_| Ok(json!({}))),
    });
    let (base, handle) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "secret-ui-token",
    )
    .await;
    let http = http_client();

    // 1. Missing Bearer token -> 401
    let resp = http
        .get(format!("{base}/api/account/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Disallowed cross-origin Origin header -> 403 by HttpGuard
    let resp = http
        .get(format!("{base}/api/account/status"))
        .header("origin", "https://evil.example")
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Cross-site Sec-Fetch-Site without allowlisted Origin -> 403
    let resp = http
        .post(format!("{base}/api/account/logout"))
        .header("sec-fetch-site", "cross-site")
        .bearer_auth("secret-ui-token")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
    handle.abort();
}

#[tokio::test]
async fn status_auth_gate_flag_and_disabled_github_provider_503() {
    let client = Arc::new(MockPenClient {
        handler: Box::new(|_| Ok(json!({ "bound": false }))),
    });
    let (base, handle) = spawn_guarded_app(
        client.clone(),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();

    let resp = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["authGateRequired"], true);
    assert_eq!(body["status"], "anonymous");
    assert_eq!(body["loginUrl"], DEFAULT_LOGIN_URL);
    assert_eq!(body["providers"]["google"], "enabled");
    assert_eq!(body["providers"]["github"], "disabled");
    assert!(body["account"].is_null());
    assert!(body["earlyAccess"].is_null());

    // Disabled GitHub returns 503 oauth_provider_not_configured.
    let resp = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"github"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let err_body: Value = resp.json().await.unwrap();
    assert_eq!(err_body["error"], "oauth_provider_not_configured");
    handle.abort();

    // GOAT2_DISABLE_AUTH_GATE=1 flips authGateRequired -> false.
    let (base_dis, handle_dis) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let body: Value = http
        .get(format!("{base_dis}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["authGateRequired"], false);
    handle_dis.abort();
}

#[tokio::test]
async fn login_redeem_logout_flow_strips_raw_jwts_and_enforces_allow_proxy_false() {
    let signed_in = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signed_in_cb = signed_in.clone();
    let client = Arc::new(MockPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.login") => Ok(json!({
                "provider": "google",
                "deviceCode": "dev_123",
                "userCode": "ABCD-EFGH",
                "verificationUri": "https://auth.trygoat.ai/device?code=ABCD-EFGH",
                "expiresAt": 1796560000000_i64,
                "interval": 5,
                "entitlement": "eyJhbGciOiJFZERTQSJ9.secret.sig"
            })),
            Some("account.login.complete") => {
                signed_in_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(json!({
                    "provider": "google",
                    "loginUrl": "https://auth.trygoat.ai",
                    "entitlement": "eyJhbGciOiJFZERTQSJ9.secret.sig",
                    "account": {
                        "bound": true,
                        "accountId": "acct_42",
                        "provider": "google",
                        "account_identities": [{
                            "provider": "google",
                            "email": "jun@trygoat.ai",
                            "displayName": "Jun"
                        }]
                    }
                }))
            }
            Some("account.early_access.redeem") => Ok(json!({
                "accountId": "acct_42",
                "status": "early_access",
                "relayAllowed": true,
                "tier": "pro",
                "maxHosts": 15,
                "maxPhones": 5,
                "allowProxy": true,
                "capBytes": 1073741824000_u64,
                "entitlement": "eyJhbGciOiJFZERTQSJ9.rawjwt.shouldneverleak"
            })),
            Some("account.status") => {
                if signed_in_cb.load(std::sync::atomic::Ordering::SeqCst) {
                    Ok(json!({
                        "bound": true,
                        "accountId": "acct_42",
                        "provider": "google",
                        "account_identities": [{
                            "provider": "google",
                            "email": "jun@trygoat.ai",
                            "displayName": "Jun"
                        }]
                    }))
                } else {
                    Ok(json!({ "bound": false }))
                }
            }
            Some("account.logout") => {
                signed_in_cb.store(false, std::sync::atomic::Ordering::SeqCst);
                Ok(json!({ "signedOut": true }))
            }
            other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();

    // 1. Start device login
    let resp = http
        .post(format!("{base}/api/account/login"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text_start = resp.text().await.unwrap();
    assert!(!text_start.contains("eyJ"));
    let start: Value = serde_json::from_str(&text_start).unwrap();
    assert_eq!(start["deviceCode"], "dev_123");
    assert_eq!(start["userCode"], "ABCD-EFGH");
    assert_eq!(start["intervalSec"], 5);
    assert_eq!(start["expiresAtMs"], 1796560000000_i64);

    // 2. Complete device login
    let resp = http
        .post(format!("{base}/api/account/login/complete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google","deviceCode":"dev_123"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text_complete = resp.text().await.unwrap();
    assert!(!text_complete.contains("eyJ"));
    let complete: Value = serde_json::from_str(&text_complete).unwrap();
    assert_eq!(complete["authenticated"], true);
    assert_eq!(complete["authGateRequired"], false);
    assert_eq!(complete["account"]["accountId"], "acct_42");
    assert_eq!(complete["account"]["email"], "jun@trygoat.ai");
    assert_eq!(complete["earlyAccess"]["allowProxy"], false);

    // 3. Redeem invite code (malformed rejected, valid succeeds with allowProxy=false & zero JWT)
    let bad = http
        .post(format!("{base}/api/account/redeem"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"code":"NOT-A-CODE"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);

    let resp = http
        .post(format!("{base}/api/account/redeem"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"code":"goat-ab12-cd34"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text_redeem = resp.text().await.unwrap();
    assert!(!text_redeem.contains("eyJ"));
    let redeem: Value = serde_json::from_str(&text_redeem).unwrap();
    assert_eq!(redeem["earlyAccess"]["status"], "earlyAccess");
    assert_eq!(redeem["earlyAccess"]["relayAllowed"], true);
    assert_eq!(redeem["earlyAccess"]["tier"], "pro");
    assert_eq!(redeem["earlyAccess"]["maxHosts"], 15);
    assert_eq!(redeem["earlyAccess"]["maxPhones"], 5);
    assert_eq!(redeem["earlyAccess"]["allowProxy"], false);
    assert_eq!(redeem["earlyAccess"]["monthlyCapBytes"], 1073741824000_u64);

    // 4. Subsequent GET /api/account/status reflects redeemed early access
    let status_after: Value = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_after["earlyAccess"]["relayAllowed"], true);
    assert_eq!(status_after["earlyAccess"]["allowProxy"], false);

    // 5. Logout resets authenticated -> false
    let resp = http
        .post(format!("{base}/api/account/logout"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let logged_out: Value = resp.json().await.unwrap();
    assert_eq!(logged_out["authenticated"], false);
    assert_eq!(logged_out["authGateRequired"], true);
    assert!(logged_out["account"].is_null());
    assert!(logged_out["earlyAccess"].is_null());
    handle.abort();
}

#[tokio::test]
async fn login_complete_passes_expires_and_interval_and_does_not_falsely_waitlist() {
    let captured_complete_req = Arc::new(Mutex::new(None::<Value>));
    let captured_cb = captured_complete_req.clone();
    let client = Arc::new(MockPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.login.complete") => {
                *captured_cb.lock().unwrap() = Some(req);
                Ok(json!({
                    "provider": "google",
                    "loginUrl": "https://auth.trygoat.ai",
                    "account": {
                        "bound": true,
                        "accountId": "acct_ultra_1",
                        "provider": "google",
                        "account_identities": [{
                            "provider": "google",
                            "email": "jun@lidgeai.com",
                            "displayName": "Jun"
                        }]
                    }
                }))
            }
            other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();

    let resp = http
        .post(format!("{base}/api/account/login/complete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google","deviceCode":"dev_abc"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["authGateRequired"], false);
    assert_eq!(body["earlyAccess"]["relayAllowed"], true);
    assert_ne!(body["earlyAccess"]["tier"], "waitlist");
    assert_ne!(body["earlyAccess"]["status"], "waitlist");
    assert_eq!(body["earlyAccess"]["allowProxy"], false);

    let sent = captured_complete_req
        .lock()
        .unwrap()
        .clone()
        .expect("captured pen request");
    assert_eq!(sent["expiresIn"], 600);
    assert_eq!(sent["interval"], 2);
    assert_eq!(sent["deviceCode"], "dev_abc");
    handle.abort();
}

#[tokio::test]
async fn login_complete_recovers_200_via_account_status_when_code_already_consumed() {
    let client = Arc::new(MockPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.login.complete") => Err(PenAccountError::Refused(
                "device code already used or expired".to_owned(),
            )),
            Some("account.status") => Ok(json!({
                "bound": true,
                "accountId": "acct_already_signed_in",
                "provider": "google",
                "account_identities": [{
                    "provider": "google",
                    "email": "jun@lidgeai.com",
                    "displayName": "Jun"
                }]
            })),
            other => Err(PenAccountError::Refused(format!("unexpected op {other:?}"))),
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();

    let resp = http
        .post(format!("{base}/api/account/login/complete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google","deviceCode":"dev_consumed","expiresIn":300,"interval":3}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["authGateRequired"], false);
    assert_eq!(body["account"]["accountId"], "acct_already_signed_in");
    assert_eq!(body["earlyAccess"]["relayAllowed"], true);
    assert_ne!(body["earlyAccess"]["tier"], "waitlist");
    handle.abort();
}

#[tokio::test]
async fn explicit_waitlist_preserved_and_entitlement_claims_decoded_without_leaking_jwt() {
    // 1. Explicit waitlist from Pen stays waitlist.
    let waitlist_client = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Ok(json!({
                "bound": true,
                "accountId": "acct_waitlist",
                "earlyAccess": {
                    "status": "waitlist",
                    "relayAllowed": false,
                    "tier": "waitlist"
                }
            }))
        }),
    });
    let (base_wl, handle_wl) = spawn_guarded_app(
        waitlist_client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();
    let wl: Value = http
        .get(format!("{base_wl}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wl["authenticated"], true);
    assert_eq!(wl["earlyAccess"]["status"], "waitlist");
    assert_eq!(wl["earlyAccess"]["tier"], "waitlist");
    assert_eq!(wl["earlyAccess"]["relayAllowed"], false);
    handle_wl.abort();

    // 2. Non-secret claims decoded from <data_dir>/pen/entitlement.token without exposing JWT
    //    (e.g., jun@lidgeai.com ultra entitlement with capBytes: 0 -> maxHosts: 100, unmetered).
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("pen")).unwrap();
    let payload_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
        br#"{"accountId":"acct_c7c1db28c7e8800027425fdb","tier":"ultra","relayAllowed":true,"capBytes":0,"allowProxy":true}"#,
    );
    let fake_jwt = format!("eyJhbGciOiJFZERTQSJ9.{payload_b64}.secret_sig_never_leak");
    std::fs::write(dir.path().join("pen").join("entitlement.token"), &fake_jwt).unwrap();

    let ultra_client = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Ok(json!({
                "bound": true,
                "accountId": "acct_c7c1db28c7e8800027425fdb",
                "provider": "google",
                "account_identities": [{
                    "provider": "google",
                    "email": "jun@lidgeai.com",
                    "displayName": "Jun"
                }]
            }))
        }),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let guard = HttpGuard::for_server(addr.port());
    let app = router_with_client_and_host(
        ultra_client,
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok".to_owned(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
        crate::http_guard::middleware,
    ));
    let handle_u = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let resp_text = http
        .get(format!(
            "http://127.0.0.1:{}/api/account/status",
            addr.port()
        ))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!resp_text.contains("secret_sig_never_leak"));
    assert!(!resp_text.contains("eyJ"));
    let ultra: Value = serde_json::from_str(&resp_text).unwrap();
    assert_eq!(ultra["authenticated"], true);
    assert_eq!(ultra["account"]["email"], "jun@lidgeai.com");
    assert_eq!(ultra["earlyAccess"]["tier"], "ultra");
    assert_eq!(ultra["earlyAccess"]["status"], "earlyAccess");
    assert_eq!(ultra["earlyAccess"]["relayAllowed"], true);
    assert_eq!(ultra["earlyAccess"]["maxHosts"], 100);
    assert!(ultra["earlyAccess"]["maxPhones"].is_null());
    assert!(ultra["earlyAccess"]["monthlyCapBytes"].is_null());
    assert_eq!(ultra["earlyAccess"]["allowProxy"], false);
    handle_u.abort();
}

#[tokio::test]
async fn status_handles_signed_out_deleting_waitlist_and_pen_unavailable() {
    let http = http_client();

    // 1. Explicit signedIn=false while mesh remains bound -> anonymous, authGateRequired=true.
    let client_signed_out = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Ok(json!({
                "bound": true,
                "signedIn": false,
                "accountId": "acct_old",
                "deleting": false
            }))
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client_signed_out,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let body: Value = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["authGateRequired"], true);
    assert_eq!(body["status"], "anonymous");
    handle.abort();

    // 2. deleting=true -> NOT authenticated even if accountId is present.
    let client_deleting = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Ok(json!({
                "bound": true,
                "signedIn": false,
                "accountId": "acct_del",
                "deleting": true
            }))
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client_deleting,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let body: Value = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["status"], "deleting");
    handle.abort();

    // 3. Authenticated waitlist user -> authGateRequired=true (unless GOAT2_DISABLE_AUTH_GATE=1).
    let client_waitlist = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Ok(json!({
                "bound": true,
                "signedIn": true,
                "accountId": "acct_wl",
                "earlyAccess": { "status": "waitlist", "tier": "waitlist", "relayAllowed": false }
            }))
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client_waitlist.clone(),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let body: Value = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["authGateRequired"], true);
    handle.abort();

    let (base_bypass, handle_bypass) = spawn_guarded_app(
        client_waitlist,
        AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let body: Value = http
        .get(format!("{base_bypass}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["authGateRequired"], false);
    handle_bypass.abort();

    // 4. Pen Unavailable -> HTTP 503 pen_unavailable when gate enabled, HTTP 200 authGateRequired=false when disabled.
    let client_down = Arc::new(MockPenClient {
        handler: Box::new(|_| {
            Err(PenAccountError::Unavailable(
                "Pen daemon is not running.".into(),
            ))
        }),
    });
    let (base_down, handle_down) = spawn_guarded_app(
        client_down.clone(),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let resp = http
        .get(format!("{base_down}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let err_body: Value = resp.json().await.unwrap();
    assert_eq!(err_body["error"], "pen_unavailable");
    handle_down.abort();

    let (base_down_dis, handle_down_dis) = spawn_guarded_app(
        client_down,
        AccountHttpEnv::for_test(true, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let resp = http
        .get(format!("{base_down_dis}/api/account/status"))
        .bearer_auth("tok")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let ok_body: Value = resp.json().await.unwrap();
    assert_eq!(ok_body["authGateRequired"], false);
    handle_down_dis.abort();
}

#[tokio::test]
async fn login_complete_error_does_not_recover_preexisting_account() {
    let client = Arc::new(MockPenClient {
        handler: Box::new(|req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => Ok(json!({
                "bound": true,
                "signedIn": true,
                "accountId": "acct_A"
            })),
            Some("account.login.complete") => {
                Err(PenAccountError::Refused("the sign-in was denied".into()))
            }
            _ => Ok(json!({})),
        }),
    });
    let (base, handle) = spawn_guarded_app(
        client,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let resp = http_client()
        .post(format!("{base}/api/account/login/complete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google","deviceCode":"dev_B"}"#)
        .send()
        .await
        .unwrap();
    assert_ne!(resp.status(), reqwest::StatusCode::OK);
    handle.abort();
}

// #5588: 30 rapid sign-in starts all reached the login service. The host now forwards at most LOGIN_START_LIMIT per
// rolling LOGIN_START_WINDOW per data dir and answers the rest 429 rate_limited with Retry-After.
fn counting_device_flow_pen(
    logins: Arc<std::sync::atomic::AtomicUsize>,
) -> Arc<dyn PenAccountClient> {
    Arc::new(MockPenClient {
        handler: Box::new(move |req| {
            if req["op"] == "account.login" {
                logins.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Ok(json!({
                    "deviceCode": "dc-5588",
                    "userCode": "ABCD-EFGH",
                    "verificationUri": "https://auth.example.com/device",
                    "expiresIn": 600,
                    "interval": 5
                }));
            }
            Ok(json!({}))
        }),
    })
}

async fn spawn_router(
    router: Router,
    port_guard: HttpGuard,
    listener: tokio::net::TcpListener,
) -> (String, tokio::task::JoinHandle<()>) {
    let addr: SocketAddr = listener.local_addr().unwrap();
    let app = router.layer(axum::middleware::from_fn_with_state(
        port_guard,
        crate::http_guard::middleware,
    ));
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

async fn spawn_data_dir_app(
    client: Arc<dyn PenAccountClient>,
    data_dir: &std::path::Path,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let guard = HttpGuard::for_server(listener.local_addr().unwrap().port());
    let router = router_with_client_and_host(
        client,
        Some(data_dir.to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok".to_owned(),
        guard.clone(),
    );
    spawn_router(router, guard, listener).await
}

async fn start_login(http: &reqwest::Client, base: &str, path: &str) -> reqwest::Response {
    http.post(format!("{base}{path}"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google"}"#)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn rapid_sign_in_starts_over_both_urls_are_throttled_and_never_reach_pen() {
    let logins = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (base, handle) = spawn_guarded_app(
        counting_device_flow_pen(logins.clone()),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();
    let attempts = (0..12).map(|i| {
        let (http, base) = (http.clone(), base.clone());
        let path = if i % 2 == 0 {
            "/api/account/login"
        } else {
            "/api/account/login/start"
        };
        async move { start_login(&http, &base, path).await }
    });
    let responses = futures_util::future::join_all(attempts).await;
    let mut ok = 0;
    let mut throttled = 0;
    for resp in responses {
        match resp.status() {
            reqwest::StatusCode::OK => ok += 1,
            reqwest::StatusCode::TOO_MANY_REQUESTS => {
                throttled += 1;
                let retry_after: u64 = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .expect("a 429 carries Retry-After in seconds");
                assert!((1..=60).contains(&retry_after), "{retry_after}");
                assert_eq!(
                    resp.headers()
                        .get("cache-control")
                        .and_then(|v| v.to_str().ok()),
                    Some("no-store")
                );
                let body: Value = resp.json().await.unwrap();
                assert_eq!(body["error"], "rate_limited");
                assert!(
                    body["message"]
                        .as_str()
                        .unwrap()
                        .starts_with("Too many sign-in attempts.")
                );
            }
            other => panic!("unexpected status {other}"),
        }
    }
    assert_eq!((ok, throttled), (LOGIN_START_LIMIT, 12 - LOGIN_START_LIMIT));
    assert_eq!(
        logins.load(std::sync::atomic::Ordering::SeqCst),
        LOGIN_START_LIMIT
    );
    handle.abort();
}

#[tokio::test]
async fn unauthenticated_or_invalid_sign_in_starts_spend_no_budget() {
    let logins = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (base, handle) = spawn_guarded_app(
        counting_device_flow_pen(logins.clone()),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();
    for _ in 0..10 {
        let resp = http
            .post(format!("{base}/api/account/login"))
            .header("content-type", "application/json")
            .body(r#"{"provider":"google"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
        let resp = http
            .post(format!("{base}/api/account/login"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(r#"{"provider":"myspace"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    }
    for _ in 0..LOGIN_START_LIMIT {
        assert_eq!(
            start_login(&http, &base, "/api/account/login")
                .await
                .status(),
            reqwest::StatusCode::OK
        );
    }
    assert_eq!(
        start_login(&http, &base, "/api/account/login")
            .await
            .status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        logins.load(std::sync::atomic::Ordering::SeqCst),
        LOGIN_START_LIMIT
    );
    handle.abort();
}

#[tokio::test]
async fn routers_of_one_data_dir_share_the_start_limit_and_another_data_dir_does_not() {
    let logins = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let shared = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let pen = counting_device_flow_pen(logins.clone());
    let (first, h1) = spawn_data_dir_app(pen.clone(), shared.path()).await;
    let (second, h2) = spawn_data_dir_app(pen.clone(), shared.path()).await;
    let (elsewhere, h3) = spawn_data_dir_app(pen, other.path()).await;
    let http = http_client();
    for i in 0..LOGIN_START_LIMIT {
        let base = if i % 2 == 0 { &first } else { &second };
        assert_eq!(
            start_login(&http, base, "/api/account/login")
                .await
                .status(),
            reqwest::StatusCode::OK
        );
    }
    assert_eq!(
        start_login(&http, &second, "/api/account/login/start")
            .await
            .status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "a second router of the same data dir is a way around the limit"
    );
    assert_eq!(
        start_login(&http, &elsewhere, "/api/account/login")
            .await
            .status(),
        reqwest::StatusCode::OK
    );
    for h in [h1, h2, h3] {
        h.abort();
    }
}

#[test]
fn the_sign_in_start_window_rolls() {
    let limiter = LoginStartLimiter::default();
    let t0 = std::time::Instant::now();
    for i in 0..LOGIN_START_LIMIT as u64 {
        assert_eq!(limiter.try_reserve(t0 + Duration::from_secs(i)), Ok(()));
    }
    assert_eq!(
        limiter.try_reserve(t0 + Duration::from_secs(10)),
        Err(Duration::from_secs(50)),
        "the wait runs until the oldest start leaves the window"
    );
    assert_eq!(
        limiter.try_reserve(t0 + LOGIN_START_WINDOW),
        Ok(()),
        "the oldest start left"
    );
    assert!(
        limiter.try_reserve(t0 + LOGIN_START_WINDOW).is_err(),
        "and the window is full again"
    );
    assert_eq!(limiter.try_reserve(t0 + LOGIN_START_WINDOW * 3), Ok(()));
    let throttled = login_start_throttled(Duration::from_millis(1_500));
    assert_eq!(throttled.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(throttled.headers().get(header::RETRY_AFTER).unwrap(), "2");
    assert_eq!(
        login_start_throttled(Duration::ZERO)
            .headers()
            .get(header::RETRY_AFTER)
            .unwrap(),
        "1"
    );
}

#[tokio::test]
async fn a_start_pen_could_not_take_spends_no_budget() {
    // Pen still starting: the start never reached the login service, so it must not count (C-gate P3).
    let logins = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let unavailable_left = Arc::new(std::sync::atomic::AtomicUsize::new(LOGIN_START_LIMIT + 2));
    let pen = {
        let (logins, unavailable_left) = (logins.clone(), unavailable_left.clone());
        Arc::new(MockPenClient {
            handler: Box::new(move |req| {
                if req["op"] != "account.login" {
                    return Ok(json!({}));
                }
                if unavailable_left
                    .fetch_update(
                        std::sync::atomic::Ordering::SeqCst,
                        std::sync::atomic::Ordering::SeqCst,
                        |n| n.checked_sub(1),
                    )
                    .is_ok()
                {
                    return Err(PenAccountError::Unavailable("pen is starting".into()));
                }
                logins.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(json!({
                    "deviceCode": "dc-5588",
                    "userCode": "ABCD-EFGH",
                    "verificationUri": "https://auth.example.com/device",
                    "expiresIn": 600
                }))
            }),
        })
    };
    let (base, handle) = spawn_guarded_app(
        pen,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok",
    )
    .await;
    let http = http_client();
    for _ in 0..LOGIN_START_LIMIT + 2 {
        assert_eq!(
            start_login(&http, &base, "/api/account/login")
                .await
                .status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );
    }
    for _ in 0..LOGIN_START_LIMIT {
        assert_eq!(
            start_login(&http, &base, "/api/account/login")
                .await
                .status(),
            reqwest::StatusCode::OK
        );
    }
    assert_eq!(
        start_login(&http, &base, "/api/account/login")
            .await
            .status(),
        reqwest::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        logins.load(std::sync::atomic::Ordering::SeqCst),
        LOGIN_START_LIMIT
    );
    handle.abort();
}
