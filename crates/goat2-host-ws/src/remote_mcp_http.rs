//! Local-UI HTTP routes for opt-in Remote MCP Connect (`/api/fleet/remote-mcp/*`, `#363` / Lane M5-B).
//!
//! Security Invariants:
//! - Mounted inside `goat2_host_ws::auth_routing_router` behind `http_guard::middleware`
//!   (`Host`, `Origin`, `Sec-Fetch-Site`), adding `+0` lines to `crates/goat2-host/src/`.
//! - Constant-time Bearer `ui_token` verification runs BEFORE reading any request body.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`, and
//!   `X-Content-Type-Options: nosniff`.
//! - Plaintext one-time `g2mcp_` tokens are returned only in the `POST /grants` response body and
//!   never persisted to disk; raw host entitlement JWTs are never returned to the browser.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::{RemoteMcpHttpError, WsHost};
use crate::http_guard::HttpGuard;

const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct RemoteMcpHttpState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    http_guard: HttpGuard,
}

/// Build the `/api/fleet/remote-mcp/*` router for local-UI Remote MCP Connect management.
pub fn router(host: Arc<dyn WsHost>, ui_token: String, http_guard: HttpGuard) -> Router {
    let state = RemoteMcpHttpState {
        host,
        ui_token,
        http_guard,
    };
    Router::new()
        .route(
            "/api/fleet/remote-mcp/status",
            get(get_status).options(preflight_get),
        )
        .route(
            "/api/fleet/remote-mcp/settings",
            post(post_settings).options(preflight_post),
        )
        .route(
            "/api/fleet/remote-mcp/grants",
            post(post_grants).options(preflight_post),
        )
        .route(
            "/api/fleet/remote-mcp/revoke",
            post(post_revoke).options(preflight_post),
        )
        .route(
            "/api/fleet/remote-mcp/revoke-all",
            post(post_revoke_all).options(preflight_post),
        )
        .with_state(state)
}

async fn preflight_get(State(state): State<RemoteMcpHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "GET, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn preflight_post(State(state): State<RemoteMcpHttpState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

fn finish_response(
    state: &RemoteMcpHttpState,
    headers: &HeaderMap,
    mut response: Response,
) -> Response {
    attach_no_store_headers(&mut response);
    attach_origin_cors(&state.http_guard, headers, &mut response);
    response
}

fn unauthorized_response(state: &RemoteMcpHttpState, headers: &HeaderMap) -> Response {
    finish_response(
        state,
        headers,
        json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "code": "unauthorized",
                "message": "Missing or invalid host UI bearer token."
            }),
        ),
    )
}

fn error_response(
    state: &RemoteMcpHttpState,
    headers: &HeaderMap,
    err: RemoteMcpHttpError,
) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
    finish_response(
        state,
        headers,
        json_response(
            status,
            json!({
                "code": err.code,
                "message": err.message
            }),
        ),
    )
}

async fn read_json_body(
    state: &RemoteMcpHttpState,
    headers: &HeaderMap,
    body: Body,
    allow_empty: bool,
) -> Result<Value, Response> {
    let bytes = match read_bounded_body(headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => {
            return Err(finish_response(state, headers, *resp));
        }
    };
    if allow_empty && bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|_| {
        finish_response(
            state,
            headers,
            json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "code": "invalid_json",
                    "message": "Request body must be valid JSON."
                }),
            ),
        )
    })
}

