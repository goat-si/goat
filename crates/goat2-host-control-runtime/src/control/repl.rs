//! Authenticated local HTTP control route for `goat2 repl` (`POST /api/repl/run`).
//!
//! Routes CLI REPL invocations directly into the same sandboxed `ScreenSupervisor` (`goat_screen_run`)
//! engine used by agent turns — preserving QuickJS isolation, secret redaction, workspace upload
//! boundaries, and deterministic receipts without bypassing host permissions.

use std::time::Instant;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use goat2_contracts::ThreadId;
use goat2_host_kit::http_guard::HttpGuard;
use serde::Deserialize;
use serde_json::json;

use crate::api::WsHost;
use crate::control::fleet_http::cors_preflight_response;
use crate::control::redact_host_text;
use crate::core::Host;

mod response;
use response::{attach_no_store_headers, build_run_response, error_response};

/// Local control route path for REPL cell execution.
pub const REPL_RUN_PATH: &str = "/api/repl/run";
/// Maximum request body size (`64 KiB` source + JSON envelope).
const REPL_MAX_BODY_BYTES: usize = 128 * 1024;
/// Minimum allowed cell timeout (milliseconds).
pub const REPL_MIN_TIMEOUT_MS: u32 = 100;
/// Maximum allowed cell timeout (milliseconds).
pub const REPL_MAX_TIMEOUT_MS: u32 = 120_000;
/// Maximum length of a `sessionId` or `threadId` selector.
const MAX_IDENTIFIER_LEN: usize = 128;
/// Reserved lease-key prefix for ephemeral/named REPL sessions (never valid as a `threadId`).
const REPL_SESSION_PREFIX: &str = "repl-session:";
/// Hands-free delegation guidance returned when direct CLI REPL encounters a secret/auth wall.
pub const REPL_SECRET_DELEGATION_HINT: &str = "Direct CLI REPL runs without secret-vault access. Delegate sign-in, password autofill, or OTP/2FA to an authenticated GOAT 2 agent run first so it can authenticate autonomously via zero-exposure handle autofill; only surface a concrete blocker to the user if the authenticated agent hits an unrecoverable policy or hardware wall.";

#[derive(Clone)]
struct ReplControlState {
    host: Host,
    http_guard: HttpGuard,
}

/// RAII guard guaranteeing `Host::finish_cursor_run` runs when a REPL request completes, errors,
/// panics, or is cancelled mid-flight (HTTP client disconnect dropping the handler future).
struct ReplCursorRunGuard {
    host: Host,
    run_id: String,
}

impl Drop for ReplCursorRunGuard {
    fn drop(&mut self) {
        self.host.finish_cursor_run(&self.run_id);
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReplRunRequest {
    code: String,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u32>,
    #[serde(default)]
    reset: bool,
}

/// Validates a safe ASCII session/thread identifier (`[A-Za-z0-9._:-]{1,128}`, no `..`).
fn is_valid_identifier(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_IDENTIFIER_LEN
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn bearer_authorized(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|presented| goat2_host_kit::util::token_eq(presented, expected))
}

async fn preflight(State(state): State<ReplControlState>, headers: HeaderMap) -> Response {
    let mut response = cors_preflight_response(
        &state.http_guard,
        &headers,
        "POST, OPTIONS",
        "authorization, content-type",
    );
    if response.status() == StatusCode::NO_CONTENT {
        attach_no_store_headers(&mut response);
    }
    response
}

async fn post_run(
    State(state): State<ReplControlState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let started = Instant::now();
    let bad = |st, code, msg: String| error_response(&state, &headers, st, code, msg, None, 0);
    let expected = WsHost::ui_token(&state.host);
    if !bearer_authorized(&headers, &expected) {
        return bad(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or invalid host credential".into(),
        );
    }

    let bytes = match axum::body::to_bytes(body, REPL_MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return bad(
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
                "REPL request body exceeds maximum size (128 KiB)".into(),
            );
        }
    };

    let req: ReplRunRequest = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(err) => {
            return bad(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!(
                    "invalid JSON payload: {}",
                    redact_host_text(&state.host, &err.to_string())
                ),
            );
        }
    };

