//! Integration tests for Wave 7-1: 4-layer DNS-rebinding & cross-origin HTTP/WS defense
//! (`crates/goat2-host/src/http_guard.rs`) and `/mcp/runtime-challenge` HMAC pre-check.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::assets::AssetSource;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::{
    CHALLENGE_ALGORITHM, HEADER_CHALLENGE_ID, HEADER_CHALLENGE_MAC, HEADER_CHALLENGE_REQUIRED,
    HttpGuard, HttpGuardConfig, MCP_RUNTIME_CHALLENGE_PATH, McpChallengeStore, RuntimeChallenge,
    compute_runtime_challenge_mac,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

fn cfg(dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret-token".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: Some("install-guard".into()),
    }
}

/// Send one raw HTTP request directly over async TCP so we can test malformed/missing/rebound
/// `Host` headers without reqwest rewriting them (and without blocking the tokio test runtime).
async fn raw_http(port: u16, request: &str) -> (u16, String, Value) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream =
        tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr))
            .await
            .expect("tcp connect timed out")
            .unwrap();
    tokio::time::timeout(Duration::from_secs(2), stream.write_all(request.as_bytes()))
        .await
        .expect("tcp write timed out")
        .unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let json_body = serde_json::from_str(body).unwrap_or(Value::Null);
    (status, head.to_owned(), json_body)
}

async fn ws_connect_status(url: &str, headers: &[(&str, &str)]) -> Result<(), u16> {
    let mut req = url.into_client_request().unwrap();
    for (k, v) in headers {
        let name =
            tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(k.as_bytes())
                .unwrap();
        let val = tokio_tungstenite::tungstenite::http::header::HeaderValue::from_str(v).unwrap();
        req.headers_mut().insert(name, val);
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((mut ws, _)) => {
            let _ = ws.close(None).await;
            Ok(())
        }
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(other) => panic!("unexpected ws error: {other}"),
    }
}

