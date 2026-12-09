//! Local-UI HTTP routes for pending account-join approvals and mesh-join status/cancellation.
//!
//! Mounted behind `http_guard::middleware` + Bearer `ui_token` auth. Never returns raw assertions,
//! JWTs, signing keys, or card bytes.

use std::path::Path;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    AccountHttpState, MAX_BODY_BYTES, PEN_MUTATION_TIMEOUT, PEN_STATUS_TIMEOUT, attach_origin_cors,
    auth_ok, clean_str, json_response, pen_error_response, read_bounded_body, sanitize_pen_error,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeshJoinPayload {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    #[serde(default)]
    pub can_retry: bool,
    #[serde(default)]
    pub requires_sign_in: bool,
    #[serde(default)]
    pub registration_pending: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingActionBody {
    id: String,
}

pub(super) fn host_has_paired_phones_flag(data_dir: Option<&Path>) -> bool {
    data_dir.is_some_and(goat2_host_mesh::account_join::host_has_paired_phones)
}

pub(super) fn extract_mesh_join(raw: &Value) -> Option<AccountMeshJoinPayload> {
    let mj = raw
        .get("meshJoin")
        .or_else(|| raw.get("account").and_then(|a| a.get("meshJoin")))
        .filter(|v| v.is_object())?;
    let state = clean_str(mj.get("state"), 48)?;
    let valid_state = matches!(
        state.as_str(),
        "joining"
            | "joined"
            | "pending_approval"
            | "waiting_for_online_member"
            | "conflict_non_solo"
            | "refused"
            | "expired"
    );
    if !valid_state {
        return None;
    }
    let reason = mj
        .get("reason")
        .and_then(Value::as_str)
        .map(sanitize_pen_error)
        .filter(|s| !s.is_empty());
    Some(AccountMeshJoinPayload {
        state,
        mesh_id: clean_str(mj.get("meshId"), 64),
        target_mesh_id: clean_str(mj.get("targetMeshId"), 64),
        request_id: clean_str(mj.get("requestId"), 64),
        queued_by: clean_str(mj.get("queuedBy"), 128),
        fingerprint: clean_str(mj.get("fingerprint"), 128),
        expires_at: mj.get("expiresAt").and_then(Value::as_i64),
        member_count: mj
            .get("memberCount")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        reason,
        blocker: clean_str(mj.get("blocker"), 64),
        can_retry: mj.get("canRetry").and_then(Value::as_bool).unwrap_or(false),
        requires_sign_in: mj
            .get("requiresSignIn")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        registration_pending: mj
            .get("registrationPending")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn validate_pending_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) async fn get_pending(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let mut response = match state
        .client
        .call(json!({ "op": "account.pending" }), PEN_STATUS_TIMEOUT)
        .await
    {
        Ok(val) => {
            let requests = goat2_host_mesh::account_join::requests_of(&val);
            json_response(StatusCode::OK, json!({ "requests": requests }))
        }
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_pending_approve(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_pending_action(state, headers, body, true).await
}

pub(super) async fn post_pending_deny(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    post_pending_action(state, headers, body, false).await
}

async fn post_pending_action(
    state: AccountHttpState,
    headers: HeaderMap,
    body: Body,
    approve: bool,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(mut resp) => {
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return *resp;
        }
    };
    let parsed: PendingActionBody = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_json", "message": "request body must be valid JSON" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return resp;
        }
    };
    let Some(id) = validate_pending_id(&parsed.id) else {
        let mut r = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_request_id", "message": "valid pending request id is required" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    };
    let op = if approve {
        "account.approve"
    } else {
        "account.deny"
    };
    let mut response = match state
        .client
        .call(json!({ "op": op, "subject": id }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Ok(_) => json_response(
            StatusCode::OK,
            json!({
                "id": id,
                "state": if approve { "approved" } else { "denied" }
            }),
        ),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn post_join_cancel(
    State(state): State<AccountHttpState>,
    headers: HeaderMap,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut r = json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut r);
        return r;
    }
    let mut response = match state
        .client
        .call(json!({ "op": "account.join.cancel" }), PEN_MUTATION_TIMEOUT)
        .await
    {
        Ok(_) => json_response(StatusCode::OK, json!({ "cancelled": true })),
        Err(err) => pen_error_response(err),
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[cfg(test)]
mod tests {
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
}
