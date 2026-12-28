use super::test_support::{fake_cfg, private_tempdir};
use super::*;

fn assert_cors_origin_headers(resp: &reqwest::Response, expected_origin: &str, ctx: &str) {
    assert_eq!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(expected_origin),
        "{ctx}: expected Access-Control-Allow-Origin={expected_origin}"
    );
    assert_eq!(
        resp.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin"),
        "{ctx}: expected Vary: Origin"
    );
}

#[tokio::test]
async fn health_and_fleet_cors_preflight_and_response_headers() {
    let dir = private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let port = running.ready.port;
    let base = format!("http://127.0.0.1:{port}");
    let token = running.ui_token.clone();
    let client = reqwest::Client::new();
    let evil_origin = "https://evil.example";

    let mut allowed_origins = vec![
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        "goat2://app".to_owned(),
    ];
    if cfg!(debug_assertions) {
        allowed_origins.push("http://localhost:5733".to_owned());
    }

    // 1. OPTIONS preflight on /health, all /api/fleet/* routes and the help dialogs' routes.
    let routes = [
        ("/health", "GET, OPTIONS", "GET"),
        ("/api/fleet/drain-state", "GET, OPTIONS", "GET"),
        ("/api/fleet/cordon", "POST, OPTIONS", "POST"),
        ("/api/fleet/uncordon", "POST, OPTIONS", "POST"),
        ("/api/fleet/drain", "POST, OPTIONS", "POST"),
        ("/api/fleet/complete-drain", "POST, OPTIONS", "POST"),
        ("/api/fleet/hide", "POST, OPTIONS", "POST"),
        ("/api/fleet/unhide", "POST, OPTIONS", "POST"),
        ("/diagnostics/problem-report", "POST, OPTIONS", "POST"),
        ("/diagnostics/problem-report.zip", "POST, OPTIONS", "POST"),
        ("/help/docs", "GET, OPTIONS", "GET"),
    ];
    for (path, expected_methods, req_method) in routes {
        let url = format!("{base}{path}");
        for origin in &allowed_origins {
            let resp = client
                .request(reqwest::Method::OPTIONS, &url)
                .header("Origin", origin)
                .header("Sec-Fetch-Site", "cross-site")
                .header("Access-Control-Request-Method", req_method)
                .header(
                    "Access-Control-Request-Headers",
                    "authorization, content-type",
                )
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::NO_CONTENT,
                "OPTIONS {path} for allowed origin {origin} must return 204"
            );
            assert_cors_origin_headers(&resp, origin, &format!("OPTIONS {path}"));
            assert_eq!(
                resp.headers()
                    .get("access-control-allow-methods")
                    .and_then(|v| v.to_str().ok()),
                Some(expected_methods),
                "OPTIONS {path} allow-methods mismatch"
            );
            let allow_headers = resp
                .headers()
                .get("access-control-allow-headers")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_ascii_lowercase();
            assert!(
                allow_headers.contains("authorization") && allow_headers.contains("content-type"),
                "OPTIONS {path} allow-headers must include authorization and content-type: {allow_headers}"
            );
            assert_eq!(
                resp.headers()
                    .get("access-control-max-age")
                    .and_then(|v| v.to_str().ok()),
                Some("600"),
                "OPTIONS {path} max-age mismatch"
            );
        }

        let evil = client
            .request(reqwest::Method::OPTIONS, &url)
            .header("Origin", evil_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(
            evil.status(),
            reqwest::StatusCode::FORBIDDEN,
            "OPTIONS {path} with disallowed origin must return 403"
        );
        assert!(
            evil.headers().get("access-control-allow-origin").is_none(),
            "OPTIONS {path} with disallowed origin must omit Access-Control-Allow-Origin"
        );
    }

    let origin = &allowed_origins[0];

    // 2. GET /health: allowed origin -> 200 + CORS, disallowed origin -> 403 + no ACAO,
    //    no origin -> 200 + no ACAO.
    let health_ok = client
        .get(format!("{base}/health"))
        .header("Origin", origin)
        .send()
        .await
        .unwrap();
    assert_eq!(health_ok.status(), reqwest::StatusCode::OK);
    assert_cors_origin_headers(&health_ok, origin, "GET /health");

    let health_evil = client
        .get(format!("{base}/health"))
        .header("Origin", evil_origin)
        .send()
        .await
        .unwrap();
    assert_eq!(health_evil.status(), reqwest::StatusCode::FORBIDDEN);
    assert!(
        health_evil
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    let health_plain = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health_plain.status(), reqwest::StatusCode::OK);
    assert!(
        health_plain
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    // 3. GET /api/fleet/drain-state: both 200 and 401 carry CORS headers for allowed origins.
    let drain_state_ok = client
        .get(format!("{base}/api/fleet/drain-state"))
        .bearer_auth(&token)
        .header("Origin", origin)
        .send()
        .await
        .unwrap();
    assert_eq!(drain_state_ok.status(), reqwest::StatusCode::OK);
    assert_cors_origin_headers(&drain_state_ok, origin, "GET /api/fleet/drain-state 200");

    let drain_state_unauth = client
        .get(format!("{base}/api/fleet/drain-state"))
        .header("Origin", origin)
        .send()
        .await
        .unwrap();
    assert_eq!(
        drain_state_unauth.status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    assert_cors_origin_headers(
        &drain_state_unauth,
        origin,
        "GET /api/fleet/drain-state 401",
    );

    // 4. POST /api/fleet/*: 200, 409 (surface_to_http error), and 401 all carry CORS headers.
    let cordon_ok = client
        .post(format!("{base}/api/fleet/cordon"))
        .bearer_auth(&token)
        .header("Origin", origin)
        .json(&json!({ "nodeId": "node-cors-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(cordon_ok.status(), reqwest::StatusCode::OK);
    assert_cors_origin_headers(&cordon_ok, origin, "POST /api/fleet/cordon 200");

    let drain_ok = client
        .post(format!("{base}/api/fleet/drain"))
        .bearer_auth(&token)
        .header("Origin", origin)
        .json(&json!({ "nodeId": "node-cors-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(drain_ok.status(), reqwest::StatusCode::OK);
    assert_cors_origin_headers(&drain_ok, origin, "POST /api/fleet/drain 200");

    // Remote node with unknown active runs fails closed with 409 Conflict — must still carry CORS headers.
    let complete_conflict = client
        .post(format!("{base}/api/fleet/complete-drain"))
        .bearer_auth(&token)
        .header("Origin", origin)
        .json(&json!({ "nodeId": "node-cors-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(complete_conflict.status(), reqwest::StatusCode::CONFLICT);
    assert_cors_origin_headers(
        &complete_conflict,
        origin,
        "POST /api/fleet/complete-drain 409",
    );

    let uncordon_ok = client
        .post(format!("{base}/api/fleet/uncordon"))
        .bearer_auth(&token)
        .header("Origin", origin)
        .json(&json!({ "nodeId": "node-cors-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(uncordon_ok.status(), reqwest::StatusCode::OK);
    assert_cors_origin_headers(&uncordon_ok, origin, "POST /api/fleet/uncordon 200");

    // Also exercise 200 OK on complete-drain for the local machine (0 active runs).
    if let Some(local) = crate::api::WsHost::this_machine(&running.host) {
        let registry = crate::control::machine::drain_registry_for_host(&running.host);
        registry.begin_drain(&local.node_id, 1).unwrap();
        let complete_ok = client
            .post(format!("{base}/api/fleet/complete-drain"))
            .bearer_auth(&token)
            .header("Origin", origin)
            .json(&json!({ "nodeId": local.node_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(complete_ok.status(), reqwest::StatusCode::OK);
        assert_cors_origin_headers(&complete_ok, origin, "POST /api/fleet/complete-drain 200");
    }

    // Unauthenticated POST with valid JSON returns 401 + CORS headers.
    for path in [
        "/api/fleet/cordon",
        "/api/fleet/uncordon",
        "/api/fleet/drain",
        "/api/fleet/complete-drain",
    ] {
        let unauth = client
            .post(format!("{base}{path}"))
            .header("Origin", origin)
            .json(&json!({ "nodeId": "node-cors-1" }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_cors_origin_headers(&unauth, origin, &format!("POST {path} 401"));
    }

    // 5. Standalone fleet_control_router (without http_guard::middleware) still rejects
    //    disallowed Origin on OPTIONS with 403 and omits ACAO.
    let standalone_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let standalone_port = standalone_listener.local_addr().unwrap().port();
    let standalone_router = fleet_control_router(
        running.host.clone(),
        token.clone(),
        crate::http_guard::HttpGuard::for_server(standalone_port),
    );
    let standalone_task = tokio::spawn(async move {
        let _ = axum::serve(standalone_listener, standalone_router).await;
    });
    for path in ["/api/fleet/drain-state", "/api/fleet/cordon"] {
        let standalone_evil = client
            .request(
                reqwest::Method::OPTIONS,
                format!("http://127.0.0.1:{standalone_port}{path}"),
            )
            .header("Origin", evil_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(
            standalone_evil.status(),
            reqwest::StatusCode::FORBIDDEN,
            "standalone OPTIONS {path} with disallowed origin must return 403"
        );
        assert!(
            standalone_evil
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }
    standalone_task.abort();
    let _ = standalone_task.await;

    running.shutdown().await;
}

#[tokio::test]
async fn fleet_post_authenticates_before_parsing_json_body() {
    let dir = private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let port = running.ready.port;
    let base = format!("http://127.0.0.1:{port}");
    let token = running.ui_token.clone();
    let origin = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();

    for path in [
        "/api/fleet/cordon",
        "/api/fleet/uncordon",
        "/api/fleet/drain",
        "/api/fleet/complete-drain",
    ] {
        let url = format!("{base}{path}");

        // Unauthenticated + malformed JSON + wrong Content-Type -> 401 (never 400/415/422) + CORS.
        let unauth_malformed = client
            .post(&url)
            .header("Origin", &origin)
            .header("Content-Type", "text/plain")
            .body("{not valid json")
            .send()
            .await
            .unwrap();
        assert_eq!(
            unauth_malformed.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "unauthenticated POST {path} with malformed JSON + text/plain must return 401"
        );
        assert_cors_origin_headers(
            &unauth_malformed,
            &origin,
            &format!("unauth malformed POST {path}"),
        );

        // Wrong bearer token + empty body -> 401 + CORS.
        let wrong_token = client
            .post(&url)
            .bearer_auth("wrong-token")
            .header("Origin", &origin)
            .header("Content-Type", "application/json")
            .body("")
            .send()
            .await
            .unwrap();
        assert_eq!(
            wrong_token.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "wrong-token POST {path} with empty body must return 401"
        );
        assert_cors_origin_headers(&wrong_token, &origin, &format!("wrong-token POST {path}"));

        // Authenticated + malformed JSON -> 400 Bad Request + CORS + structured error JSON.
        let authed_malformed = client
            .post(&url)
            .bearer_auth(&token)
            .header("Origin", &origin)
            .header("Content-Type", "application/json")
            .body("{not valid json")
            .send()
            .await
            .unwrap();
        assert_eq!(
            authed_malformed.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "authenticated POST {path} with malformed JSON must return 400"
        );
        assert_cors_origin_headers(
            &authed_malformed,
            &origin,
            &format!("authed malformed POST {path}"),
        );
        let err_body: serde_json::Value = authed_malformed.json().await.unwrap();
        assert_eq!(err_body["status"], "error");
        assert_eq!(err_body["error"]["code"], "invalid_request");
    }

    running.shutdown().await;
}