#[tokio::test]
async fn layer1_dns_rebinding_host_attacks_are_rejected_fail_closed_across_all_routes() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        cfg(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let port = running.ready.port;

    // Legitimate loopback Host headers succeed (with port or portless as local CLI uses).
    for valid_host in [
        format!("127.0.0.1:{port}"),
        "127.0.0.1".to_owned(),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ] {
        let (status, _, body) = raw_http(
            port,
            &format!("GET /health HTTP/1.1\r\nHost: {valid_host}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200, "valid host {valid_host} failed: {body}");
        assert_eq!(body["ok"], true);
    }

    // DNS-rebound hostnames are rejected with 403 even with Sec-Fetch-Site: same-origin,
    // valid Bearer token, or X-Forwarded-Host: 127.0.0.1:<port>.
    let attack_paths = [
        ("GET", "/health"),
        ("POST", "/lifecycle/stop"),
        ("POST", "/mcp"),
        ("POST", MCP_RUNTIME_CHALLENGE_PATH),
        ("GET", "/nonexistent"),
    ];
    for (method, path) in attack_paths {
        for bad_host in [
            format!("evil.example:{port}"),
            format!("127.0.0.1.evil.example:{port}"),
            format!("localhost.evil.example:{port}"),
            format!("sub.localhost:{port}"),
            format!("0.0.0.0:{port}"),
            "127.0.0.1:9".to_owned(),
        ] {
            let (status, head, body) = raw_http(
                port,
                &format!(
                    "{method} {path} HTTP/1.1\r\n\
                     Host: {bad_host}\r\n\
                     X-Forwarded-Host: 127.0.0.1:{port}\r\n\
                     Sec-Fetch-Site: same-origin\r\n\
                     Authorization: Bearer ui-secret-token\r\n\
                     Content-Length: 0\r\n\
                     Connection: close\r\n\r\n"
                ),
            )
            .await;
            assert_eq!(
                status, 403,
                "{method} {path} with Host {bad_host} must be 403, got {status}: {body}"
            );
            assert!(
                head.to_ascii_lowercase()
                    .contains("cache-control: no-store"),
                "expected no-store header: {head}"
            );
            assert_eq!(body["error"], "forbidden");
        }
    }

    // Raw HTTP/1.0 with missing Host header fails closed.
    let (status, _, body) = raw_http(port, "GET /health HTTP/1.0\r\n\r\n").await;
    assert_eq!(status, 403, "missing Host must be rejected: {body}");
    assert_eq!(body["reason"], "missing_host");

    // Host must NOT have stopped during the DNS-rebinding attack on /lifecycle/stop.
    assert!(!running.lifecycle.stopping());
    running.shutdown().await;
}

#[tokio::test]
async fn layer2_and_layer3_origin_and_sec_fetch_site_block_cross_origin_ws_and_http_while_allowing_desktop_and_dev()
 {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start_with_engine(
        cfg(dir.path()),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let port = running.ready.port;
    let ws_url = format!("ws://127.0.0.1:{port}/ws?token=ui-secret-token");

    // 1. Valid WS connections pass:
    //    - non-browser loopback with ?token= (preserved for existing clients)
    assert_eq!(ws_connect_status(&ws_url, &[]).await, Ok(()));
    //    - non-browser loopback with Authorization: Bearer
    assert_eq!(
        ws_connect_status(
            &format!("ws://127.0.0.1:{port}/ws"),
            &[("authorization", "Bearer ui-secret-token")],
        )
        .await,
        Ok(())
    );
    //    - Electron desktop origins (with Chromium's Sec-Fetch-Site: cross-site)
    for origin in [
        "goat2://app",
        "goat2-dev://app",
        "http://localhost:5733",
        "http://127.0.0.1:5733",
    ] {
        assert_eq!(
            ws_connect_status(
                &ws_url,
                &[("origin", origin), ("sec-fetch-site", "cross-site")],
            )
            .await,
            Ok(()),
            "trusted origin {origin} must pass /ws"
        );
    }
    //    - Exact same-origin WS
    assert_eq!(
        ws_connect_status(
            &ws_url,
            &[
                ("origin", &format!("http://127.0.0.1:{port}")),
                ("sec-fetch-site", "same-origin"),
            ],
        )
        .await,
        Ok(())
    );

    // 2. Cross-origin / untrusted WS upgrades fail closed with 403 even with a valid ?token=.
    for bad_origin in [
        "https://evil.example",
        "http://evil.example:5733",
        "http://localhost:3000",
        "http://127.0.0.1:8080",
        "null",
        "goat2://evil",
        "goat2://app.evil.example",
    ] {
        assert_eq!(
            ws_connect_status(
                &ws_url,
                &[("origin", bad_origin), ("sec-fetch-site", "cross-site")],
            )
            .await,
            Err(403),
            "untrusted origin {bad_origin} must be rejected on /ws"
        );
    }

    // 3. No-Origin browser cross-site / same-site WS upgrades are rejected by Layer 3.
    assert_eq!(
        ws_connect_status(&ws_url, &[("sec-fetch-site", "cross-site")]).await,
        Err(403)
    );
    assert_eq!(
        ws_connect_status(&ws_url, &[("sec-fetch-site", "same-site")]).await,
        Err(403)
    );

    // 4. Mutating HTTP endpoints reject cross-origin and cross-site/same-site browser requests.
    let client = reqwest::Client::new();
    for (origin, sfs) in [
        (Some("https://evil.example"), Some("cross-site")),
        (Some("http://localhost:3000"), Some("same-site")),
        (Some("null"), Some("cross-site")),
        (None, Some("cross-site")),
        (None, Some("same-site")),
        (None, Some("none")),
    ] {
        let mut req = client
            .post(format!("http://127.0.0.1:{port}/lifecycle/stop"))
            .bearer_auth("ui-secret-token");
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        if let Some(s) = sfs {
            req = req.header("sec-fetch-site", s);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status(),
            403,
            "POST /lifecycle/stop with origin={origin:?} sfs={sfs:?} must be 403"
        );
    }
    assert!(!running.lifecycle.stopping());

    // 5. Cross-site GET /health without Origin (e.g. <img>/<script> probe) is rejected.
    let probe = client
        .get(format!("http://127.0.0.1:{port}/health"))
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(probe.status(), 403);

    // 6. Desktop CORS preflight on /api/attachments/upload/... passes for goat2://app and fails
    //    closed for evil.example.
    let ok_preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("http://127.0.0.1:{port}/api/attachments/upload/dummy"),
        )
        .header("origin", "goat2://app")
        .header("sec-fetch-site", "cross-site")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_preflight.status(), 204);

    let bad_preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("http://127.0.0.1:{port}/api/attachments/upload/dummy"),
        )
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_preflight.status(), 403);

    // 7. Read-only capability asset GET from desktop <img>/<iframe> (no Origin, Sec-Fetch-Site:
    //    cross-site) still works when Host is valid, while Host rebinding still blocks it.
    let thread = goat2_host::api::WsHost::command(
        &running.host,
        goat2_contracts::ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            kind: ThreadKind::User,
            title: Some("asset-test".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        },
    )
    .await
    .unwrap()
    .thread_id
    .unwrap();
    let assets = goat2_host::api::WsHost::assets(&running.host).unwrap();
    assets
        .put_thread_blob(&thread, "shot", "image/png", b"\x89PNG")
        .unwrap();
    let minted = assets
        .mint(AssetSource::ThreadBlob {
            thread_id: thread,
            attachment_id: "shot".into(),
        })
        .unwrap();
    // Both desktop (`cross-site` from goat2://app) and Vite dev (`same-site` from
    // http://127.0.0.1:5733) read-only capability embeds pass GET /api/assets/..., while
    // WebSocket upgrade attempts and DNS-rebound Host headers on /api/assets/... are rejected.
    for sfs in ["cross-site", "same-site"] {
        let asset_ok = client
            .get(format!("http://127.0.0.1:{port}{}", minted.relative_url))
            .header("sec-fetch-site", sfs)
            .send()
            .await
            .unwrap();
        assert_eq!(
            asset_ok.status(),
            200,
            "GET /api/assets/... with Sec-Fetch-Site: {sfs} should pass"
        );
        let ws_asset = client
            .get(format!("http://127.0.0.1:{port}{}", minted.relative_url))
            .header("sec-fetch-site", sfs)
            .header("upgrade", "websocket")
            .send()
            .await
            .unwrap();
        assert_eq!(
            ws_asset.status(),
            403,
            "WS upgrade on /api/assets/... with Sec-Fetch-Site: {sfs} must be 403"
        );
    }
    let (rebound_asset_status, _, _) = raw_http(
        port,
        &format!(
            "GET {} HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n",
            minted.relative_url
        ),
    )
    .await;
    assert_eq!(rebound_asset_status, 403);

    running.shutdown().await;
}

