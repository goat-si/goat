use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_host_mesh::phones::Phones;
use goat2_host_mesh::qr_crypto::phone_bind_session_v1;
use goat2_host_mesh::temp_web_sessions::TempWebAdmission;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};

use super::{
    AccountHttpEnv, PenAccountClient, PenAccountError, phone_account_router_with_client,
    router_with_client_and_host, shared_temp_web_sessions_for_data_dir,
};
use crate::http_guard::HttpGuard;
use crate::ws::phone::VerifiedOwnerPhone;

const PHONE_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const PHONE_NOISE_PUB: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

type ReplyFn = Box<dyn Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync>;

struct MockPen {
    calls: Mutex<Vec<Value>>,
    reply: ReplyFn,
}

impl MockPen {
    fn new(
        f: impl Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            reply: Box::new(f),
        })
    }
}

#[async_trait::async_trait]
impl PenAccountClient for MockPen {
    async fn call(&self, request: Value, _timeout: Duration) -> Result<Value, PenAccountError> {
        self.calls.lock().unwrap().push(request.clone());
        (self.reply)(&request)
    }
}

fn verified_owner() -> VerifiedOwnerPhone {
    VerifiedOwnerPhone {
        phone_id: PHONE_ID.into(),
        noise_pub: PHONE_NOISE_PUB.into(),
        paired_at: "2026-12-01T00:00:00Z".into(),
    }
}

