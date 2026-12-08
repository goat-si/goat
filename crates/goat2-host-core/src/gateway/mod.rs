//! External gateway primitives: read-only guest share links and authenticated inbound webhooks.

// Moved to goat2-host-gateway (PART_HOT Wave 1b): share_links, store, webhooks and the private
// outbox live there, and `crate::gateway::...` and `goat2_host::gateway::...` keep resolving.
// This file stays in the facade because `production` and its routes take a whole `Host`.
pub use goat2_host_gateway::gateway::*;

use crate::core::Host;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use goat2_contracts::{GuestShareCreateInput, LogEvent, TurnItemBody, WebhookIngressConfig};
use serde::Deserialize;
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
struct GatewayHttp {
    host: Host,
    token: String,
    webhooks: Arc<webhooks::WebhookIngressGateway>,
    shares: Arc<share_links::GuestShareService>,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| crate::util::token_eq(v, token))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterWebhook {
    config: WebhookIngressConfig,
    secret: String,
}

/// Construct the production gateway and its public ingress and authenticated administration.
pub fn production(
    host: &Host,
    token: String,
) -> Result<(Router, Arc<store::GatewayStore>), String> {
    let data = &host.options().data_dir;
    let secrets = crate::secrets::FileSecretStore::open(data.join("secrets"))
        .map_err(|e| e.kind().to_owned())?;
    let key =
        share_links::GuestShareSigningKey::from_secret_store(&secrets, "gateway-share-signing")
            .map_err(|_| "gateway signing key unavailable".to_owned())?;
    let db = Arc::new(
        store::GatewayStore::open_with_secrets(data.join("gateway.sqlite"), secrets)
            .map_err(|e| e.kind().to_owned())?,
    );
    let clock: share_links::ClockFn = Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    });
    let webhooks = Arc::new(
        webhooks::WebhookIngressGateway::with_store(clock.clone(), db.clone())
            .map_err(|e| e.to_string())?
            .with_approval_values(host.inner.secrets.approval_values().clone()),
    );
    let shares = Arc::new(
        share_links::GuestShareService::with_store(key, clock, db.clone())
            .map_err(|e| e.to_string())?
            .with_approval_values(host.inner.secrets.approval_values().clone()),
    );
    let state = GatewayHttp {
        host: host.clone(),
        token,
        webhooks,
        shares,
    };
    let router = Router::new()
        .route("/api/gateway/webhooks", post(register))
        .route("/api/gateway/shares", post(issue_share))
        .route("/api/gateway/shares/{share_id}/revoke", post(revoke_share))
        .route("/v1/hooks/{webhook_id}", post(ingress))
        .route("/s/{token}", get(read_share))
        .layer(axum::extract::DefaultBodyLimit::max(
            webhooks::MAX_PAYLOAD_BYTES_CAP as usize,
        ))
        .with_state(state);
    Ok((router, db))
}

