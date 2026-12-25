use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::super::{
    AccountHttpEnv, PenAccountClient, PenAccountError, router_with_client_and_host,
};
use crate::http_guard::HttpGuard;

type PenReplyFn = Box<dyn Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync>;

struct RecordingClient {
    calls: Mutex<Vec<Value>>,
    reply: Mutex<PenReplyFn>,
}

impl RecordingClient {
    fn new(
        f: impl Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            reply: Mutex::new(Box::new(f)),
        })
    }
}

#[async_trait::async_trait]
impl PenAccountClient for RecordingClient {
    async fn call(
        &self,
        request: Value,
        _timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        self.calls.lock().unwrap().push(request.clone());
        (self.reply.lock().unwrap())(&request)
    }
}

async fn spawn_test_server(
    client: Arc<dyn PenAccountClient>,
    data_dir: Option<PathBuf>,
    ui_token: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let guard = HttpGuard::for_server(port);
    let app = router_with_client_and_host(
        client,
        data_dir,
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        ui_token.to_owned(),
        guard,
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://127.0.0.1:{port}"), handle)
}

#[tokio::test]
async fn anonymous_status_surfaces_mesh_join_and_redacts_jwt_reason() {
    let client = RecordingClient::new(|_| {
        Ok(json!({
            "signedIn": false,
            "bound": false,
            "meshJoin": {
                "state": "pending_approval",
                "targetMeshId": "mesh_a",
                "requestId": "8D65 E213",
                "queuedBy": "Mac Studio",
                "fingerprint": "8D65 E213 933E 02A1",
                "expiresAt": 1_770_086_400_000_i64,
                "reason": "leaked eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.sig123456"
            }
        }))
    });
    let (base, handle) = spawn_test_server(client.clone(), None, "secret-ui-token").await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base}/api/account/status"))
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["authGateRequired"], true);
    assert_eq!(body["meshJoin"]["state"], "pending_approval");
    assert_eq!(body["meshJoin"]["requestId"], "8D65 E213");
    assert_eq!(body["meshJoin"]["queuedBy"], "Mac Studio");
    assert!(!body["meshJoin"]["reason"].as_str().unwrap().contains("eyJ"));
    handle.abort();
}