async fn get_status(State(state): State<RemoteMcpHttpState>, headers: HeaderMap) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return unauthorized_response(&state, &headers);
    }
    match state.host.remote_mcp_status().await {
        Ok(payload) => finish_response(&state, &headers, json_response(StatusCode::OK, payload)),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn post_settings(
    State(state): State<RemoteMcpHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return unauthorized_response(&state, &headers);
    }
    let payload = match read_json_body(&state, &headers, body, false).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match state.host.remote_mcp_update_settings(payload).await {
        Ok(updated) => finish_response(&state, &headers, json_response(StatusCode::OK, updated)),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn post_grants(
    State(state): State<RemoteMcpHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return unauthorized_response(&state, &headers);
    }
    let payload = match read_json_body(&state, &headers, body, false).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match state.host.remote_mcp_create_grant(payload).await {
        Ok(created) => finish_response(
            &state,
            &headers,
            json_response(StatusCode::CREATED, created),
        ),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn post_revoke(
    State(state): State<RemoteMcpHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return unauthorized_response(&state, &headers);
    }
    let payload = match read_json_body(&state, &headers, body, false).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(grant_id) = payload
        .get("grantId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error_response(
            &state,
            &headers,
            RemoteMcpHttpError::bad_request("invalid_grant_id", "grantId is required."),
        );
    };
    match state.host.remote_mcp_revoke_grant(grant_id).await {
        Ok(result) => finish_response(&state, &headers, json_response(StatusCode::OK, result)),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn post_revoke_all(
    State(state): State<RemoteMcpHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        return unauthorized_response(&state, &headers);
    }
    if let Err(resp) = read_json_body(&state, &headers, body, true).await {
        return resp;
    }
    match state.host.remote_mcp_revoke_all().await {
        Ok(result) => finish_response(&state, &headers, json_response(StatusCode::OK, result)),
        Err(err) => error_response(&state, &headers, err),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use goat2_contracts::{ThreadCard, ThreadId, TurnItem};
    use goat2_host_kit::auth::REMOTE_MCP_ENCRYPTION_NOTICE;
    use goat2_host_kit::http_guard::{HttpGuard, HttpGuardConfig};
    use tokio::sync::broadcast;

    use super::*;
    use crate::api::{
        BotProfile, CardUpdate, Command, CommandReply, RemoteMcpHttpError, StreamingItem,
        ThreadLive,
    };
    use crate::store::ThreadStore;

    struct FakeRemoteMcpHost {
        ui_token: String,
        cards_tx: broadcast::Sender<CardUpdate>,
        enabled: Mutex<bool>,
        revoked_ids: Mutex<Vec<String>>,
        revoke_all_count: Mutex<usize>,
    }

    impl FakeRemoteMcpHost {
        fn new(ui_token: &str) -> Self {
            let (cards_tx, _) = broadcast::channel(8);
            Self {
                ui_token: ui_token.to_owned(),
                cards_tx,
                enabled: Mutex::new(false),
                revoked_ids: Mutex::new(Vec::new()),
                revoke_all_count: Mutex::new(0),
            }
        }
    }

    #[async_trait]
    impl WsHost for FakeRemoteMcpHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            self.ui_token.clone()
        }
        fn store(&self) -> Arc<dyn ThreadStore> {
            unimplemented!("not used in remote mcp http tests")
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _thread_id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            let (tx, rx) = broadcast::channel(1);
            drop(tx);
            (rx, Vec::new())
        }
        fn live_streams(&self, _thread_id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _thread_id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            Ok(Default::default())
        }
        fn serve_card(&self, card: ThreadCard) -> ThreadCard {
            card
        }
        async fn remote_mcp_status(&self) -> Result<Value, RemoteMcpHttpError> {
            let enabled = *self.enabled.lock().unwrap();
            Ok(json!({
                "enabled": enabled,
                "state": if enabled { "connected" } else { "off" },
                "gatewayUrl": "https://mcp.trygoat.ai",
                "mcpEndpoint": "https://mcp.trygoat.ai/m/node_fake/mcp",
                "defaultScope": "mcp:read",
                "encryptionNotice": REMOTE_MCP_ENCRYPTION_NOTICE,
                "grants": []
            }))
        }
        async fn remote_mcp_update_settings(
            &self,
            body: Value,
        ) -> Result<Value, RemoteMcpHttpError> {
            if let Some(en) = body.get("enabled").and_then(Value::as_bool) {
                *self.enabled.lock().unwrap() = en;
            }
            self.remote_mcp_status().await
        }
        async fn remote_mcp_create_grant(&self, body: Value) -> Result<Value, RemoteMcpHttpError> {
            if body.get("scope").and_then(Value::as_str) == Some("mcp:full")
                && body.get("confirmAutonomous").and_then(Value::as_bool) != Some(true)
            {
                return Err(RemoteMcpHttpError::bad_request(
                    "autonomous_confirmation_required",
                    "Creating an mcp:full grant requires confirmAutonomous: true.",
                ));
            }
            Ok(json!({
                "grant": {
                    "grantId": "grt_http_1",
                    "label": body["label"],
                    "scope": body["scope"]
                },
                "token": "g2mcp_grt_http_1.secret_once_abcdef012345"
            }))
        }
        async fn remote_mcp_revoke_grant(
            &self,
            grant_id: &str,
        ) -> Result<Value, RemoteMcpHttpError> {
            self.revoked_ids.lock().unwrap().push(grant_id.to_owned());
            Ok(json!({ "revoked": 1 }))
        }
        async fn remote_mcp_revoke_all(&self) -> Result<Value, RemoteMcpHttpError> {
            *self.enabled.lock().unwrap() = false;
            *self.revoke_all_count.lock().unwrap() += 1;
            Ok(json!({ "revoked": 2, "enabled": false, "state": "off" }))
        }
    }

    async fn spawn_guarded_app(
        host: Arc<FakeRemoteMcpHost>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let guard = HttpGuard::new(HttpGuardConfig::for_server(Some(addr.port())));
        let app = router(host, "secret-ui-token".to_owned(), guard.clone()).layer(
            axum::middleware::from_fn_with_state(guard, crate::http_guard::middleware),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn rejects_unauthenticated_and_disallowed_origin_requests() {
        let host = Arc::new(FakeRemoteMcpHost::new("secret-ui-token"));
        let (base, handle) = spawn_guarded_app(host).await;
        let http = http_client();

        // Missing Authorization -> 401 + Cache-Control: no-store
        let unauth = http
            .get(format!("{base}/api/fleet/remote-mcp/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            unauth
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // Evil Origin -> 403 from http_guard::middleware
        let bad_origin = http
            .get(format!("{base}/api/fleet/remote-mcp/status"))
            .header("origin", "https://evil.example")
            .bearer_auth("secret-ui-token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), reqwest::StatusCode::FORBIDDEN);
        handle.abort();
    }

    #[tokio::test]
    async fn status_settings_grants_and_revocations_work_with_no_store_headers() {
        let host = Arc::new(FakeRemoteMcpHost::new("secret-ui-token"));
        let (base, handle) = spawn_guarded_app(host.clone()).await;
        let http = http_client();

        // GET /status
        let resp = http
            .get(format!("{base}/api/fleet/remote-mcp/status"))
            .bearer_auth("secret-ui-token")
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
        assert_eq!(body["encryptionNotice"], REMOTE_MCP_ENCRYPTION_NOTICE);
        assert_eq!(body["enabled"], false);

        // POST /settings
        let updated = http
            .post(format!("{base}/api/fleet/remote-mcp/settings"))
            .bearer_auth("secret-ui-token")
            .json(&json!({"enabled": true}))
            .send()
            .await
            .unwrap();
        assert_eq!(updated.status(), reqwest::StatusCode::OK);
        let updated_body: Value = updated.json().await.unwrap();
        assert_eq!(updated_body["enabled"], true);

        // POST /grants mcp:full without confirmAutonomous -> 400
        let bad_grant = http
            .post(format!("{base}/api/fleet/remote-mcp/grants"))
            .bearer_auth("secret-ui-token")
            .json(&json!({"label": "Claude", "scope": "mcp:full", "ttlDays": 30}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_grant.status(), reqwest::StatusCode::BAD_REQUEST);

        // POST /grants with confirmAutonomous -> 201 + no-store
        let ok_grant = http
            .post(format!("{base}/api/fleet/remote-mcp/grants"))
            .bearer_auth("secret-ui-token")
            .json(&json!({
                "label": "Claude",
                "scope": "mcp:full",
                "ttlDays": 30,
                "confirmAutonomous": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_grant.status(), reqwest::StatusCode::CREATED);
        assert_eq!(
            ok_grant
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let created: Value = ok_grant.json().await.unwrap();
        assert_eq!(created["grant"]["grantId"], "grt_http_1");
        assert!(created["token"].as_str().unwrap().starts_with("g2mcp_"));

        // POST /revoke
        let rev = http
            .post(format!("{base}/api/fleet/remote-mcp/revoke"))
            .bearer_auth("secret-ui-token")
            .json(&json!({"grantId": "grt_http_1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(rev.status(), reqwest::StatusCode::OK);
        assert_eq!(*host.revoked_ids.lock().unwrap(), vec!["grt_http_1"]);

        // POST /revoke-all
        let rev_all = http
            .post(format!("{base}/api/fleet/remote-mcp/revoke-all"))
            .bearer_auth("secret-ui-token")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(rev_all.status(), reqwest::StatusCode::OK);
        assert_eq!(*host.revoke_all_count.lock().unwrap(), 1);
        handle.abort();
    }
}