    if req.code.trim().is_empty() {
        return bad(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            "REPL code cannot be empty".into(),
        );
    }
    if req.code.len() > goat2_contracts::SCREEN_SOURCE_BYTES as usize {
        return bad(
            StatusCode::BAD_REQUEST,
            "source_limit_exceeded",
            "REPL source exceeds the 64 KiB limit".into(),
        );
    }

    if req.thread_id.is_some() && req.session_id.is_some() {
        return bad(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            "pass either threadId or sessionId, not both".into(),
        );
    }
    if let Some(tid) = req.thread_id.as_deref() {
        if !is_valid_identifier(tid) {
            return bad(
                StatusCode::BAD_REQUEST,
                "invalid_argument",
                "invalid threadId; expected ASCII letters, digits, '-', '_', '.', or ':'".into(),
            );
        }
        if tid.starts_with(REPL_SESSION_PREFIX) {
            return bad(
                StatusCode::BAD_REQUEST,
                "invalid_argument",
                "threadId cannot use the reserved 'repl-session:' prefix".into(),
            );
        }
    }
    if let Some(sid) = req.session_id.as_deref()
        && !is_valid_identifier(sid)
    {
        return bad(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            "invalid sessionId; expected ASCII letters, digits, '-', '_', '.', or ':'".into(),
        );
    }

    let timeout_ms = req
        .timeout_ms
        .unwrap_or(goat2_contracts::SCREEN_CELL_WALL_MS);
    if !(REPL_MIN_TIMEOUT_MS..=REPL_MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return bad(
            StatusCode::BAD_REQUEST,
            "invalid_argument",
            format!("timeoutMs must be between {REPL_MIN_TIMEOUT_MS} and {REPL_MAX_TIMEOUT_MS} ms"),
        );
    }

    let (session_id, lease_key, upload_card) = if let Some(tid) = req.thread_id {
        let Some(card) = state.host.store().card(&ThreadId::from(tid.as_str())) else {
            return bad(
                StatusCode::NOT_FOUND,
                "thread_not_found",
                "specified threadId does not exist".into(),
            );
        };
        if !goat2_host_core::bot::capabilities::is_local_owner_conversation(&state.host, &card.id) {
            return bad(
                StatusCode::FORBIDDEN,
                "unauthorized_thread",
                "REPL thread binding needs a top-level conversation of this machine's owner".into(),
            );
        }
        (tid.clone(), tid, Some(card))
    } else {
        let sid = req
            .session_id
            .unwrap_or_else(|| format!("repl-{}", uuid::Uuid::new_v4().simple()));
        let key = format!("{REPL_SESSION_PREFIX}{sid}");
        (sid, key, None)
    };

    if state.host.is_computer_use_emergency_stopped() {
        return error_response(
            &state,
            &headers,
            StatusCode::CONFLICT,
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
            Some(&session_id),
            started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        );
    }

    let ticket = match state.host.screen_state().supervisor().admit(&lease_key) {
        Ok(ticket) => ticket,
        Err(err) => {
            return error_response(
                &state,
                &headers,
                StatusCode::CONFLICT,
                "screen_pending_limit",
                redact_host_text(&state.host, &err.to_string()),
                Some(&session_id),
                started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            );
        }
    };
    if state.host.is_computer_use_emergency_stopped() {
        return error_response(
            &state,
            &headers,
            StatusCode::CONFLICT,
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
            Some(&session_id),
            started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        );
    }

    let opts = state.host.options();
    let home = crate::screen::upload_guard::resolve_host_home(opts.skills_home_dir.as_deref());
    let (cwd, scratch) = match upload_card.as_ref() {
        Some(card) => (
            crate::worktree::wiring::resolve_thread_cwd(card).await.ok(),
            crate::core::actor::resolve_thread_scratch_dir(
                card.workspace.as_ref(),
                "",
                home.as_deref(),
                &opts.data_dir,
            ),
        ),
        None => (None, None),
    };
    let upload_roots = crate::screen::upload_guard::resolve_for_thread(
        &lease_key,
        cwd.as_deref(),
        scratch.as_deref(),
        home.as_deref(),
        &opts.data_dir,
    );

    let landed_calls = ticket.landed_calls();
    let cell_actions = ticket.actions();
    let run_id = format!("repl-run-{}", uuid::Uuid::new_v4().simple());
    let cursor_run_guard = ReplCursorRunGuard {
        host: state.host.clone(),
        run_id: run_id.clone(),
    };
    let turn_id = format!("repl-turn-{}", uuid::Uuid::new_v4().simple());
    let cell_id = format!("cell-{}", uuid::Uuid::new_v4().simple());
    let limits = json!({ "cellWallMs": timeout_ms });
    let binding_hints = crate::screen::ScreenBindingHints::default();