async fn register(State(s): State<GatewayHttp>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<RegisterWebhook>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match webhooks::WebhookSecret::new(input.secret.into_bytes()).and_then(|secret| {
        s.webhooks
            .register_endpoint(webhooks::WebhookEndpoint::new(input.config, secret))
    }) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn ingress(
    State(s): State<GatewayHttp>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Path(id): Path<String>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut values = BTreeMap::new();
    for (name, value) in &headers {
        if name.as_str().starts_with("x-goat-internal-") {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let Ok(value) = value.to_str() else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if values.insert(name.to_string(), value.to_owned()).is_some() {
            return StatusCode::BAD_REQUEST.into_response();
        }
    }
    values.insert("x-goat-internal-path".into(), uri.path().to_owned());
    values.insert(
        "x-goat-internal-query".into(),
        uri.query().unwrap_or_default().to_owned(),
    );
    let mut request = webhooks::InboundWebhookRequest::new(id, values, body.to_vec());
    request.source_ip =
        peer.map(|axum::Extension(axum::extract::ConnectInfo(addr))| addr.ip().to_string());
    let service = s.webhooks.clone();
    match tokio::task::spawn_blocking(move || service.verify_delivery(&request)).await {
        Ok(Ok(decision)) => (
            StatusCode::from_u16(webhooks::WebhookIngressGateway::http_status_for_verdict(
                decision.verdict,
            ))
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(decision),
        )
            .into_response(),
        Ok(Err(webhooks::WebhookGatewayError::UnknownEndpoint)) => {
            StatusCode::NOT_FOUND.into_response()
        }
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn issue_share(State(s): State<GatewayHttp>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<GuestShareCreateInput>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if s.host.inner.store.card(&input.thread_id).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match s.shares.issue(input) {
        Ok((token, record)) => {
            Json(json!({"token": token.as_str(), "share": record})).into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn revoke_share(
    State(s): State<GatewayHttp>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match s.shares.revoke(&id) {
        Ok(record) => Json(record).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn attach_share_security_headers(mut response: Response) -> Response {
    use axum::http::{HeaderValue, header};
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn read_share(State(s): State<GatewayHttp>, Path(token): Path<String>) -> Response {
    attach_share_security_headers(read_share_inner(s, token))
}

fn read_share_inner(s: GatewayHttp, token: String) -> Response {
    let Ok(verified) = s.shares.verify_token(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let id = verified.thread_id.clone();
    let Some(card) = s.host.inner.store.card(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(lines) = s.host.inner.store.read_after(&id, 0) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut items = Vec::new();
    for line in lines {
        if let LogEvent::ItemCompleted(completed) = line.event {
            let (role, text) = match completed.item.body {
                TurnItemBody::UserMessage { text, .. } => ("user", text),
                TurnItemBody::AssistantMessage { text, .. } => ("assistant", text),
                _ => continue,
            };
            let created_at_ms = chrono::DateTime::parse_from_rfc3339(&line.at)
                .map_or(0, |at| at.timestamp_millis().max(0) as u64);
            items.push(share_links::RawShareMessage {
                id: completed.item.id.to_string(),
                role: role.into(),
                text,
                seq: line.seq,
                created_at_ms,
            });
        }
    }
    Json(
        s.shares
            .render_redacted_view(&verified, &card.title, &items),
    )
    .into_response()
}

#[cfg(test)]
// The gateway test that opens a whole `Host` and serves `production`; the rest moved with the
// module to goat2-host-gateway (`src/gateway/tests.rs`).
mod tests {
    use std::sync::Arc;

    use goat2_contracts::{ThreadId, WebhookIngressConfig, WebhookSignatureEncoding};

    use crate::gateway::webhooks::{WebhookSecret, compute_webhook_signature};

    #[tokio::test]
    async fn production_http_signed_hook_reaches_scheduler_and_share_route() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};
        use goat2_contracts::WebhookSignatureEncoding;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Webhook".into(),
                prompt: "Check {{body.action}} raw={{body}} event={{headers.x-event}} missing={{body.absent}}".into(),
                enabled: true,
                bound_thread_id: None,
                fresh_session: false,
                schedule: StoredSchedule::Webhook {
                    signature: None,
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: Some(vec![crate::scheduled_tasks::StoredWebhookFilter { path: "body.action".into(), op: crate::scheduled_tasks::StoredWebhookFilterOp::Equals, value: Some(serde_json::json!("opened")) }]),
                    allow_checks_without_pull_request: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .unwrap();
        let (router, gateway) = super::production(&host, "test-token".into()).unwrap();
        host.scheduled_tasks()
            .start_webhook_consumer(&host, gateway);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::new();
        let cfg = default_webhook_config(&task.scheduled_task_id);
        let registration = serde_json::json!({"config": cfg, "secret": "http-signing-secret"});
        let base = format!("http://{addr}");
        assert_eq!(
            client
                .post(format!("{base}/api/gateway/webhooks"))
                .json(&registration)
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            client
                .post(format!("{base}/api/gateway/webhooks"))
                .bearer_auth("test-token")
                .json(&registration)
                .send()
                .await
                .unwrap()
                .status(),
            204
        );
        let ts = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs())
        .to_string();
        let secret = WebhookSecret::new(b"http-signing-secret").unwrap();
        let signature = compute_webhook_signature(
            &secret,
            Some(&ts),
            br#"{"action":"opened"}"#,
            WebhookSignatureEncoding::Hex,
            Some("sha256="),
        );
        let send = || {
            client
                .post(format!("{base}/v1/hooks/{}", task.scheduled_task_id))
                .header("X-Webhook-Timestamp", &ts)
                .header("X-Hub-Signature-256", &signature)
                .header("content-type", "application/json")
                .header("x-event", "issue")
                .body(r#"{"action":"opened"}"#)
                .send()
        };
        assert_eq!(send().await.unwrap().status(), 200);
        assert_eq!(send().await.unwrap().status(), 409);
        let deadline = Instant::now() + Duration::from_secs(10);
        let delivery = loop {
            let rows = host
                .scheduled_tasks()
                .list_deliveries(&task.scheduled_task_id, None)
                .unwrap();
            if let Some(row) = rows.into_iter().find(|r| r.firing_accepted == Some(true)) {
                break row;
            }
            assert!(Instant::now() < deadline, "webhook not admitted");
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        let target = host
            .scheduled_tasks()
            .get_task(&task.scheduled_task_id)
            .unwrap()
            .unwrap()
            .last_run
            .unwrap()
            .thread_id
            .unwrap();
        let admitted = host
            .inner
            .store
            .read_after(&ThreadId::new(target.clone()), 0)
            .unwrap();
        let text = admitted
            .iter()
            .find_map(|line| match &line.event {
                goat2_contracts::LogEvent::InputAccepted(input)
                    if input.client_request_id == delivery.id =>
                {
                    Some(input.text.as_str())
                }
                _ => None,
            })
            .unwrap();
        assert!(
            text.contains("opened") && text.contains("issue") && text.contains("webhook-data-")
        );
        assert_eq!(delivery.missing_fields, vec!["body.absent"]);
        let other_body = br#"{"action":"closed"}"#;
        let other_signature = compute_webhook_signature(
            &secret,
            Some(&ts),
            other_body,
            WebhookSignatureEncoding::Hex,
            Some("sha256="),
        );
        assert_eq!(
            client
                .post(format!("{base}/v1/hooks/{}", task.scheduled_task_id))
                .header("X-Webhook-Timestamp", &ts)
                .header("X-Hub-Signature-256", other_signature)
                .header("content-type", "application/json")
                .body(other_body.as_slice())
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let rows = host
                .scheduled_tasks()
                .list_deliveries(&task.scheduled_task_id, None)
                .unwrap();
            if rows
                .iter()
                .any(|r| r.outcome == "filtered" && r.firing_accepted == Some(false))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "filtered delivery was not recorded"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            host.inner
                .store
                .read_after(&ThreadId::new(target.clone()), 0)
                .unwrap()
                .iter()
                .filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(_)))
                .count(),
            1
        );
        let share = client.post(format!("{base}/api/gateway/shares")).bearer_auth("test-token").json(&serde_json::json!({"threadId": target.clone(), "scope": "thread_read_only", "ttlSeconds": 300})).send().await.unwrap();
        assert_eq!(share.status(), 200);
        let share: serde_json::Value = share.json().await.unwrap();
        assert_eq!(
            client
                .get(format!("{base}/s/{}", share["token"].as_str().unwrap()))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            client
                .get(format!("{base}/s/invalid"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(delivery.outcome, "accepted");
        // Recreate the crash window after actor admission but before scheduler acknowledgement.
        let db = rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite")).unwrap();
        db.execute(
            "UPDATE webhook_admissions SET state = 'pending' WHERE delivery_id = ?1",
            [&delivery.id],
        )
        .unwrap();
        db.execute(
            "UPDATE webhook_deliveries SET outcome = 'pending', firing_accepted = 0 WHERE id = ?1",
            [&delivery.id],
        )
        .unwrap();
        let pending = super::store::PendingWebhook {
            delivery_id: delivery.id.clone(),
            webhook_id: task.scheduled_task_id.clone(),
            body: br#"{"action":"opened"}"#.to_vec(),
            headers: [
                ("content-type".into(), "application/json".into()),
                ("x-event".into(), "opened".into()),
            ]
            .into_iter()
            .collect(),
            path: "/v1/hooks/outbox".into(),
            query: "a=1".into(),
            received_at_ms: 1,
        };
        host.scheduled_tasks()
            .accept_webhook(&host, &pending)
            .await
            .unwrap();
        let tid = goat2_contracts::ThreadId::new(target.clone());
        let count = host.inner.store.read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == delivery.id)).count();
        assert_eq!(count, 1);
        assert_eq!(
            host.scheduled_tasks()
                .list_deliveries(&task.scheduled_task_id, None)
                .unwrap()
                .into_iter()
                .find(|row| row.id == delivery.id)
                .unwrap()
                .firing_accepted,
            Some(true)
        );

        let missing = super::store::PendingWebhook {
            delivery_id: "missing-delivery".into(),
            webhook_id: "missing-task".into(),
            body: Vec::new(),
            headers: Default::default(),
            path: String::new(),
            query: String::new(),
            received_at_ms: 1,
        };
        host.scheduled_tasks()
            .accept_webhook(&host, &missing)
            .await
            .unwrap();
        let failures: i64 = db
            .query_row(
                "SELECT count(*) FROM webhook_orphan_failures WHERE delivery_id = 'missing-delivery'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(failures, 1);

        // Simulate a crash after creating the deterministic target and before submitting input.
        let second = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Recovery".into(),
                prompt: "Recover once".into(),
                enabled: true,
                bound_thread_id: None,
                fresh_session: false,
                schedule: StoredSchedule::Webhook {
                    signature: None,
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .unwrap();
        let second_id = "whdel-recovery";
        let second_target = format!("thr-{second_id}");
        db.execute("INSERT INTO webhook_deliveries VALUES (?1, ?2, 1, 'POST', NULL, 0, 'pending', 1, 1, 0, '[]', NULL)", rusqlite::params![second_id, second.scheduled_task_id]).unwrap();
        db.execute(
            "INSERT INTO webhook_admissions VALUES (?1, ?2, 'pending', ?3, NULL)",
            rusqlite::params![second_id, second.scheduled_task_id, second_target],
        )
        .unwrap();
        let existing_card = host.inner.store.card(&tid).unwrap();
        crate::core::commands::create_thread(
            &host,
            Some(goat2_contracts::ThreadId::new(second_target.clone())),
            crate::core::commands::NewThread {
                kind: goat2_contracts::ThreadKind::User,
                title: "Recovery".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: existing_card.engine,
                project_id: None,
                bot_work_kind: None,
            },
        )
        .unwrap();
        let pending = super::store::PendingWebhook {
            delivery_id: second_id.into(),
            webhook_id: second.scheduled_task_id.clone(),
            body: Vec::new(),
            headers: Default::default(),
            path: String::new(),
            query: String::new(),
            received_at_ms: 1,
        };
        host.scheduled_tasks()
            .accept_webhook(&host, &pending)
            .await
            .unwrap();
        host.scheduled_tasks()
            .accept_webhook(&host, &pending)
            .await
            .unwrap();
        let recovery_tid = goat2_contracts::ThreadId::new(second_target);
        let inputs = host.inner.store.read_after(&recovery_tid, 0).unwrap().iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == second_id)).count();
        assert_eq!(inputs, 1);
        server.abort();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn gateway_share_security_headers_and_admin_auth_before_json_parsing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let thread_id = ThreadId::new("thr-gateway-sec");
        let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": dir.path().display().to_string(),
        }))
        .unwrap();
        crate::core::commands::create_thread(
            &host,
            Some(thread_id.clone()),
            crate::core::commands::NewThread {
                kind: goat2_contracts::ThreadKind::User,
                title: "Share Security".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine,
                project_id: None,
                bot_work_kind: None,
            },
        )
        .unwrap();

        let (router, _gateway) = super::production(&host, "test-token".into()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        // 1. Unauthenticated callers to register / issue_share must ALWAYS receive 401 BEFORE
        //    JSON deserialization or Content-Type checks (no 400/415/422 oracle).
        for path in ["/api/gateway/webhooks", "/api/gateway/shares"] {
            let unauth_text_plain = client
                .post(format!("{base}{path}"))
                .header("content-type", "text/plain")
                .body("{not valid json")
                .send()
                .await
                .unwrap();
            assert_eq!(
                unauth_text_plain.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "unauth malformed text/plain POST {path} must return 401"
            );

            let unauth_bad_schema = client
                .post(format!("{base}{path}"))
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap();
            assert_eq!(
                unauth_bad_schema.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "unauth wrong-schema JSON POST {path} must return 401"
            );

            let wrong_token = client
                .post(format!("{base}{path}"))
                .bearer_auth("wrong-token")
                .header("content-type", "text/plain")
                .body("not-json")
                .send()
                .await
                .unwrap();
            assert_eq!(
                wrong_token.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "wrong-token malformed POST {path} must return 401"
            );

            // Authenticated malformed JSON fails cleanly with 400.
            let auth_malformed = client
                .post(format!("{base}{path}"))
                .bearer_auth("test-token")
                .header("content-type", "application/json")
                .body("{not valid json")
                .send()
                .await
                .unwrap();
            assert_eq!(
                auth_malformed.status(),
                reqwest::StatusCode::BAD_REQUEST,
                "authenticated malformed POST {path} must return 400"
            );
        }

        // 2. GET /s/{token} (both valid 200 and invalid 404) must attach no-store, no-cache,
        //    no-referrer, and nosniff headers.
        let share_resp = client
            .post(format!("{base}/api/gateway/shares"))
            .bearer_auth("test-token")
            .json(&serde_json::json!({
                "threadId": thread_id.as_str(),
                "scope": "thread_read_only",
                "ttlSeconds": 300
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(share_resp.status(), reqwest::StatusCode::OK);
        let share: serde_json::Value = share_resp.json().await.unwrap();
        let token = share["token"].as_str().unwrap();

        let ok_share = client
            .get(format!("{base}/s/{token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_share.status(), reqwest::StatusCode::OK);
        let assert_share_headers = |resp: &reqwest::Response, label: &str| {
            assert_eq!(
                resp.headers()
                    .get("cache-control")
                    .and_then(|v| v.to_str().ok()),
                Some("no-store"),
                "{label}: missing Cache-Control: no-store"
            );
            assert_eq!(
                resp.headers().get("pragma").and_then(|v| v.to_str().ok()),
                Some("no-cache"),
                "{label}: missing Pragma: no-cache"
            );
            assert_eq!(
                resp.headers()
                    .get("referrer-policy")
                    .and_then(|v| v.to_str().ok()),
                Some("no-referrer"),
                "{label}: missing Referrer-Policy: no-referrer"
            );
            assert_eq!(
                resp.headers()
                    .get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff"),
                "{label}: missing X-Content-Type-Options: nosniff"
            );
        };
        assert_share_headers(&ok_share, "GET /s/{valid}");

        let missing_share = client
            .get(format!("{base}/s/invalid"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_share.status(), reqwest::StatusCode::NOT_FOUND);
        assert_share_headers(&missing_share, "GET /s/invalid");

        server.abort();
        host.shutdown().await;
    }

    fn default_webhook_config(webhook_id: &str) -> WebhookIngressConfig {
        WebhookIngressConfig {
            webhook_id: webhook_id.to_owned(),
            signature_header: "X-Hub-Signature-256".to_owned(),
            timestamp_header: "X-Webhook-Timestamp".to_owned(),
            signature_prefix: Some("sha256=".to_owned()),
            encoding: WebhookSignatureEncoding::Hex,
            replay_window_secs: 300,
            max_payload_bytes: 65_536,
            rate_limit_per_minute: 10,
            held: false,
        }
    }
}