#[tokio::test]
async fn pending_endpoints_require_ui_token_and_strip_raw_card_fields() {
    let client = RecordingClient::new(|req| match req["op"].as_str().unwrap_or("") {
        "account.pending" => Ok(json!({
            "requests": [{
                "id": "8D65 E213",
                "fingerprint": "8D65 E213 933E 02A1",
                "name": "MacBook Air",
                "nodeId": "node_demo_001",
                "email": "owner@trygoat.ai",
                "at": 1_770_000_000_000_i64,
                "expiresAt": 1_770_086_400_000_i64,
                "card": { "signPub": "RAW-KEY" },
                "assertion": "eyJhbGciOiJFZERTQSJ9.abc.def"
            }]
        })),
        "account.approve" | "account.deny" | "account.join.cancel" => Ok(json!({ "ok": true })),
        other => Err(PenAccountError::Refused(format!("unknown op {other}"))),
    });
    let (base, handle) = spawn_test_server(client.clone(), None, "secret-ui-token").await;
    let http = reqwest::Client::new();

    // Unauthenticated requests are rejected with 401.
    assert_eq!(
        http.get(format!("{base}/api/account/pending"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    for (path, payload) in [
        ("/api/account/pending/approve", r#"{"id":"8D65 E213"}"#),
        ("/api/account/pending/deny", r#"{"id":"8D65 E213"}"#),
        ("/api/account/join/cancel", "{}"),
    ] {
        let resp = http
            .post(format!("{base}{path}"))
            .header("content-type", "application/json")
            .body(payload)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED, "{path}");
    }

    // Authenticated GET /api/account/pending strips card/assertion.
    let resp = http
        .get(format!("{base}/api/account/pending"))
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text = resp.text().await.unwrap();
    assert!(!text.contains("RAW-KEY"));
    assert!(!text.contains("eyJ"));
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["requests"][0]["id"], "8D65 E213");
    assert_eq!(parsed["requests"][0]["name"], "MacBook Air");

    // Authenticated approve & cancel succeed and forward Pen's `subject` field.
    let resp = http
        .post(format!("{base}/api/account/pending/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"8D65 E213"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    {
        let calls = client.calls.lock().unwrap();
        let approve_call = calls
            .iter()
            .find(|c| c["op"] == "account.approve")
            .expect("account.approve call");
        assert_eq!(approve_call["subject"], "8D65 E213");
    }

    let resp = http
        .post(format!("{base}/api/account/join/cancel"))
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    handle.abort();
}

#[tokio::test]
async fn login_complete_forwards_has_host_phones_from_mesh_phones_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh").join("phones.json"),
        br#"{"phones":[{"id":"ph1"}]}"#,
    )
    .unwrap();

    let client = RecordingClient::new(|_| {
        Ok(json!({
            "signedIn": false,
            "meshJoin": { "state": "conflict_non_solo", "blocker": "paired_devices" }
        }))
    });
    let (base, handle) = spawn_test_server(
        client.clone(),
        Some(dir.path().to_path_buf()),
        "secret-ui-token",
    )
    .await;
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{base}/api/account/login/complete"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"provider":"google","deviceCode":"dev_123"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let calls = client.calls.lock().unwrap();
    let complete_call = calls
        .iter()
        .find(|c| c["op"] == "account.login.complete")
        .expect("account.login.complete call");
    assert_eq!(complete_call["hasHostPhones"], true);
    handle.abort();
}

#[tokio::test]
async fn phone_admit_endpoints_require_ui_token_and_persist_listed_phone_on_approve() {
    let dir = tempfile::tempdir().unwrap();
    let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"; // 32 zero bytes in base64url
    let client = RecordingClient::new(move |req| match req["op"].as_str() {
        Some("account.status") => Ok(json!({
            "signedIn": true,
            "deleting": false,
            "meshId": "mesh_phone_1",
            "acctGen": 7,
            "accountId": "acct_phone_1"
        })),
        Some("phone.account.pending") => Ok(json!({
            "requests": [{
                "id": "AbCdEfGhIjKlMnOp",
                "deviceName": "Jun's iPhone",
                "platform": "ios",
                "email": "owner@trygoat.ai",
                "code": "482913",
                "fingerprint": "8D65 E213 AAAA BBBB",
                "at": 1_760_000_000_000u64,
                "expiresAt": 1_760_000_600_000u64,
                "assertion": "RAW_ASSERTION_MUST_NOT_PASS",
                "signPub": "RAW_SIGNPUB_MUST_NOT_PASS"
            }]
        })),
        Some("phone.account.answer") if req["accept"] == true => Ok(json!({
            "id": "AbCdEfGhIjKlMnOp",
            "state": "approved",
            "meshId": "mesh_phone_1",
            "acctGen": 7,
            "accountId": "acct_phone_1",
            "deviceName": "Jun's iPhone",
            "platform": "ios",
            "noisePub": valid_noise_pub,
            "email": "owner@trygoat.ai"
        })),
        Some("phone.account.answer") => Ok(json!({
            "id": "AbCdEfGhIjKlMnOp",
            "state": "denied"
        })),
        _ => Ok(json!({})),
    });
    let (base, handle) = spawn_test_server(
        client.clone(),
        Some(dir.path().to_path_buf()),
        "secret-ui-token",
    )
    .await;
    let http = reqwest::Client::new();

    // Unauthenticated requests MUST fail 401.
    for (method, path) in [
        ("GET", "/api/account/phone-admits"),
        ("POST", "/api/account/phone-admits/approve"),
        ("POST", "/api/account/phone-admits/deny"),
    ] {
        let req = if method == "GET" {
            http.get(format!("{base}{path}"))
        } else {
            http.post(format!("{base}{path}"))
                .header("content-type", "application/json")
                .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
        };
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED, "{path}");
    }

    // GET returns sanitized view without raw assertion or signPub.
    let resp = http
        .get(format!("{base}/api/account/phone-admits"))
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text = resp.text().await.unwrap();
    assert!(!text.contains("RAW_ASSERTION_MUST_NOT_PASS"));
    assert!(!text.contains("RAW_SIGNPUB_MUST_NOT_PASS"));
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["requests"][0]["code"], "482913");

    // Approve persists the phone into <data_dir>/mesh/phones.json (T6 listed client).
    let resp = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let approved: Value = resp.json().await.unwrap();
    assert_eq!(approved["state"], "approved");
    assert!(approved["deviceId"].as_str().is_some_and(|s| s.len() == 26));
    assert!(goat2_host_mesh::account_join::host_has_paired_phones(
        dir.path()
    ));

    handle.abort();
}

#[tokio::test]
async fn phone_admit_approve_rolls_back_phones_json_if_daemon_logs_out_or_replaces_mesh_mid_approval()
 {
    let dir = tempfile::tempdir().unwrap();
    let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let status_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let status_calls_for_client = status_calls.clone();
    let client = RecordingClient::new(move |req| match req["op"].as_str() {
        Some("account.status") => {
            let n = status_calls_for_client.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                Ok(json!({
                    "signedIn": true,
                    "deleting": false,
                    "meshId": "mesh_before",
                    "acctGen": 3,
                    "accountId": "acct_1"
                }))
            } else {
                // Direct daemon logout + re-login (ABA acctGen bump) or replaceMesh happened!
                Ok(json!({
                    "signedIn": true,
                    "deleting": false,
                    "meshId": "mesh_before",
                    "acctGen": 4,
                    "accountId": "acct_1"
                }))
            }
        }
        Some("phone.account.answer") => Ok(json!({
            "id": "AbCdEfGhIjKlMnOp",
            "state": "approved",
            "meshId": "mesh_before",
            "acctGen": 3,
            "accountId": "acct_1",
            "deviceName": "Jun's iPhone",
            "platform": "ios",
            "noisePub": valid_noise_pub,
            "email": "owner@trygoat.ai"
        })),
        _ => Ok(json!({})),
    });
    let (base, handle) = spawn_test_server(
        client.clone(),
        Some(dir.path().to_path_buf()),
        "secret-ui-token",
    )
    .await;
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"AbCdEfGhIjKlMnOp"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "account_changed_during_approval");
    // Atomic rollback MUST leave zero persisted phones in <data_dir>/mesh/phones.json.
    assert!(!goat2_host_mesh::account_join::host_has_paired_phones(
        dir.path()
    ));
    handle.abort();
}