    // Direct CLI REPL is strictly zero-vault: enforce `SecretVaultPolicy::Disabled` structurally
    // at the ScreenSupervisor / ScreenChild dispatch layer so secret-vault autofill APIs are
    // refused regardless of global `secret_requests` state or guest property obfuscation.
    let outcome = state
        .host
        .screen_state()
        .supervisor()
        .run_with_secret_policy(
            ticket,
            crate::screen::child::CellRequest {
                run_id: &run_id,
                turn_id: &turn_id,
                cell_id: &cell_id,
                code: &req.code,
                reset: req.reset,
                limits,
                wall_ms: u64::from(timeout_ms),
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: &binding_hints,
                upload_roots: &upload_roots,
                brain_deadline: None,
            },
            crate::screen::supervisor::SecretVaultPolicy::Disabled {
                next_step: REPL_SECRET_DELEGATION_HINT,
            },
        )
        .await;
    drop(cursor_run_guard);

    build_run_response(
        &state,
        &headers,
        session_id,
        cell_id,
        started,
        outcome,
        landed_calls,
        cell_actions,
    )
}

/// Mounts the authenticated local `POST /api/repl/run` endpoint.
pub fn router(host: Host, http_guard: HttpGuard) -> Router {
    Router::new()
        .route(REPL_RUN_PATH, post(post_run).options(preflight))
        .with_state(ReplControlState { host, http_guard })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadCreated,
        ThreadKind,
    };
    use goat2_host_kit::http_guard::HttpGuardConfig;
    use serde_json::Value;

    async fn spawn_test_server() -> (
        String,
        String,
        Host,
        tempfile::TempDir,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::Arc;
        let _helper = crate::screen::test_support::ensure_helper();
        let dir = tempfile::tempdir().unwrap();
        let token = "repl-test-token-1234567890".to_owned();
        let store: Arc<dyn crate::store::ThreadStore> =
            Arc::new(crate::store::LaneAStore::open(dir.path()).unwrap().0);
        let opts = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            token.clone(),
            dir.path().to_string_lossy().into_owned(),
        );
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        let stall = crate::stall::StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, fake, stall).unwrap();
        // Arm the global ScreenSupervisor with live SecretRequests (matching Host::start)
        // so tests prove per-run `SecretVaultPolicy::Disabled` overrides global vault state.
        if let Some(secrets) = host.secret_requests() {
            host.screen_state()
                .supervisor()
                .set_secret_requests(secrets.clone());
        }
        let guard = HttpGuard::new(HttpGuardConfig::for_server(None));
        let app = router(host.clone(), guard);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (
            format!("http://127.0.0.1:{}", addr.port()),
            token,
            host,
            dir,
            handle,
        )
    }

    fn seed_thread(host: &Host, id: &str, kind: ThreadKind, cwd: &str) {
        host.store()
            .create(
                &ThreadId::from(id),
                ThreadCreated {
                    kind,
                    title: format!("test-{id}"),
                    capability_ceiling: None,
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: ProviderInstanceId::new("codex"),
                        model_selection: ModelSelection {
                            instance_id: ProviderInstanceId::new("codex"),
                            model: "gpt-5".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::ApprovalRequired,
                        cwd: cwd.into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    struct ReplClient {
        url: String,
        token: String,
    }

    impl ReplClient {
        async fn run(&self, body: &Value) -> reqwest::Response {
            let request = http_client().post(&self.url).bearer_auth(&self.token);
            request.json(body).send().await.unwrap()
        }
    }

    #[tokio::test]
    async fn repl_route_rejects_missing_or_wrong_bearer_token() {
        let (base, _token, _host, _dir, handle) = spawn_test_server().await;
        let client = http_client();

        let unauth = client
            .post(format!("{base}{REPL_RUN_PATH}"))
            .json(&json!({"code": "return 1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong = client
            .post(format!("{base}{REPL_RUN_PATH}"))
            .header("authorization", "Bearer wrong-token")
            .json(&json!({"code": "return 1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_cors_preflight_enforces_exact_origin_allowlist() {
        let (base, _token, _host, _dir, handle) = spawn_test_server().await;
        let client = http_client();

        let rejected = client
            .request(reqwest::Method::OPTIONS, format!("{base}{REPL_RUN_PATH}"))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
        assert!(
            rejected
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );

        let allowed_origin = HttpGuardConfig::base(None, true)
            .allowed_origins
            .into_iter()
            .next()
            .expect("default allowed origin");
        let ok = client
            .request(reqwest::Method::OPTIONS, format!("{base}{REPL_RUN_PATH}"))
            .header("origin", &allowed_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::NO_CONTENT);
        for (name, expected) in [
            ("access-control-allow-origin", allowed_origin.as_str()),
            ("access-control-allow-methods", "POST, OPTIONS"),
            (
                "access-control-allow-headers",
                "authorization, content-type",
            ),
            ("access-control-max-age", "600"),
            ("vary", "Origin"),
            ("cache-control", "no-store"),
            ("pragma", "no-cache"),
            ("x-content-type-options", "nosniff"),
        ] {
            assert_eq!(ok.headers()[name], expected, "{name}");
        }
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_executes_sandboxed_cells_preserves_session_state_and_redacts_secrets() {
        let (base, token, _host, _dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token,
        };

        let res1 = client.run(&json!({
            // discipline-allow: test-fixed-sleep the sandbox sleep() helper is under test here
            "code": "screen.state.count = 41; await sleep(5); console.log('hi'); return screen.state.count;",
            "sessionId": "demo-sess",
        })).await;
        assert_eq!(res1.status(), StatusCode::OK);
        let body1: Value = res1.json().await.unwrap();
        assert_eq!(body1["ok"], true, "{body1}");
        assert_eq!(body1["sessionId"], "demo-sess");
        assert_eq!(body1["result"], 41);
        assert_eq!(body1["console"], json!(["hi"]));
        assert!(body1["error"].is_null());
        assert!(body1["screenRun"]["cellId"].is_string());

        // 2. Cell 2 reuses the same sessionId and reads persisted state, while redacting secret patterns.
        let fake_secret = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
        let res2 = client.run(&json!({
            "code": format!("screen.state.count += 1; return {{ count: screen.state.count, leaked: '{fake_secret}' }};"),
            "sessionId": "demo-sess",
        })).await;
        assert_eq!(res2.status(), StatusCode::OK);
        let text2 = res2.text().await.unwrap();
        assert!(
            !text2.contains(fake_secret),
            "secret pattern must be redacted from REPL output: {text2}"
        );
        let body2: Value = serde_json::from_str(&text2).unwrap();
        assert_eq!(body2["ok"], true);
        assert_eq!(body2["result"]["count"], 42);

        // 3. Thrown JS error returns ok: false and structured error.
        let res3 = client
            .run(&json!({
                "code": "throw new Error('boom')",
                "sessionId": "demo-sess",
            }))
            .await;
        assert_eq!(res3.status(), StatusCode::OK);
        let body3: Value = res3.json().await.unwrap();
        assert_eq!(body3["ok"], false, "{body3}");
        assert!(
            body3["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("boom")
        );

        // 4. Computed vault calls are refused at host dispatch even with `SecretRequests` armed.
        let res4 = client.run(&json!({
            "code": "const fnName = 'tab_fill_' + 'login'; await screen[fnName]({ secretRef: 'vault:demo' })",
            "sessionId": "demo-sess",
        })).await;
        assert_eq!(res4.status(), StatusCode::OK);
        let body4: Value = res4.json().await.unwrap();
        assert_eq!(body4["ok"], false, "{body4}");
        assert_eq!(body4["error"]["code"], "secret_vault_unavailable");
        assert_eq!(body4["error"]["effectStarted"], false);
        assert_eq!(body4["error"]["nothingSent"], true);
        assert!(
            body4["error"]["nextStep"]
                .as_str()
                .unwrap_or("")
                .contains("authenticated GOAT 2 agent run")
        );

        let res4b = client.run(&json!({
            "code": "const fnName = 'tab_fill_' + 'card'; try { await screen[fnName]({ secretRef: 'vault:card' }); return 'bypassed'; } catch (e) { return { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
            "sessionId": "demo-sess",
        })).await;
        assert_eq!(res4b.status(), StatusCode::OK);
        let body4b: Value = res4b.json().await.unwrap();
        assert_eq!(body4b["ok"], true, "{body4b}");
        assert_eq!(body4b["result"]["code"], "secret_vault_unavailable");
        assert_eq!(body4b["result"]["effectStarted"], false);
        assert_eq!(body4b["result"]["nothingSent"], true);
        assert!(
            body4b["result"]["nextStep"]
                .as_str()
                .unwrap_or("")
                .contains("authenticated GOAT 2 agent run")
        );

        // 5. Benign strings mentioning vault method names must NOT be false-blocked.
        let res5 = client
            .run(&json!({
                "code": "const doc = 'fillLogin fillCard tab_fill_secret'; return doc;",
                "sessionId": "demo-sess",
            }))
            .await;
        assert_eq!(res5.status(), StatusCode::OK);
        let body5: Value = res5.json().await.unwrap();
        assert_eq!(body5["ok"], true, "{body5}");
        assert_eq!(body5["result"], "fillLogin fillCard tab_fill_secret");
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_enforces_user_thread_authorization_and_namespace_isolation() {
        let (base, token, host, dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token,
        };
        let cwd = dir.path().to_string_lossy().into_owned();

        seed_thread(&host, "user-thread-1", ThreadKind::User, &cwd);
        seed_thread(&host, "bot-thread-1", ThreadKind::Bot, &cwd);
        seed_thread(&host, "worker-thread-1", ThreadKind::Worker, &cwd);

        // 1. Nonexistent threadId -> 404 thread_not_found.
        let missing = client
            .run(&json!({"code": "return 1", "threadId": "missing-thread"}))
            .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let missing_body: Value = missing.json().await.unwrap();
        assert_eq!(missing_body["error"]["code"], "thread_not_found");

        // 2. A worker, and a bot thread whose bot does not exist -> 403 unauthorized_thread.
        for forbidden_tid in ["bot-thread-1", "worker-thread-1"] {
            let res = client
                .run(&json!({"code": "return 1", "threadId": forbidden_tid}))
                .await;
            assert_eq!(res.status(), StatusCode::FORBIDDEN, "tid={forbidden_tid}");
            let body: Value = res.json().await.unwrap();
            assert_eq!(body["error"]["code"], "unauthorized_thread");
        }

        // 3. Reserved `repl-session:` prefix on threadId and equal threadId+sessionId -> 400.
        for bad_body in [
            json!({"code": "return 1", "threadId": "repl-session:hijack"}),
            json!({"code": "return 1", "threadId": "user-thread-1", "sessionId": "user-thread-1"}),
        ] {
            let res = client.run(&bad_body).await;
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "body={bad_body}");
            let body: Value = res.json().await.unwrap();
            assert_eq!(body["error"]["code"], "invalid_argument");
        }

        // 4. Existing User thread -> 200 ok: true.
        let allowed = client
            .run(&json!({"code": "return 7", "threadId": "user-thread-1"}))
            .await;
        assert_eq!(allowed.status(), StatusCode::OK);
        let allowed_body: Value = allowed.json().await.unwrap();
        assert_eq!(allowed_body["ok"], true, "{allowed_body}");
        assert_eq!(allowed_body["sessionId"], "user-thread-1");
        assert_eq!(allowed_body["result"], 7);
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_rejects_invalid_identifiers_and_redacts_error_responses() {
        let (base, token, _host, _dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token: token.clone(),
        };

        for body in [
            json!({"code": "return 1", "sessionId": "../escape"}),
            json!({"code": "return 1", "sessionId": "a", "threadId": "b"}),
            json!({"code": "return 1", "sessionId": "same", "threadId": "same"}),
            json!({"code": "   "}),
            json!({"code": "return 1", "timeoutMs": 10}),
        ] {
            let res = client.run(&body).await;
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "body={body}");
        }

        // Error responses must also pass through `redact_host_value` (never echo secret values).
        let fake_secret = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
        let malformed = http_client()
            .post(&client.url)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(format!(r#"{{"{fake_secret}": 1}}"#))
            .send()
            .await
            .unwrap();
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
        let malformed_text = malformed.text().await.unwrap();
        assert!(
            !malformed_text.contains(fake_secret),
            "error_response must redact secrets: {malformed_text}"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_redacts_secrets_in_json_object_keys() {
        let (base, token, _host, _dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token,
        };

        let synth_secret = format!("{}{}{}", "sk-", "proj-", "z9y8x7w6v5u4t3s2r1q0p9o8n7m6l5k4");
        let code = format!(
            "const k = '{synth_secret}'; return {{ [k]: 1, nested: {{ [k]: k }}, okKey: 'safe' }};"
        );
        let res = client
            .run(&json!({
                "code": code,
                "sessionId": "key-redact-sess",
            }))
            .await;
        assert_eq!(res.status(), StatusCode::OK);
        let text = res.text().await.unwrap();
        assert!(
            !text.contains(&synth_secret),
            "secret in JSON object key must be redacted from REPL output: {text}"
        );
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["ok"], true, "{body}");
        assert_eq!(body["result"]["okKey"], "safe");
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_finishes_cursor_run_on_success_error_and_dropped_request() {
        let (base, token, host, _dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token: token.clone(),
        };

        assert!(host.cursor_phases().native_overlay_enabled());

        // 1. Normal completion restores native_overlay_enabled to true.
        let res_ok = client.run(&json!({
            "code": "await screen.cursor.setEnabled(false); return await screen.cursor.state();",
        })).await;
        assert_eq!(res_ok.status(), StatusCode::OK);
        let body_ok: Value = res_ok.json().await.unwrap();
        assert_eq!(body_ok["ok"], true, "{body_ok}");
        assert_eq!(body_ok["result"]["enabled"], false, "{body_ok}");
        assert!(
            host.cursor_phases().native_overlay_enabled(),
            "native_overlay_enabled must be restored after successful REPL run"
        );

        // 2. Thrown error restores native_overlay_enabled to true.
        let res_err = client
            .run(&json!({
                "code": "await screen.cursor.setEnabled(false); throw new Error('cursor boom');",
            }))
            .await;
        assert_eq!(res_err.status(), StatusCode::OK);
        let body_err: Value = res_err.json().await.unwrap();
        assert_eq!(body_err["ok"], false, "{body_err}");
        assert!(
            host.cursor_phases().native_overlay_enabled(),
            "native_overlay_enabled must be restored after errored REPL run"
        );

        // 3. Dropped / cancelled in-flight request future restores native_overlay_enabled via RAII Drop.
        let guard = HttpGuard::new(HttpGuardConfig::for_server(None));
        let mut req_headers = HeaderMap::new();
        req_headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        req_headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let req_body = Body::from(
            serde_json::to_vec(&json!({
                "code": "await screen.cursor.setEnabled(false); await sleep(10000); return 1;",
            }))
            .unwrap(),
        );
        let req_state = ReplControlState {
            host: host.clone(),
            http_guard: guard,
        };
        let inflight = tokio::spawn(async move {
            let _ = post_run(State(req_state), req_headers, req_body).await;
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.cursor_phases().native_overlay_enabled() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("in-flight REPL cell did not disable cursor overlay");

        inflight.abort();
        let _ = inflight.await;
        assert!(
            host.cursor_phases().native_overlay_enabled(),
            "native_overlay_enabled must be restored when REPL request future is dropped"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn repl_route_blocks_during_emergency_stop_and_resumes_cleanly() {
        let (base, token, host, _dir, handle) = spawn_test_server().await;
        let client = ReplClient {
            url: format!("{base}{REPL_RUN_PATH}"),
            token,
        };

        let _ = host.emergency_stop_computer_use("Esc pressed").await;

        let blocked = client.run(&json!({ "code": "return 1" })).await;
        assert_eq!(blocked.status(), StatusCode::CONFLICT);
        let blocked_body: Value = blocked.json().await.unwrap();
        assert_eq!(blocked_body["ok"], false, "{blocked_body}");
        assert_eq!(
            blocked_body["error"]["code"], "computer_use_emergency_stopped",
            "{blocked_body}"
        );

        assert!(host.resume_computer_use_emergency_stop().await);

        let resumed = client.run(&json!({ "code": "return 99" })).await;
        assert_eq!(resumed.status(), StatusCode::OK);
        let resumed_body: Value = resumed.json().await.unwrap();
        assert_eq!(resumed_body["ok"], true, "{resumed_body}");
        assert_eq!(resumed_body["result"], 99, "{resumed_body}");

        handle.abort();
    }
}
