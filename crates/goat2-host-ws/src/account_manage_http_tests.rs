//! Security, partial-failure, and phone-router authorization tests for Account Management & Deletion.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::*;
use crate::http_guard::HttpGuard;

struct ScriptedPenClient {
    handler: Box<dyn Fn(Value) -> Result<Value, PenAccountError> + Send + Sync>,
}

#[async_trait]
impl PenAccountClient for ScriptedPenClient {
    async fn call(&self, request: Value, _timeout: Duration) -> Result<Value, PenAccountError> {
        (self.handler)(request)
    }
}

async fn spawn_local_app(
    client: Arc<dyn PenAccountClient>,
    data_dir: Option<PathBuf>,
    token: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let guard = HttpGuard::for_server(addr.port());
    let app = router_with_client_and_host(
        client,
        data_dir,
        None,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        token.to_owned(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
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

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn delete_and_unbind_reject_unauth_bad_phrase_and_email_mismatch() {
    let delete_called = Arc::new(AtomicBool::new(false));
    let dc = delete_called.clone();
    let client = Arc::new(ScriptedPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => Ok(json!({
                "bound": true,
                "signedIn": true,
                "accountId": "acct_1",
                "provider": "google",
                "account_identities": [{ "provider": "google", "email": "owner@trygoat.ai", "displayName": "Owner" }]
            })),
            Some("account.delete") => {
                dc.store(true, Ordering::SeqCst);
                Ok(json!({ "completed": true, "deleted": true, "steps": [] }))
            }
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base, handle) = spawn_local_app(client, None, "tok").await;
    let c = http();

    // 1. Missing bearer -> 401
    let r = c
        .post(format!("{base}/api/account/delete"))
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"owner@trygoat.ai"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Cross-origin Origin -> 403 by HttpGuard
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("origin", "https://evil.example")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"owner@trygoat.ai"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Wrong phrase -> 400 confirmation_required
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"delete account","confirmEmail":"owner@trygoat.ai"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"], "confirmation_required");

    // 4. Missing/wrong email -> 400 confirmation_email_mismatch
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"other@trygoat.ai"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"], "confirmation_email_mismatch");

    // 5. Unbind without confirm:true -> 400 confirmation_required
    let r = c
        .post(format!("{base}/api/account/unbind"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":false}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"], "confirmation_required");

    assert!(!delete_called.load(Ordering::SeqCst));
    handle.abort();
}

#[tokio::test]
async fn delete_partial_remote_failure_returns_502_pending_then_retry_succeeds_and_reads_hold() {
    let tmp = tempfile::tempdir().unwrap();
    let acct_state_path = tmp.path().join("account").join("state.json");
    std::fs::create_dir_all(acct_state_path.parent().unwrap()).unwrap();
    std::fs::write(&acct_state_path, r#"{"cached":true}"#).unwrap();
    let hold_path = tmp.path().join("pen").join("account-deleted.hold");
    std::fs::create_dir_all(hold_path.parent().unwrap()).unwrap();
    let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAE";
    let paired = json!({
        "enabled": true, "hostKey": key,
        "browsers": [{ "id": "b", "extensionId": "e", "noisePub": key, "instanceId": "i", "pairedAtMs": 1 }],
    });
    let folder = tmp.path().join("chrome-bridge");
    goat2_host_screen::chrome_bridge::ipc::ensure_secure_run_dir(&folder).unwrap();
    let settings = folder.join("ws.json");
    goat2_host_kit::durable_fs::write_json_atomic_private(&settings, &paired, false).unwrap();
    let bridge = crate::chrome_bridge_ws::shared_bridge(tmp.path()).unwrap();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        SignedIn,
        PendingRetry,
        Deleted,
    }
    let phase = Arc::new(Mutex::new(Phase::SignedIn));
    let phase_cb = phase.clone();
    let hold_cb = hold_path.clone();

    let client = Arc::new(ScriptedPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                let p = *phase_cb.lock().unwrap();
                match p {
                    Phase::SignedIn => Ok(json!({
                        "bound": true,
                        "signedIn": true,
                        "deleting": false,
                        "accountId": "acct_99",
                        "provider": "google",
                        "pushDeviceIds": ["dev_1", "dev_2"],
                        "account_identities": [{ "provider": "google", "email": "jun@trygoat.ai", "displayName": "Jun" }]
                    })),
                    Phase::PendingRetry => Ok(json!({
                        "bound": true,
                        "signedIn": false,
                        "deleting": true,
                        "accountId": "acct_99",
                        "provider": "google",
                        "account_identities": [{ "provider": "google", "email": "jun@trygoat.ai", "displayName": "Jun" }]
                    })),
                    Phase::Deleted => Ok(json!({
                        "bound": false,
                        "signedIn": false,
                        "deleting": false
                    })),
                }
            }
            Some("account.delete") => {
                let mut p = phase_cb.lock().unwrap();
                if *p == Phase::SignedIn {
                    *p = Phase::PendingRetry;
                    Ok(json!({
                        "accountId": "acct_99",
                        "completed": false,
                        "deleted": false,
                        "error": "remote login service unreachable",
                        "steps": [
                            { "step": "freeze_admissions", "status": "ok" },
                            { "step": "delete_remote_account", "status": "failed", "detail": "remote login service unreachable" },
                            { "step": "revoke_devices_and_push", "status": "skipped" },
                            { "step": "unbind_mesh_account", "status": "skipped" },
                            { "step": "clear_local_state", "status": "skipped" },
                            { "step": "disconnect_account_uplinks", "status": "skipped" }
                        ]
                    }))
                } else {
                    *p = Phase::Deleted;
                    std::fs::write(&hold_cb, "1\n").unwrap();
                    Ok(json!({
                        "accountId": "acct_99",
                        "completed": true,
                        "deleted": true,
                        "steps": [
                            { "step": "freeze_admissions", "status": "ok" },
                            { "step": "delete_remote_account", "status": "ok", "detail": "deleted remotely" },
                            { "step": "revoke_devices_and_push", "status": "ok" },
                            { "step": "unbind_mesh_account", "status": "ok" },
                            { "step": "clear_local_state", "status": "ok" },
                            { "step": "disconnect_account_uplinks", "status": "ok" }
                        ]
                    }))
                }
            }
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base, handle) = spawn_local_app(client, Some(tmp.path().to_path_buf()), "tok").await;
    let c = http();

    // 1. Initial attempt fails remotely -> 502 with deletionPending=true; local cache file NOT removed.
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(
            r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"JUN@trygoat.ai"}"#,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::BAD_GATEWAY);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"], "account_deletion_incomplete");
    assert_eq!(body["deleted"], false);
    assert_eq!(body["deletionPending"], true);
    assert_eq!(body["status"]["deletionPending"], true);
    assert_eq!(body["status"]["pendingDeletionAccountId"], "acct_99");
    assert_eq!(body["status"]["pendingDeletionEmail"], "jun@trygoat.ai");
    assert!(acct_state_path.exists());
    assert_eq!(bridge.browsers().len(), 1, "nothing was deleted yet");

    // 2. While deleting==true, login, redeem, logout, and unbind MUST all return 409 account_deleting.
    for (path, payload) in [
        ("/api/account/login", r#"{"provider":"google"}"#),
        ("/api/account/redeem", r#"{"code":"GOAT-ABCD-1234"}"#),
        ("/api/account/logout", r#"{}"#),
        ("/api/account/unbind", r#"{"confirm":true}"#),
    ] {
        let blocked = c
            .post(format!("{base}{path}"))
            .bearer_auth("tok")
            .header("content-type", "application/json")
            .body(payload)
            .send()
            .await
            .unwrap();
        assert_eq!(
            blocked.status(),
            reqwest::StatusCode::CONFLICT,
            "path={path}"
        );
        let b: Value = blocked.json().await.unwrap();
        assert_eq!(b["error"], "account_deleting", "path={path}");
    }

    // 3. Retry pending deletion (no confirmEmail required on retry) -> 200 deleted=true, cache wiped, deletionHold=true!
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::OK);
    let done: Value = r.json().await.unwrap();
    assert_eq!(done["deleted"], true);
    assert_eq!(done["completed"], true);
    assert_eq!(done["deletionPending"], false);
    assert_eq!(done["status"]["deletionPending"], false);
    assert_eq!(done["status"]["deletionHold"], true);
    assert!(bridge.browsers().is_empty());
    let kept: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        (&kept["browsers"], &kept["hostKey"]),
        (&json!([]), &json!(key))
    );
    assert!(!acct_state_path.exists());
    handle.abort();
}

#[tokio::test]
async fn delete_with_unbind_failure_returns_200_partial_warnings_and_hold_abort_returns_503() {
    // Case A: remote delete succeeded, unbind failed (mesh_bound remains true) -> 200 deleted=true + partialWarnings.
    let deleted_flag = Arc::new(AtomicBool::new(false));
    let df = deleted_flag.clone();
    let client_a = Arc::new(ScriptedPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                if df.load(Ordering::SeqCst) {
                    Ok(json!({ "bound": true, "signedIn": false, "deleting": false }))
                } else {
                    Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_u" }))
                }
            }
            Some("account.delete") => {
                df.store(true, Ordering::SeqCst);
                Ok(json!({
                    "accountId": "acct_u",
                    "completed": false,
                    "deleted": false,
                    "error": "every member must run pen 1.1",
                    "steps": [
                        { "step": "freeze_admissions", "status": "ok" },
                        { "step": "delete_remote_account", "status": "ok", "detail": "deleted remotely" },
                        { "step": "revoke_devices_and_push", "status": "ok" },
                        { "step": "unbind_mesh_account", "status": "failed", "detail": "every member must run pen 1.1" },
                        { "step": "clear_local_state", "status": "ok" },
                        { "step": "disconnect_account_uplinks", "status": "ok" }
                    ]
                }))
            }
            Some("account-unbind") => Ok(json!({ "results": [] })),
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base_a, handle_a) = spawn_local_app(client_a, None, "tok").await;
    let c = http();
    let resp = c
        .post(format!("{base_a}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["deleted"], true);
    assert_eq!(body["deletionPending"], false);
    assert_eq!(body["status"]["meshBound"], true);
    assert_eq!(body["partialWarnings"][0]["step"], "unbind_mesh_account");
    handle_a.abort();

    // Case B: hold file persistence aborted before deleting anything -> 503 account_deletion_blocked.
    let client_b = Arc::new(ScriptedPenClient {
        handler: Box::new(|req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_h" }))
            }
            Some("account.delete") => Ok(json!({
                "accountId": "acct_h",
                "completed": false,
                "deleted": false,
                "error": "persist the relay hold: disk full",
                "steps": [
                    { "step": "freeze_admissions", "status": "failed", "detail": "persist the relay hold: disk full" },
                    { "step": "delete_remote_account", "status": "skipped", "detail": "blocked: the relay hold could not be persisted; nothing deleted" }
                ]
            })),
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base_b, handle_b) = spawn_local_app(client_b, None, "tok").await;
    let resp = c
        .post(format!("{base_b}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "account_deletion_blocked");
    assert_eq!(body["deleted"], false);
    assert_eq!(body["deletionPending"], false);
    handle_b.abort();

    // Case C: no-login-service skip completed -> 200 deleted=true.
    let done_c = Arc::new(AtomicBool::new(false));
    let dc = done_c.clone();
    let client_c = Arc::new(ScriptedPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                if dc.load(Ordering::SeqCst) {
                    Ok(json!({ "bound": false, "signedIn": false, "deleting": false }))
                } else {
                    Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_local" }))
                }
            }
            Some("account.delete") => {
                dc.store(true, Ordering::SeqCst);
                Ok(json!({
                    "completed": true,
                    "deleted": true,
                    "steps": [
                        { "step": "freeze_admissions", "status": "ok" },
                        { "step": "delete_remote_account", "status": "skipped", "detail": "no login service or account id configured" },
                        { "step": "clear_local_state", "status": "ok" }
                    ]
                }))
            }
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base_c, handle_c) = spawn_local_app(client_c, None, "tok").await;
    let resp = c
        .post(format!("{base_c}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["deleted"], true);
    handle_c.abort();
}

#[tokio::test]
async fn delete_timeout_inflight_and_failed_status_reread_fail_closed_without_wiping_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let acct_state_path = tmp.path().join("account").join("state.json");
    std::fs::create_dir_all(acct_state_path.parent().unwrap()).unwrap();
    std::fs::write(&acct_state_path, r#"{"cached":true}"#).unwrap();

    // 1. Failed status re-read -> 504 account_deletion_status_unknown, cache preserved.
    let status_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sc = status_calls.clone();
    let client = Arc::new(ScriptedPenClient {
        handler: Box::new(move |req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                if sc.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_r" }))
                } else {
                    Err(PenAccountError::Unavailable("Pen daemon restarting".into()))
                }
            }
            Some("account.delete") => Ok(json!({
                "completed": true,
                "deleted": true,
                "steps": [{ "step": "delete_remote_account", "status": "ok" }]
            })),
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base, handle) = spawn_local_app(client, Some(tmp.path().to_path_buf()), "tok").await;
    let c = http();
    let r = c
        .post(format!("{base}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::GATEWAY_TIMEOUT);
    let b: Value = r.json().await.unwrap();
    assert_eq!(b["error"], "account_deletion_status_unknown");
    assert_eq!(b["inFlight"], true);
    assert!(acct_state_path.exists());
    handle.abort();

    // 2. Pen Refused "currently being deleted" -> 409 account_deletion_in_progress.
    let client_inflight = Arc::new(ScriptedPenClient {
        handler: Box::new(|req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_i" }))
            }
            Some("account.delete") => Err(PenAccountError::Refused(
                "this account is currently being deleted".into(),
            )),
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base_i, handle_i) = spawn_local_app(client_inflight, None, "tok").await;
    let r = c
        .post(format!("{base_i}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::CONFLICT);
    let b: Value = r.json().await.unwrap();
    assert_eq!(b["error"], "account_deletion_in_progress");
    assert_eq!(b["inFlight"], true);
    handle_i.abort();

    // 3. Pen timeout -> 504 account_deletion_timeout.
    let client_to = Arc::new(ScriptedPenClient {
        handler: Box::new(|req| match req.get("op").and_then(Value::as_str) {
            Some("account.status") => {
                Ok(json!({ "bound": true, "signedIn": true, "accountId": "acct_t" }))
            }
            Some("account.delete") => Err(PenAccountError::Unavailable(
                "Pen request timed out.".into(),
            )),
            other => Err(PenAccountError::Refused(format!("unexpected {other:?}"))),
        }),
    });
    let (base_t, handle_t) = spawn_local_app(client_to, None, "tok").await;
    let r = c
        .post(format!("{base_t}/api/account/delete"))
        .bearer_auth("tok")
        .header("content-type", "application/json")
        .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), reqwest::StatusCode::GATEWAY_TIMEOUT);
    let b: Value = r.json().await.unwrap();
    assert_eq!(b["error"], "account_deletion_timeout");
    assert_eq!(b["inFlight"], true);
    handle_t.abort();
}

#[tokio::test]
async fn remote_logout_and_unbind_are_blocked_before_pen() {
    let called = Arc::new(AtomicBool::new(false));
    let flag = called.clone();
    let client = Arc::new(ScriptedPenClient {
        handler: Box::new(move |_| {
            flag.store(true, Ordering::SeqCst);
            Ok(json!({}))
        }),
    });
    let app = super::manage::phone_account_router_with_client(
        client,
        None,
        AccountHttpEnv::for_test(false, false, "https://login.example"),
        None,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    let c = http();
    let base = format!("http://127.0.0.1:{port}");
    for (path, body) in [
        ("/api/account/logout", "{}"),
        ("/api/account/unbind", "{\"confirm\":true}"),
    ] {
        let response = c
            .post(format!("{base}{path}"))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN, "{path}");
        let payload: Value = response.json().await.unwrap();
        assert_eq!(payload["error"], "REMOTE_SELF_LOCKOUT_BLOCKED");
    }
    assert!(
        !called.load(Ordering::SeqCst),
        "pen was called for a remote logout or unbind"
    );
    handle.abort();
}

/// Answers once it was told to, without blocking the caller, so the caller can be cancelled meanwhile.
struct SlowPenClient {
    working: tokio::sync::Notify,
    finish: tokio::sync::Notify,
    deleted: AtomicBool,
    /// Finishes only after the caller stopped waiting.
    late: bool,
}

#[async_trait]
impl PenAccountClient for SlowPenClient {
    async fn call(&self, request: Value, _timeout: Duration) -> Result<Value, PenAccountError> {
        if request["op"] == "account.delete" {
            self.working.notify_one();
            self.finish.notified().await;
            self.deleted.store(true, Ordering::SeqCst);
            if self.late {
                return Err(PenAccountError::Unavailable("timed out".into()));
            }
            let steps = json!([{ "step": "delete_remote_account", "status": "ok" }]);
            return Ok(json!({ "completed": true, "steps": steps }));
        }
        let here = !self.deleted.load(Ordering::SeqCst);
        let who = json!([{ "provider": "google", "email": "a@example.com", "displayName": "A" }]);
        Ok(
            json!({ "bound": here, "signedIn": here, "deleting": false, "accountId": "a", "provider": "google", "account_identities": who }),
        )
    }
}

/// As when a phone deletes the account: Pen closes that phone's connection before the deletion is done.
#[tokio::test]
async fn a_deletion_finishes_after_the_one_who_asked_is_gone() {
    for late in [false, true] {
        delete_and_leave(late).await;
    }
}

async fn delete_and_leave(late: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let cached = tmp.path().join("account").join("state.json");
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    std::fs::write(&cached, "{}").unwrap();
    let pen = Arc::new(SlowPenClient {
        working: Default::default(),
        finish: Default::default(),
        deleted: Default::default(),
        late,
    });
    let mut app = router_with_client_and_host(
        pen.clone(),
        Some(tmp.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok".to_owned(),
        HttpGuard::for_server(1),
    );
    let body =
        r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"a@example.com"}"#;
    let request = axum::http::Request::post("/api/account/delete")
        .header("host", "127.0.0.1:1")
        .header("authorization", "Bearer tok")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    {
        let asked = tower_service::Service::call(&mut app, request);
        tokio::select! {
            _ = asked => panic!("Pen has not answered"),
            () = pen.working.notified() => {}
        }
    }
    pen.finish.notify_one();
    let cleaned = async {
        while cached.exists() {
            tokio::task::yield_now().await;
        }
    };
    let cleaned = tokio::time::timeout(Duration::from_secs(20), cleaned).await;
    cleaned.expect("the deletion was cut off");
}
