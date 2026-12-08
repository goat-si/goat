use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::routing::{get, post, put};
use serde_json::{Value, json};

use super::*;

#[tokio::test]
async fn proxy_enforces_routes_token_consistency_rewrites_rpc_and_preflight_and_blocks_admin() {
    const UPSTREAM_SECRET: &str = "real-daemon-secret-999";

    async fn mock_health() -> Json<Value> {
        Json(json!({ "ok": true, "service": "agent-device", "rpcProtocolVersion": 2 }))
    }

    async fn mock_rpc(
        State(secret): State<&'static str>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let bearer_ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == format!("Bearer {secret}"));
        let hdr_ok = headers
            .get("x-agent-device-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == secret);
        let body_ok = body["params"]["token"].as_str() == Some(secret);
        let passthrough = headers
            .get("x-agent-device-client")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if bearer_ok && hdr_ok && body_ok {
            (
                StatusCode::OK,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": { "ok": true, "client": passthrough, "data": { "artifacts": [{ "artifactId": "a1" }] } }
                })),
            )
        } else {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32001 } })),
            )
        }
    }

    async fn mock_preflight(
        State((secret, base)): State<(&'static str, String)>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        if headers
            .get("x-agent-device-token")
            .and_then(|v| v.to_str().ok())
            != Some(secret)
        {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false })));
        }
        if body.get("leakUnexpected").and_then(Value::as_bool) == Some(true) {
            return (
                StatusCode::OK,
                Json(json!({ "ok": true, "unexpected": secret })),
            );
        }
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "upload": {
                    "url": format!("{base}/upload/direct/up-42?part=1"),
                    "headers": {
                        "content-type": "application/octet-stream",
                        "authorization": format!("Bearer {secret}"),
                        "x-agent-device-token": secret,
                        "x-upstream-extra": "must-be-dropped"
                    }
                }
            })),
        )
    }

    async fn mock_direct_upload(
        State(secret): State<&'static str>,
        headers: HeaderMap,
    ) -> Response {
        if headers
            .get("x-agent-device-token")
            .and_then(|v| v.to_str().ok())
            != Some(secret)
            || headers.get("authorization").and_then(|v| v.to_str().ok())
                != Some(&format!("Bearer {secret}"))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut out = StatusCode::PERMANENT_REDIRECT.into_response();
        out.headers_mut()
            .insert("range", HeaderValue::from_static("bytes=0-9"));
        out.headers_mut()
            .insert("x-upload-offset", HeaderValue::from_static("10"));
        out
    }

    async fn mock_artifact(
        State(secret): State<&'static str>,
        headers: HeaderMap,
    ) -> (StatusCode, &'static str) {
        if headers
            .get("x-agent-device-token")
            .and_then(|v| v.to_str().ok())
            != Some(secret)
        {
            return (StatusCode::UNAUTHORIZED, "denied");
        }
        (StatusCode::OK, "artifact-bytes")
    }

    async fn mock_admin() -> StatusCode {
        StatusCode::OK
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_base = format!("http://{upstream_addr}");
    let app = Router::new()
        .route("/health", get(mock_health))
        .route("/rpc", post(mock_rpc).with_state(UPSTREAM_SECRET))
        .route(
            "/upload/preflight",
            post(mock_preflight).with_state((UPSTREAM_SECRET, upstream_base.clone())),
        )
        .route(
            "/upload/direct/up-42",
            put(mock_direct_upload).with_state(UPSTREAM_SECRET),
        )
        .route(
            "/artifacts/a1",
            get(mock_artifact).with_state(UPSTREAM_SECRET),
        )
        .route("/admin/human-control/holds", post(mock_admin));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let allowed = Arc::new(Mutex::new(HashSet::from([
        Some("proj-a".to_owned()),
        Some("proj-b".to_owned()),
    ])));
    let allowed_check = allowed.clone();
    let proxy = AgentDaemonProxy::new(move |pid| {
        allowed_check
            .lock()
            .unwrap()
            .contains(&pid.map(str::to_owned))
    });
    let proxy_base = proxy
        .ensure_started(upstream_base.clone(), UPSTREAM_SECRET.to_owned())
        .await
        .unwrap();

    let tok_a = proxy.issue_token(LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    let tok_a_again = proxy.issue_token(LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    let tok_b = proxy.issue_token(LOCAL_DEVICE_HOST_ID, Some("proj-b"));
    assert_eq!(tok_a, tok_a_again);
    assert_ne!(tok_a, tok_b);
    assert_ne!(tok_a, UPSTREAM_SECRET);
    const SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    proxy.grant_session(
        "s-a",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-a"),
        SIM,
        DevicePlatform::Ios,
    );
    proxy.grant_session(
        "s-b",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-b"),
        SIM,
        DevicePlatform::Ios,
    );

    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    // /health forwards cleanly.
    let health = http
        .get(format!("{proxy_base}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);

    // /rpc accepts token via params.token only, rewrites it to UPSTREAM_SECRET, forwards safe headers.
    let rpc_ok = http
        .post(format!("{proxy_base}/rpc"))
        .header("x-agent-device-client", "agent-device-cli")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "agent_device.command",
            "params": { "token": tok_a, "session": "s-a", "command": "snapshot" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rpc_ok.status(), StatusCode::OK);
    let rpc_body: Value = rpc_ok.json().await.unwrap();
    assert_eq!(rpc_body["result"]["client"], "agent-device-cli");

    // Methods whose device the daemon picks (leases, install from source) are refused for a valid token.
    for method in [
        "agent_device.lease.allocate",
        "agent_device.install_from_source",
    ] {
        let refused = http
            .post(format!("{proxy_base}/rpc"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": method,
                "params": { "token": tok_a, "session": "s-a", "platform": "ios" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{method}");
    }

    // Mismatched header vs body token is rejected.
    let rpc_mismatch = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_a}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "agent_device.command",
            "params": { "token": tok_b }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rpc_mismatch.status(), StatusCode::UNAUTHORIZED);

    // /upload/preflight rewrites nested upload.url and replaces upload.headers with project-scoped
    // credentials (never leaking UPSTREAM_SECRET or upstream host), and direct upload preserves
    // resumable response headers (Range, X-Upload-Offset).
    let preflight = http
        .post(format!("{proxy_base}/upload/preflight"))
        .header("authorization", format!("Bearer {tok_a}"))
        .json(&json!({ "filename": "app.zip" }))
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::OK);
    let preflight_raw = preflight.text().await.unwrap();
    assert!(
        !preflight_raw.contains(UPSTREAM_SECRET),
        "preflight response must never expose upstream daemon token"
    );
    assert!(
        !preflight_raw.contains(&upstream_base),
        "preflight response must never expose upstream daemon URL"
    );
    let preflight_json: Value = serde_json::from_str(&preflight_raw).unwrap();
    let upload_url = preflight_json["upload"]["url"].as_str().unwrap().to_owned();
    assert_eq!(
        upload_url,
        format!("{proxy_base}/upload/direct/up-42?part=1")
    );
    assert_eq!(
        preflight_json["upload"]["headers"]["content-type"].as_str(),
        Some("application/octet-stream")
    );
    assert_eq!(
        preflight_json["upload"]["headers"]["authorization"].as_str(),
        Some(format!("Bearer {tok_a}").as_str())
    );
    assert_eq!(
        preflight_json["upload"]["headers"]["x-agent-device-token"].as_str(),
        Some(tok_a.as_str())
    );
    assert!(preflight_json["upload"]["headers"]["x-upstream-extra"].is_null());

    // Direct upload using the returned preflight url + headers reaches upstream and preserves
    // resumable upload headers (Range, X-Upload-Offset).
    let direct_ok = http
        .put(&upload_url)
        .header(
            "authorization",
            preflight_json["upload"]["headers"]["authorization"]
                .as_str()
                .unwrap(),
        )
        .header(
            "x-agent-device-token",
            preflight_json["upload"]["headers"]["x-agent-device-token"]
                .as_str()
                .unwrap(),
        )
        .header("content-type", "application/octet-stream")
        .header("content-range", "bytes 0-9/20")
        .body("0123456789")
        .send()
        .await
        .unwrap();
    assert_eq!(direct_ok.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        direct_ok
            .headers()
            .get("range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes=0-9")
    );
    assert_eq!(
        direct_ok
            .headers()
            .get("x-upload-offset")
            .and_then(|v| v.to_str().ok()),
        Some("10")
    );

    // Fail-closed guard: if upstream ever leaks UPSTREAM_SECRET in another field, proxy rejects 502.
    let leak_guard = http
        .post(format!("{proxy_base}/upload/preflight"))
        .header("authorization", format!("Bearer {tok_a}"))
        .json(&json!({ "leakUnexpected": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(leak_guard.status(), StatusCode::BAD_GATEWAY);
    assert!(!leak_guard.text().await.unwrap().contains(UPSTREAM_SECRET));

    // /artifacts/a1 enforces auth and forwards bytes of an artifact proj-a's RPC returned.
    let art_unauth = http
        .get(format!("{proxy_base}/artifacts/a1"))
        .send()
        .await
        .unwrap();
    assert_eq!(art_unauth.status(), StatusCode::UNAUTHORIZED);
    let art_ok = http
        .get(format!("{proxy_base}/artifacts/a1"))
        .header("x-agent-device-token", &tok_a)
        .send()
        .await
        .unwrap();
    assert_eq!(art_ok.status(), StatusCode::OK);
    assert_eq!(art_ok.text().await.unwrap(), "artifact-bytes");

    // /admin/* and path traversal are blocked with 404.
    let admin = http
        .post(format!("{proxy_base}/admin/human-control/holds"))
        .header("authorization", format!("Bearer {tok_a}"))
        .send()
        .await
        .unwrap();
    assert_eq!(admin.status(), StatusCode::NOT_FOUND);
    let traversal = http
        .get(format!("{proxy_base}/artifacts/%2e%2e/secret"))
        .header("authorization", format!("Bearer {tok_a}"))
        .send()
        .await
        .unwrap();
    assert_eq!(traversal.status(), StatusCode::NOT_FOUND);

    // Live auth_check denial immediately blocks proj-a even before reconcile_tokens runs.
    allowed.lock().unwrap().remove(&Some("proj-a".to_owned()));
    let revoked_rpc = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_a}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "agent_device.command",
            "params": { "token": tok_a }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_rpc.status(), StatusCode::UNAUTHORIZED);
    let revoked_upload = http
        .put(&upload_url)
        .header("authorization", format!("Bearer {tok_a}"))
        .header("x-agent-device-token", &tok_a)
        .body("denied")
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_upload.status(), StatusCode::UNAUTHORIZED);

    // Reconcile evicts tok_a permanently so re-enabling proj-a does not revive the old token.
    proxy.reconcile_tokens(|pid| pid == Some("proj-b"));
    allowed.lock().unwrap().insert(Some("proj-a".to_owned()));
    let old_tok_after_reenable = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_a}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "agent_device.command",
            "params": { "token": tok_a }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(old_tok_after_reenable.status(), StatusCode::UNAUTHORIZED);

    // proj-b stayed valid throughout.
    let still_ok = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_b}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "agent_device.command",
            "params": { "token": tok_b, "session": "s-b", "command": "snapshot" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(still_ok.status(), StatusCode::OK);

    // Pausing proj-b's device immediately rejects RPCs with device_paused while preserving its grant;
    // unpausing restores RPC forwarding cleanly.
    proxy.set_device_paused(LOCAL_DEVICE_HOST_ID, SIM, true);
    assert!(proxy.is_device_paused(LOCAL_DEVICE_HOST_ID, SIM));
    let paused_rpc = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_b}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "agent_device.command",
            "params": { "token": tok_b, "session": "s-b", "command": "snapshot" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(paused_rpc.status(), StatusCode::FORBIDDEN);
    assert!(paused_rpc.text().await.unwrap().contains("device_paused"));

    proxy.set_device_paused(LOCAL_DEVICE_HOST_ID, SIM, false);
    assert!(!proxy.is_device_paused(LOCAL_DEVICE_HOST_ID, SIM));
    let resumed_rpc = http
        .post(format!("{proxy_base}/rpc"))
        .header("authorization", format!("Bearer {tok_b}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "agent_device.command",
            "params": { "token": tok_b, "session": "s-b", "command": "snapshot" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resumed_rpc.status(), StatusCode::OK);

    // clear_all stops /health and rejects remaining tokens.
    proxy.clear_all();
    let health_down = http
        .get(format!("{proxy_base}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health_down.status(), StatusCode::SERVICE_UNAVAILABLE);

    proxy.shutdown().await;
    server.abort();
}

#[test]
fn artifact_grants_unwrap_ndjson_response_envelope_and_ignore_progress_or_echoed_ids() {
    let mut grants = ArtifactGrants::default();
    let scope_a = ProxyTokenScope {
        host_id: "local".to_owned(),
        project_id: Some("proj-a".to_owned()),
    };
    let scope_b = ProxyTokenScope {
        host_id: "local".to_owned(),
        project_id: Some("proj-b".to_owned()),
    };

    // Real agent-device@0.21.36 NDJSON lines: progress event followed by type:"response" envelope.
    let ndjson = format!(
        "{}\n{}\n",
        json!({
            "type": "progress",
            "event": { "phase": "capturing", "result": { "ok": true, "data": { "artifacts": [{ "artifactId": "spoof-progress" }] } } }
        }),
        json!({
            "type": "response",
            "response": {
                "jsonrpc": "2.0",
                "id": { "result": { "ok": true, "data": { "artifacts": [{ "artifactId": "spoof-id" }] } } },
                "result": {
                    "ok": true,
                    "data": {
                        "artifacts": [{ "artifactId": "art-shot-1", "field": "path", "fileName": "shot.png" }]
                    }
                }
            }
        }),
    );
    grants.record_lines(&scope_a, ndjson.as_bytes());

    assert!(grants.owned_by("art-shot-1", &scope_a));
    assert!(!grants.owned_by("art-shot-1", &scope_b));
    assert!(!grants.owned_by("spoof-progress", &scope_a));
    assert!(!grants.owned_by("spoof-id", &scope_a));

    // Direct `result.data.artifactId` shape is also granted, without stealing an existing owner.
    let direct = format!(
        "{}\n{}\n",
        json!({
            "jsonrpc": "2.0",
            "id": "2",
            "result": { "ok": true, "data": { "artifactId": "art-direct-2" } }
        }),
        json!({
            "type": "response",
            "response": {
                "jsonrpc": "2.0",
                "id": "3",
                "result": { "ok": true, "data": { "artifactId": "art-shot-1" } }
            }
        }),
    );
    grants.record_lines(&scope_b, direct.as_bytes());

    assert!(grants.owned_by("art-direct-2", &scope_b));
    assert!(grants.owned_by("art-shot-1", &scope_a));
    assert!(!grants.owned_by("art-shot-1", &scope_b));
}
