#[cfg(test)]
// The gateway test that opens a whole `Host` and serves `production`; the rest moved with the
// module to goat2-host-gateway (`src/gateway/tests.rs`).
mod tests {
    use crate::runner::ServiceRunnerTestExt as _;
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
                    capture_mode: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .unwrap();
        let (router, gateway) = crate::gateway::production(&host, "test-token".into()).unwrap();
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
            assert!(Instant::now() < deadline, "webhook not admitted"); // discipline-allow: test-wall-clock moved verbatim from goat2-host-core/src/gateway/mod.rs; bounded poll loop
            tokio::time::sleep(Duration::from_millis(25)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/gateway/mod.rs; bounded poll interval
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
            .store()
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
        // The run's prompt ends with the shared provenance note of this delivery.
        let note = text.lines().last().unwrap();
        for marker in [
            "[GOAT: external trigger (not typed in this app) | platform: Webhook (platform unknown)",
            &format!("connection: \"{}\"", task.scheduled_task_id),
            &format!("message: \"{}\"", delivery.id),
            "read tools: none | reply: none.",
        ] {
            assert!(note.contains(marker), "no `{marker}` in {note}");
        }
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
            tokio::time::sleep(Duration::from_millis(25)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/gateway/mod.rs; bounded poll interval
        }
        assert_eq!(
            host.store()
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
        let pending = crate::gateway::store::PendingWebhook {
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
        let count = host.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == delivery.id)).count();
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

        let missing = crate::gateway::store::PendingWebhook {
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
                    capture_mode: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
                ..Default::default()
            })
            .unwrap();
        let second_id = "whdel-recovery";
        let second_target = format!("thr-{second_id}");
        db.execute("INSERT INTO webhook_deliveries (id, task_id, received_at_ms, method, content_type, body_bytes, outcome, signature_verified, pending_window, firing_accepted, missing_fields_json, error) VALUES (?1, ?2, 1, 'POST', NULL, 0, 'pending', 1, 1, 0, '[]', NULL)", rusqlite::params![second_id, second.scheduled_task_id]).unwrap();
        db.execute(
            "INSERT INTO webhook_admissions VALUES (?1, ?2, 'pending', ?3, NULL)",
            rusqlite::params![second_id, second.scheduled_task_id, second_target],
        )
        .unwrap();
        let existing_card = host.store().card(&tid).unwrap();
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
        let pending = crate::gateway::store::PendingWebhook {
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
        let inputs = host.store().read_after(&recovery_tid, 0).unwrap().iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == second_id)).count();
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

        let (router, _gateway) = crate::gateway::production(&host, "test-token".into()).unwrap();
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
            url_secret_required: false,
        }
    }

    /// B-01 red-first: a routine saved with no signature is reachable at its URL-token path
    /// right away (no manual gateway registration), and a wrong token reveals nothing (404).
    #[tokio::test]
    async fn token_mode_routine_is_live_at_its_url_without_manual_registration() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};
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
                title: "Token hook".into(),
                prompt: "Handle {{body.action}}".into(),
                enabled: true,
                schedule: StoredSchedule::Webhook {
                    signature: None,
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                    capture_mode: None,
                },
                notification_policy: StoredNotificationPolicy::AllRuns,
                ..Default::default()
            })
            .unwrap();
        let token = host
            .scheduled_tasks()
            .get_task(&task.scheduled_task_id)
            .unwrap()
            .unwrap()
            .webhook_token
            .expect("a webhook routine has a URL token");
        let (router, gateway) = crate::gateway::production(&host, "test-token".into()).unwrap();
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
        let base = format!("http://{addr}");
        let id = &task.scheduled_task_id;
        let post = |url: String, body: &'static str| {
            client
                .post(url)
                .header("content-type", "application/json")
                .body(body)
                .send()
        };
        assert_eq!(
            post(
                format!("{base}/v1/hooks/{id}/not-the-token"),
                r#"{"action":"x"}"#
            )
            .await
            .unwrap()
            .status(),
            404,
            "a wrong URL token answers like an unknown hook"
        );
        assert_eq!(
            post(
                format!("{base}/v1/hooks/{id}/{token}"),
                r#"{"action":"opened"}"#
            )
            .await
            .unwrap()
            .status(),
            200,
            "the routine's own URL is live without manual gateway registration"
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let rows = host.scheduled_tasks().list_deliveries(id, None).unwrap();
            if rows.iter().any(|r| r.firing_accepted == Some(true)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "token-mode delivery not admitted"
            ); // discipline-allow: test-wall-clock bounded poll on a real consumer loop, same as the signed-hook test above
            tokio::time::sleep(Duration::from_millis(25)).await; // discipline-allow: test-fixed-sleep bounded poll interval, same as the signed-hook test above
        }
        server.abort();
    }
}