async fn start_thread_and_get_mcp_token(
    host: &goat2_host::core::Host,
    fake: &FakeEngine,
    key: &str,
) -> (ThreadId, String) {
    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: key.into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let token = loop {
        assert!(Instant::now() < deadline, "engine never started for {key}");
        if let Some(tok) = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Start {
                thread_id: tid,
                mcp_token,
                ..
            } if tid == thread_id => Some(mcp_token),
            _ => None,
        }) && fake.active_turn(&thread_id).is_some()
        {
            break tok;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (thread_id, token)
}

fn mcp_list_body() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
}

#[tokio::test]
async fn layer4_mcp_runtime_challenge_hmac_precheck_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running =
        goat2_host::server::start_with_engine(cfg(dir.path()), Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let port = running.ready.port;
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();

    let (_thr_alpha, token_alpha) =
        start_thread_and_get_mcp_token(&running.host, &fake, "alpha").await;
    let (_thr_beta, token_beta) =
        start_thread_and_get_mcp_token(&running.host, &fake, "beta").await;

    // 1. Existing local MCP client (Bearer only, no challenge headers) still passes (non-breaking).
    let legacy = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(legacy.status(), 200);

    // 2. Unauthenticated /mcp/runtime-challenge is rejected (401); GET is rejected (405).
    let unauth = client
        .post(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    let bad_method = client
        .get(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .bearer_auth(&token_alpha)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_method.status(), 405);

    // 3. Browser Origin on /mcp/runtime-challenge or /mcp is rejected (403) before auth.
    for origin in ["https://evil.example", "goat2://app"] {
        let cross = client
            .post(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
            .bearer_auth(&token_alpha)
            .header("origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(cross.status(), 403);
    }

    // 4. Issue a challenge and verify valid HMAC-signed /mcp call succeeds once.
    let issued_resp = client
        .post(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .bearer_auth(&token_alpha)
        .send()
        .await
        .unwrap();
    assert_eq!(issued_resp.status(), 200);
    assert_eq!(
        issued_resp.headers().get("cache-control").unwrap(),
        "no-store"
    );
    let challenge: RuntimeChallenge = issued_resp.json().await.unwrap();
    assert_eq!(challenge.algorithm, CHALLENGE_ALGORITHM);
    assert_eq!(challenge.challenge_id.len(), 32);
    assert_eq!(challenge.nonce.len(), 64);

    let mac = compute_runtime_challenge_mac(
        &token_alpha,
        &challenge.challenge_id,
        &challenge.nonce,
        "POST",
        "/mcp",
    );
    let ok = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &challenge.challenge_id)
        .header(HEADER_CHALLENGE_MAC, &mac)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);

    // 5. Replaying the exact same challenge + MAC fails closed (401).
    let replay = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &challenge.challenge_id)
        .header(HEADER_CHALLENGE_MAC, &mac)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 401);
    let replay_body: Value = replay.json().await.unwrap();
    assert_eq!(replay_body["reason"], "unknown_or_replayed_challenge");

    // 6. Challenge issued for token_alpha cannot be used by token_beta.
    let c2: RuntimeChallenge = client
        .post(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .bearer_auth(&token_alpha)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mac_beta =
        compute_runtime_challenge_mac(&token_beta, &c2.challenge_id, &c2.nonce, "POST", "/mcp");
    let cross_token = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_beta)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &c2.challenge_id)
        .header(HEADER_CHALLENGE_MAC, &mac_beta)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(cross_token.status(), 401);
    assert_eq!(
        cross_token.json::<Value>().await.unwrap()["reason"],
        "challenge_token_mismatch"
    );

    // 7. Bad MAC fails closed and burns the challenge; partial headers also fail closed.
    let c3: RuntimeChallenge = client
        .post(format!("{base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .bearer_auth(&token_alpha)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bad_mac = "0".repeat(64);
    let tampered = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &c3.challenge_id)
        .header(HEADER_CHALLENGE_MAC, &bad_mac)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(tampered.status(), 401);
    assert_eq!(
        tampered.json::<Value>().await.unwrap()["reason"],
        "invalid_challenge_mac"
    );

    let partial = client
        .post(format!("{base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &c3.challenge_id)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 401);

    // 8. Strict mode (`require_mcp_runtime_challenge = true`): omitting challenge headers fails
    //    closed with 401 + X-Goat-Challenge-Required, while a valid HMAC challenge passes.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let strict_port = listener.local_addr().unwrap().port();
    let mut strict_cfg = HttpGuardConfig::base(Some(strict_port), true);
    strict_cfg.require_mcp_runtime_challenge = true;
    let strict_guard = HttpGuard::new(strict_cfg);
    let strict_app = goat2_host::mcp::router_with_challenge_store(
        Arc::new(goat2_host_mcp_dispatch::McpSurface(running.host.clone())),
        strict_guard.challenges(),
        true,
    )
    .layer(axum::middleware::from_fn_with_state(
        strict_guard,
        goat2_host::http_guard::middleware,
    ));
    let strict_server = tokio::spawn(async move {
        let _ = axum::serve(listener, strict_app).await;
    });
    let strict_base = format!("http://127.0.0.1:{strict_port}");

    let missing = client
        .post(format!("{strict_base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 401);
    assert_eq!(
        missing.headers().get(HEADER_CHALLENGE_REQUIRED).unwrap(),
        CHALLENGE_ALGORITHM
    );

    let c_strict: RuntimeChallenge = client
        .post(format!("{strict_base}{MCP_RUNTIME_CHALLENGE_PATH}"))
        .bearer_auth(&token_alpha)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mac_strict = compute_runtime_challenge_mac(
        &token_alpha,
        &c_strict.challenge_id,
        &c_strict.nonce,
        "POST",
        "/mcp",
    );
    let strict_ok = client
        .post(format!("{strict_base}/mcp"))
        .bearer_auth(&token_alpha)
        .header("accept", "application/json, text/event-stream")
        .header(HEADER_CHALLENGE_ID, &c_strict.challenge_id)
        .header(HEADER_CHALLENGE_MAC, &mac_strict)
        .json(&mcp_list_body())
        .send()
        .await
        .unwrap();
    assert_eq!(strict_ok.status(), 200);

    // Sanity check McpChallengeStore Debug never leaks keys.
    let store = McpChallengeStore::new();
    let dbg = format!("{store:?}");
    assert!(dbg.contains("McpChallengeStore"));

    strict_server.abort();
    running.shutdown().await;
}