#[tokio::test]
async fn join_qr_refresh_preserves_desktop_request_id_and_returns_rotated_qr_request_id() {
    let client = RecordingClient::new(|req| match req["op"].as_str() {
        Some("account.join.qr.refresh") => Ok(json!({
            "requestId": "desk_req_original",
            "qrRequestId": "qr_req_rotated_2",
            "targetMeshId": "mesh_1",
            "qrApproverNodeId": "node_approver_1",
            "accountId": "acct_1",
            "qrPubKeyHash": "pubhash_1",
            "qrChallenge": "challenge_rotated_2",
            "qrExpiresAt": 1_800_000_090_000_i64,
            "qrVerifyCode": "654321"
        })),
        _ => Ok(json!({})),
    });
    let (base, handle) = spawn_test_server(client, None, "secret-ui-token").await;
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{base}/api/account/join/qr-refresh"))
        .bearer_auth("secret-ui-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["requestId"], "desk_req_original");
    assert_eq!(body["qrRequestId"], "qr_req_rotated_2");
    assert_eq!(body["qrChallenge"], "challenge_rotated_2");
    assert_eq!(body["qrVerifyCode"], "654321");
    handle.abort();
}

#[tokio::test]
async fn phone_admit_approve_verifies_optional_sas_code_and_rejects_mismatch_without_consuming() {
    let dir = tempfile::tempdir().unwrap();
    let valid_noise_pub = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let client = RecordingClient::new(move |req| match req["op"].as_str() {
        Some("account.status") => Ok(json!({
            "signedIn": true,
            "deleting": false,
            "meshId": "mesh_phone_sas",
            "acctGen": 9,
            "accountId": "acct_phone_sas"
        })),
        Some("phone.account.pending") => Ok(json!({
            "requests": [{
                "id": "AbCdEfGhIjKlMnOp",
                "deviceName": "Jun's iPhone",
                "platform": "ios",
                "email": "owner@trygoat.ai",
                "code": "482913",
                "fingerprint": "8D65 E213 AAAA BBBB",
                "at": 1_760_000_000_000u64,
                "expiresAt": 1_760_000_600_000u64
            }]
        })),
        Some("phone.account.answer") if req["accept"] == true => Ok(json!({
            "id": "AbCdEfGhIjKlMnOp",
            "state": "approved",
            "meshId": "mesh_phone_sas",
            "acctGen": 9,
            "accountId": "acct_phone_sas",
            "deviceName": "Jun's iPhone",
            "platform": "ios",
            "noisePub": valid_noise_pub
        })),
        _ => Ok(json!({})),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let guard = HttpGuard::for_server(port);
    let app = router_with_client_and_host(
        client.clone(),
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "secret-ui-token".to_owned(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
        crate::http_guard::middleware,
    ));
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    // Malformed verify code -> 400 invalid_verify_code, never touches Pen.
    let bad_fmt = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"12345"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_fmt.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_fmt.json::<Value>().await.unwrap()["error"],
        "invalid_verify_code"
    );

    // Unknown/expired request id when code is supplied -> 404 request_not_found.
    let missing = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"MissingReq123456","code":"482913"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
    assert_eq!(
        missing.json::<Value>().await.unwrap()["error"],
        "request_not_found"
    );

    // Mismatched code -> 409 verification_code_mismatch, NEVER calls phone.account.answer, no phones persisted.
    let mismatch = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"000000"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        mismatch.json::<Value>().await.unwrap()["error"],
        "verification_code_mismatch"
    );
    assert!(
        !client
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c["op"] == "phone.account.answer")
    );
    assert!(!goat2_host_mesh::account_join::host_has_paired_phones(
        dir.path()
    ));

    // Matching code (spaces tolerated) -> 200 approved and persisted.
    let ok = http
        .post(format!("{base}/api/account/phone-admits/approve"))
        .bearer_auth("secret-ui-token")
        .header("content-type", "application/json")
        .body(r#"{"id":"AbCdEfGhIjKlMnOp","code":"482 913"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    let approved: Value = ok.json().await.unwrap();
    assert_eq!(approved["state"], "approved");
    assert!(approved["deviceId"].as_str().is_some_and(|s| s.len() == 26));
    assert!(goat2_host_mesh::account_join::host_has_paired_phones(
        dir.path()
    ));

    handle.abort();
}