#[tokio::test]
async fn web_sessions_list_and_revoke_report_revoked_vs_pending_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = shared_temp_web_sessions_for_data_dir(dir.path());
    let future_exp = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
        + 3_600_000;
    let _guard = sessions
        .connect(TempWebAdmission {
            session_id: "tws_0123456789abcdef".into(),
            noise_pub: PHONE_NOISE_PUB.into(),
            origin: "https://app.trygoat.ai".into(),
            browser_label: Some("Safari 19 on macOS".into()),
            ip_region: Some("Seoul, KR".into()),
            approver_phone_id: PHONE_ID.into(),
            expires_at_ms: future_exp,
            idle_timeout_ms: 1_800_000,
        })
        .unwrap();

    // Case 1: Pen is reachable -> status == "revoked"
    let pen_ok = MockPen::new(|req| match req["op"].as_str().unwrap_or("") {
        "temp_web.list" => Ok(json!({ "sessions": [] })),
        "temp_web.revoke" => Ok(json!({ "revoked": true })),
        other => Err(PenAccountError::Refused(format!("unexpected {other}"))),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router_with_client_and_host(
        pen_ok.clone(),
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "ui-tok".into(),
        HttpGuard::for_server(port),
    );
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let http = reqwest::Client::new();
    let list_resp = http
        .get(format!("http://127.0.0.1:{port}/api/account/web-sessions"))
        .bearer_auth("ui-tok")
        .send()
        .await
        .unwrap();
    assert_eq!(list_resp.status(), reqwest::StatusCode::OK);
    let list_body: Value = list_resp.json().await.unwrap();
    assert_eq!(list_body["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(
        list_body["sessions"][0]["sessionId"],
        "tws_0123456789abcdef"
    );

    let rev_resp = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/web-sessions/revoke"
        ))
        .bearer_auth("ui-tok")
        .json(&json!({ "sessionId": "tws_0123456789abcdef" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), reqwest::StatusCode::OK);
    let rev_body: Value = rev_resp.json().await.unwrap();
    assert_eq!(rev_body["status"], "revoked");
    assert_eq!(rev_body["durableLocalFence"], true);
    assert_eq!(rev_body["penAcknowledged"], true);
    assert!(sessions.is_revoked("tws_0123456789abcdef"));
    srv.abort();

    // Case 2: Pen is unreachable (partition) -> local fence persists and status == "pending_revoke"
    let pen_down = MockPen::new(|_| Err(PenAccountError::Unavailable("partitioned".into())));
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let app2 = router_with_client_and_host(
        pen_down,
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "ui-tok".into(),
        HttpGuard::for_server(port2),
    );
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, app2).await;
    });
    let rev2 = http
        .post(format!(
            "http://127.0.0.1:{port2}/api/account/web-sessions/revoke"
        ))
        .bearer_auth("ui-tok")
        .json(&json!({ "sessionId": "tws_9876543210fedcba" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rev2.status(), reqwest::StatusCode::OK);
    let rev2_body: Value = rev2.json().await.unwrap();
    assert_eq!(rev2_body["status"], "pending_revoke");
    assert_eq!(rev2_body["durableLocalFence"], true);
    assert_eq!(rev2_body["penAcknowledged"], false);
    assert!(sessions.is_revoked("tws_9876543210fedcba"));
    srv2.abort();
}

#[tokio::test]
async fn qr_mesh_join_approve_requires_pinned_sign_pub_and_inspect_never_leaks_verify_code() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::load(dir.path()));
    phones.add_phone_for_test(PHONE_ID, PHONE_NOISE_PUB);
    // Persist the test phone so phone_account_router's Phones::load sees it.
    let mesh_dir = dir.path().join("mesh");
    std::fs::create_dir_all(&mesh_dir).unwrap();
    std::fs::write(
        mesh_dir.join("phones.json"),
        serde_json::to_vec(&json!({
            "phones": [{
                "id": PHONE_ID,
                "noisePub": PHONE_NOISE_PUB,
                "name": "Owner iPhone",
                "platform": "ios",
                "pairedAt": "2026-12-01T00:00:00Z",
                "trustLevel": "owner",
                "scopes": ["orchestration:read", "orchestration:operate", "settings:write"]
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let kp = Ed25519KeyPair::from_seed_unchecked(&[0x42; 32]).unwrap();
    let sign_pub_b64 = URL_SAFE_NO_PAD.encode(kp.public_key().as_ref());
    let noise_pub_bytes: [u8; 32] = URL_SAFE_NO_PAD
        .decode(PHONE_NOISE_PUB)
        .unwrap()
        .try_into()
        .unwrap();
    let sign_pub_bytes: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();

    let pen = MockPen::new(|req| match req["op"].as_str().unwrap_or("") {
        "account.qr.inspect" => Ok(json!({
            "requestId": "req_0123456789abcdef01",
            "meshId": "mesh_golden_1",
            "accountId": "acct_golden_1",
            "approverNodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            "deviceName": "New MacBook",
            "os": "macOS 15",
            "observedIp": "203.0.113.42",
            "region": "Seoul, KR",
            "email": "owner@trygoat.ai",
            "hostFingerprint": "8D65 E213 933E 02A1",
            "devicePubKeyHash": "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI",
            "verifyCode": "999999"
        })),
        "account.qr.approve" => Ok(json!({ "state": "approved" })),
        "revoke" => Ok(json!({ "results": [] })),
        other => Err(PenAccountError::Refused(format!("unexpected {other}"))),
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let phone_app = phone_account_router_with_client(
        pen.clone(),
        Some(dir.path().to_path_buf()),
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        None,
    )
    .layer(axum::Extension(verified_owner()));
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, phone_app).await;
    });
    let http = reqwest::Client::new();

    // 1. Inspect projects safe metadata and NEVER leaks verifyCode even if Pen returned it.
    let inspect_resp = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/qr/mesh-join/inspect"
        ))
        .json(&json!({
            "requestId": "req_0123456789abcdef01",
            "challenge": "abcdefghijklmnopqrstuv",
            "devicePubKeyHash": "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI",
            "targetMeshId": "mesh_golden_1",
            "accountId": "acct_golden_1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(inspect_resp.status(), reqwest::StatusCode::OK);
    let inspect_text = inspect_resp.text().await.unwrap();
    assert!(
        !inspect_text.contains("999999"),
        "inspect must never leak verifyCode"
    );
    assert!(!inspect_text.contains("verifyCode"));

    // 2. Approve BEFORE pinning sign_pub is refused with 403 approval_sign_key_required.
    let sig_b64 = URL_SAFE_NO_PAD.encode([0x11u8; 64]);
    let deny_approve = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/qr/mesh-join/approve"
        ))
        .json(&json!({
            "requestId": "req_0123456789abcdef01",
            "challenge": "abcdefghijklmnopqrstuv",
            "verifyCode": "482913",
            "devicePubKeyHash": "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI",
            "signature": sig_b64,
            "approvedAtMs": 1_765_497_642_123u64
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(deny_approve.status(), reqwest::StatusCode::FORBIDDEN);
    let deny_body: Value = deny_approve.json().await.unwrap();
    assert_eq!(deny_body["error"], "approval_sign_key_required");

    // 3. Phone requests sign-key bind with valid PhoneBindSessionV1 proof -> 202 pending_owner_confirmation (NOT bound yet!).
    let bind_msg = phone_bind_session_v1(
        "mesh_golden_1",
        PHONE_ID,
        0,
        &noise_pub_bytes,
        &sign_pub_bytes,
    );
    let bind_sig = URL_SAFE_NO_PAD.encode(kp.sign(&bind_msg).as_ref());
    let bind_resp = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/phone/bind-sign-key"
        ))
        .json(&json!({
            "meshId": "mesh_golden_1",
            "pairingGen": 0,
            "signPub": sign_pub_b64,
            "proof": bind_sig
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bind_resp.status(), reqwest::StatusCode::ACCEPTED);

    // 4. Phone CANNOT self-approve its own bind (LocalUiOnly routes do not exist on phone router -> 404).
    let self_approve = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/phone/bind-sign-key/approve"
        ))
        .json(&json!({ "bindId": "any" }))
        .send()
        .await
        .unwrap();
    assert_eq!(self_approve.status(), reqwest::StatusCode::NOT_FOUND);

    // 5. Device revoke forwards Pen `revoke` op for mesh member.
    let revoke_resp = http
        .post(format!(
            "http://127.0.0.1:{port}/api/account/devices/revoke"
        ))
        .json(&json!({ "nodeId": "node_victim_0001", "compromised": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), reqwest::StatusCode::OK);
    let calls = pen.calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|c| c["op"] == "revoke" && c["subject"] == "node_victim_0001")
    );
    srv.abort();
}

#[tokio::test]
async fn web_sessions_decodes_pen_numeric_timestamps_and_replays_pending_revokes_after_outage() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = shared_temp_web_sessions_for_data_dir(dir.path());
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let exp_ms = now_ms + 7_200_000;

    // 1. Pen-only session using exact Go `daemon.TempWebSession` integer timestamp fields
    // (`issuedAtMs`, `expiresAtMs`, `lastActiveAtMs` — no string `createdAt`/`expiresAt`).
    let pen_up = MockPen::new(move |req| match req["op"].as_str().unwrap_or("") {
        "temp_web.list" => Ok(json!({
            "sessions": [{
                "sessionId": "tws_pen_only_000001",
                "grantId": "grt_0123456789abcdef01",
                "accountId": "acct_1",
                "meshId": "mesh_1",
                "origin": "https://app.trygoat.ai",
                "webNoisePub": PHONE_NOISE_PUB,
                "approverPhoneId": PHONE_ID,
                "browserLabel": "Chrome · Linux",
                "ipRegion": "Tokyo, JP",
                "issuedAtMs": now_ms - 5_000,
                "expiresAtMs": exp_ms,
                "idleTimeoutMs": 1_800_000,
                "lastActiveAtMs": now_ms - 1_000
            }]
        })),
        "temp_web.revoke" => Ok(json!({ "ok": true, "revoked": 1, "closed": 1 })),
        other => Err(PenAccountError::Refused(format!("unexpected {other}"))),
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router_with_client_and_host(
        pen_up.clone(),
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "ui-tok".into(),
        HttpGuard::for_server(port),
    );
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let http = reqwest::Client::new();

    let list_body: Value = http
        .get(format!("http://127.0.0.1:{port}/api/account/web-sessions"))
        .bearer_auth("ui-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let arr = list_body["sessions"].as_array().unwrap();
    assert_eq!(arr.len(), 1, "Pen-only Go session must not be dropped");
    assert_eq!(arr[0]["sessionId"], "tws_pen_only_000001");
    assert!(arr[0]["createdAt"].as_str().unwrap().ends_with('Z'));
    assert!(arr[0]["expiresAt"].as_str().unwrap().ends_with('Z'));
    assert!(arr[0]["lastActiveAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(arr[0]["connected"], false);
    srv.abort();

    // 2. Active host session revoked during Pen outage -> stays visible in `sessions` and
    // `pendingRevocations`, persists to disk, and replays automatically once Pen recovers.
    let _guard = sessions
        .connect(TempWebAdmission {
            session_id: "tws_outage_replay_01".into(),
            noise_pub: PHONE_NOISE_PUB.into(),
            origin: "https://app.trygoat.ai".into(),
            browser_label: Some("Firefox · macOS".into()),
            ip_region: Some("Seoul, KR".into()),
            approver_phone_id: PHONE_ID.into(),
            expires_at_ms: exp_ms,
            idle_timeout_ms: 1_800_000,
        })
        .unwrap();

    let pen_down = MockPen::new(|_| Err(PenAccountError::Unavailable("pen down".into())));
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let app2 = router_with_client_and_host(
        pen_down,
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "ui-tok".into(),
        HttpGuard::for_server(port2),
    );
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, app2).await;
    });

    let rev_body: Value = http
        .post(format!(
            "http://127.0.0.1:{port2}/api/account/web-sessions/revoke"
        ))
        .bearer_auth("ui-tok")
        .json(&json!({ "sessionId": "tws_outage_replay_01" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rev_body["status"], "pending_revoke");
    assert_eq!(rev_body["penAcknowledged"], false);

    // While Pen is still down, listing exposes the pending row and pendingRevocations.
    let during_outage: Value = http
        .get(format!("http://127.0.0.1:{port2}/api/account/web-sessions"))
        .bearer_auth("ui-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        during_outage["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["sessionId"] == "tws_outage_replay_01"),
        "pending_revoke session must remain visible while Pen has not acknowledged"
    );
    assert!(
        during_outage["pendingRevocations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == "tws_outage_replay_01")
    );
    srv2.abort();

    // Verify durable queue survived on disk across simulated restart.
    let reloaded = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(dir.path());
    assert!(
        reloaded
            .pending_pen_revocations()
            .session_ids
            .contains(&"tws_outage_replay_01".to_owned())
    );

    // 3. Pen recovers -> next list replays `temp_web.revoke` to Pen and clears pending queue.
    let pen_recovered = MockPen::new(|req| match req["op"].as_str().unwrap_or("") {
        "temp_web.revoke" => Ok(json!({ "ok": true, "revoked": 1, "closed": 0 })),
        "temp_web.list" => Ok(json!({ "sessions": [] })),
        other => Err(PenAccountError::Refused(format!("unexpected {other}"))),
    });
    let listener3 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port3 = listener3.local_addr().unwrap().port();
    let app3 = router_with_client_and_host(
        pen_recovered.clone(),
        Some(dir.path().to_path_buf()),
        None,
        AccountHttpEnv::for_test(false, false, "https://auth.trygoat.ai"),
        "ui-tok".into(),
        HttpGuard::for_server(port3),
    );
    let srv3 = tokio::spawn(async move {
        let _ = axum::serve(listener3, app3).await;
    });

    let after_recovery: Value = http
        .get(format!("http://127.0.0.1:{port3}/api/account/web-sessions"))
        .bearer_auth("ui-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_recovery["sessions"].as_array().unwrap().len(), 0);
    assert_eq!(
        after_recovery["pendingRevocations"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let calls = pen_recovered.calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|c| c["op"] == "temp_web.revoke" && c["sessionId"] == "tws_outage_replay_01"),
        "host must replay queued revoke to Pen once reachable"
    );
    srv3.abort();
}

#[tokio::test]
async fn background_replay_loop_delivers_pending_revokes_without_http_requests() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let reg = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(dir.path());
    let (_, saved) = reg.revoke_all();
    assert!(saved);
    drop(reg);

    // Simulate host restart with durable pending `revoke_all` still on disk.
    let reloaded = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(dir.path());
    assert!(reloaded.pending_pen_revocations().revoke_all);

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_cl = Arc::clone(&attempts);
    let pen_flaky = MockPen::new(move |req| {
        assert_eq!(req["op"], "temp_web.revoke");
        assert_eq!(req["all"], true);
        let n = attempts_cl.fetch_add(1, Ordering::SeqCst) + 1;
        if n < 3 {
            Err(PenAccountError::Unavailable(format!(
                "transient outage #{n}"
            )))
        } else {
            Ok(json!({ "ok": true, "revoked": 0, "closed": 0 }))
        }
    });

    // Spawn autonomous background loop and verify delivery WITHOUT any HTTP call.
    let handle = super::spawn_temp_web_revocation_replay_loop(
        pen_flaky.clone(),
        reloaded.clone(),
        Duration::from_millis(15),
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if !reloaded.pending_pen_revocations().revoke_all {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "background replay loop did not clear pending revoke_all after Pen recovery"
        );
        // discipline-allow: test-fixed-sleep bounded poll waiting for in-process mock replay loop (no child process)
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    assert!(attempts.load(Ordering::SeqCst) >= 3);
    // Persisted queue must also be cleared on disk after recovery.
    let after = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::load(dir.path());
    assert!(!after.pending_pen_revocations().revoke_all);
    handle.abort();
}
