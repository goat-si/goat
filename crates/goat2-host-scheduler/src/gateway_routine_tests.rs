#[cfg(test)]
// B-01/B-03/B-04: webhook routines through the live production gateway (router, outbox, consumer).
mod tests {
    use crate::runner::ServiceRunnerTestExt as _;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::scheduled_tasks::{
        CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredWebhookSignature,
        UpdateTaskRequest, WebhookDeliveryView,
    };

    struct Rig {
        _dir: tempfile::TempDir,
        host: crate::core::Host,
        base: String,
        client: reqwest::Client,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    async fn host_in(dir: &std::path::Path) -> crate::core::Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                dir.to_path_buf(),
                1,
                "test-token".into(),
                dir.display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    async fn serve(host: &crate::core::Host) -> (String, tokio::task::JoinHandle<()>) {
        let (router, gateway) = crate::gateway::production(host, "test-token".into()).unwrap();
        host.scheduled_tasks().start_webhook_consumer(host, gateway);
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
        (format!("http://{addr}"), server)
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let host = host_in(dir.path()).await;
        let (base, server) = serve(&host).await;
        Rig {
            _dir: dir,
            host,
            base,
            client: reqwest::Client::new(),
            server,
        }
    }

    fn webhook(signature: Option<StoredWebhookSignature>, capture: bool) -> StoredSchedule {
        StoredSchedule::Webhook {
            signature,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: capture.then_some(true),
        }
    }

    fn create(host: &crate::core::Host, schedule: StoredSchedule, secret: Option<&str>) -> String {
        host.scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Routine".into(),
                prompt: "Handle {{body.action}}".into(),
                enabled: true,
                schedule,
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: secret.map(str::to_owned),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id
    }

    fn token(host: &crate::core::Host, id: &str) -> String {
        host.scheduled_tasks()
            .get_task(id)
            .unwrap()
            .unwrap()
            .webhook_token
            .unwrap()
    }

    /// Bounded wait on the real consumer loop (it polls the outbox every second).
    async fn wait_for(
        host: &crate::core::Host,
        id: &str,
        what: &str,
        done: impl Fn(&[WebhookDeliveryView]) -> bool,
    ) -> Vec<WebhookDeliveryView> {
        let deadline = Instant::now() + Duration::from_secs(15); // discipline-allow: test-wall-clock bounded wait on the real webhook consumer loop
        loop {
            let rows = host.scheduled_tasks().list_deliveries(id, None).unwrap();
            if done(&rows) {
                return rows;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}"); // discipline-allow: test-wall-clock bounded wait on the real webhook consumer loop
            tokio::time::sleep(Duration::from_millis(25)).await; // discipline-allow: test-fixed-sleep bounded poll interval of the wait above
        }
    }

    async fn post(rig: &Rig, path: &str, headers: &[(&str, &str)], body: &'static str) -> u16 {
        let mut req = rig
            .client
            .post(format!("{}{path}", rig.base))
            .header("content-type", "application/json")
            .body(body);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        req.send().await.unwrap().status().as_u16()
    }

    #[tokio::test]
    async fn a_routine_saved_after_boot_is_live_in_every_token_form_and_never_stores_the_token() {
        let rig = rig().await;
        let id = create(&rig.host, webhook(None, false), None);
        let token = token(&rig.host, &id);
        let path = format!("/v1/hooks/{id}");
        let bearer = format!("Bearer {token}");
        assert_eq!(
            post(&rig, &format!("{path}/{token}"), &[], r#"{"action":"a"}"#).await,
            200
        );
        assert_eq!(
            post(
                &rig,
                &path,
                &[("authorization", &bearer)],
                r#"{"action":"b"}"#
            )
            .await,
            200
        );
        assert_eq!(
            post(
                &rig,
                &path,
                &[("x-webhook-secret", &token)],
                r#"{"action":"c"}"#
            )
            .await,
            200
        );
        assert_eq!(
            post(&rig, &path, &[], r#"{"action":"d"}"#).await,
            404,
            "no token"
        );
        assert_eq!(
            post(&rig, &format!("{path}/wrong"), &[], r#"{"action":"e"}"#).await,
            404
        );
        assert_eq!(
            post(&rig, &format!("/v1/hooks/sched_unknown/{token}"), &[], "{}").await,
            404,
            "an unknown hook answers like a wrong token"
        );
        let rows = wait_for(&rig.host, &id, "three admitted deliveries", |rows| {
            rows.iter()
                .filter(|r| r.firing_accepted == Some(true))
                .count()
                == 3
        })
        .await;
        for row in rows {
            let one = rig
                .host
                .scheduled_tasks()
                .get_delivery(&id, &row.id, None)
                .unwrap();
            let stored = serde_json::to_string(&one).unwrap();
            assert!(
                !stored.contains(&token),
                "the URL token is never stored with a delivery"
            );
            assert!(one.body.as_deref().is_some_and(|b| b.contains("action")));
            assert!(
                one.rendered_prompt
                    .as_deref()
                    .is_some_and(|p| !p.contains(&token))
            );
        }
    }

    /// GitHub's ping does this: `hook.config.url` is the address it was given.
    #[tokio::test]
    async fn a_sender_that_repeats_the_address_does_not_give_the_bot_the_token() {
        let rig = rig().await;
        let id = rig
            .host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Ping".into(),
                prompt: "{{body.hook.config.url}} {{body}} {{request}} {{headers}}".into(),
                schedule: webhook(None, false),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id;
        let token = token(&rig.host, &id);
        let address = format!("{}/v1/hooks/{id}/{token}", rig.base);
        let encoded = address.replace(':', "%3A").replace('/', "%2F");
        let sent = rig
            .client
            .post(&address)
            .header("x-original-url", &address)
            .json(&serde_json::json!({
                "hook": { "config": { "url": address } }, "again": encoded, "zen": "Keep it"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(sent.status(), 200);
        let rows = wait_for(&rig.host, &id, "the ping", |rows| {
            rows.iter().any(|r| r.firing_accepted == Some(true))
        })
        .await;
        let one = (rig.host.scheduled_tasks())
            .get_delivery(&id, &rows[0].id, None)
            .unwrap();
        let prompt = one.rendered_prompt.clone().unwrap();
        assert!(prompt.contains("Keep it"), "the rest of the body arrives");
        let stored = serde_json::to_string(&one).unwrap();
        assert!(!stored.contains(&token), "{stored}");
    }

    #[tokio::test]
    async fn a_body_loses_the_routines_own_signing_secret_whatever_its_length() {
        let rig = rig().await;
        for secret in ["short", "ten-chars!", "a-signing-secret-of-usual-length"] {
            let signature =
                serde_json::from_value(serde_json::json!({ "header": "x-sig" })).unwrap();
            let id = create(&rig.host, webhook(Some(signature), false), Some(secret));
            let svc = rig.host.scheduled_tasks();
            let task = svc.get_task(&id).unwrap().unwrap();
            let delivery = crate::gateway::store::PendingWebhook {
                delivery_id: "d".into(),
                webhook_id: id,
                body: format!("{{\"config\":\"{secret}\",\"zen\":1}}").into_bytes(),
                headers: Default::default(),
                path: String::new(),
                query: String::new(),
                received_at_ms: 0,
            };
            let clean = String::from_utf8(svc.scrub_delivery(Some(&task), &delivery).body).unwrap();
            assert!(!clean.contains(secret) && clean.contains("zen"), "{clean}");
        }
    }

    #[tokio::test]
    async fn an_expired_webhook_routine_runs_nothing_before_the_ticker_saw_its_end() {
        let rig = rig().await;
        let id = create(&rig.host, webhook(None, false), None);
        let address = format!("/v1/hooks/{id}/{}", token(&rig.host, &id));
        // Past its end in the store, while the endpoint still answers.
        let svc = rig.host.scheduled_tasks();
        let mut task = svc.get_task(&id).unwrap().unwrap();
        task.expires_at_ms = Some(1);
        svc.store().lock().unwrap().update_task(&task).unwrap();
        assert_eq!(post(&rig, &address, &[], r#"{"action":"late"}"#).await, 200);
        let rows = wait_for(&rig.host, &id, "the late request", |rows| {
            rows.iter()
                .any(|r| r.firing_accepted == Some(false) && r.error.is_some())
        })
        .await;
        assert!(rows.iter().all(|r| r.firing_accepted != Some(true)));
        assert_eq!(svc.get_task(&id).unwrap().unwrap().run_count, 0);
        // The ticker's pass then holds the endpoint.
        svc.expire_due().unwrap();
        assert_ne!(
            post(&rig, &address, &[], r#"{"action":"later"}"#).await,
            200
        );
    }

    #[tokio::test]
    async fn rotate_disable_and_delete_follow_the_routine() {
        let rig = rig().await;
        let svc = rig.host.scheduled_tasks();
        let id = create(&rig.host, webhook(None, false), None);
        let old = token(&rig.host, &id);
        let view = svc.rotate_webhook_token(&id, None).unwrap();
        let new = token(&rig.host, &id);
        assert_ne!(old, new);
        assert_eq!(
            view.webhook_path.as_ref().map(|p| p.0.clone()),
            Some(format!("/v1/hooks/{id}/{new}"))
        );
        let mcp_json = serde_json::to_string(&view).unwrap();
        assert!(
            !mcp_json.contains(&new),
            "agent-facing JSON never carries the token"
        );
        assert_eq!(
            post(&rig, &format!("/v1/hooks/{id}/{old}"), &[], "{}").await,
            404
        );
        assert_eq!(
            post(&rig, &format!("/v1/hooks/{id}/{new}"), &[], "{}").await,
            200
        );

        svc.update_task(UpdateTaskRequest {
            id: id.clone(),
            enabled: Some(false),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            post(&rig, &format!("/v1/hooks/{id}/{new}"), &[], r#"{"x":1}"#).await,
            503,
            "a disabled routine is held"
        );
        assert!(svc.delete_task(&id, None).unwrap());
        assert_eq!(
            post(&rig, &format!("/v1/hooks/{id}/{new}"), &[], r#"{"x":2}"#).await,
            404
        );
    }

    #[tokio::test]
    async fn restart_rehydrates_routines_and_drops_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let (id, token) = {
            let host = host_in(dir.path()).await;
            let (_base, server) = serve(&host).await;
            let id = create(&host, webhook(None, false), None);
            let token = token(&host, &id);
            server.abort();
            host.shutdown().await;
            (id, token)
        };
        // An orphaned routine endpoint left in the gateway database (its task is gone).
        {
            let secrets =
                goat2_host_core::secrets::FileSecretStore::open(dir.path().join("secrets"))
                    .unwrap();
            let gw = crate::gateway::webhooks::WebhookIngressGateway::with_store(
                Arc::new(|| 1),
                Arc::new(
                    crate::gateway::store::GatewayStore::open_with_secrets(
                        dir.path().join("gateway.sqlite"),
                        secrets,
                    )
                    .unwrap(),
                ),
            )
            .unwrap();
            gw.register_endpoint(
                crate::gateway::webhooks::WebhookEndpoint::bearer_or_path_secret(
                    "sched_orphan",
                    crate::gateway::webhooks::WebhookSecret::new(b"orphan-token".to_vec()).unwrap(),
                ),
            )
            .unwrap();
        }
        let host = host_in(dir.path()).await;
        let (base, server) = serve(&host).await;
        let client = reqwest::Client::new();
        let status = |path: String| {
            let client = client.clone();
            async move {
                client
                    .post(path)
                    .body("{}")
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }
        };
        assert_eq!(status(format!("{base}/v1/hooks/{id}/{token}")).await, 200);
        assert_eq!(
            status(format!("{base}/v1/hooks/sched_orphan/orphan-token")).await,
            404
        );
        server.abort();
    }

    #[tokio::test]
    async fn capture_mode_keeps_one_sample_without_a_run_then_switches_off() {
        let rig = rig().await;
        let svc = rig.host.scheduled_tasks();
        let id = create(&rig.host, webhook(None, true), None);
        assert_eq!(
            svc.get_task_view(&id).unwrap().unwrap().capture_mode,
            Some(true)
        );
        let token = token(&rig.host, &id);
        assert_eq!(
            post(
                &rig,
                &format!("/v1/hooks/{id}/{token}"),
                &[],
                r#"{"action":"sample"}"#
            )
            .await,
            200
        );
        let rows = wait_for(&rig.host, &id, "a captured delivery", |rows| {
            rows.iter().any(|r| r.outcome == "captured")
        })
        .await;
        let captured = rows.iter().find(|r| r.outcome == "captured").unwrap();
        assert_eq!(captured.firing_accepted, Some(false));
        let task = svc.get_task(&id).unwrap().unwrap();
        assert_eq!(task.run_count, 0, "capture never runs");
        assert!(
            !task.schedule.capture_armed(),
            "capture switches off after one sample"
        );
        let sample = svc.get_delivery(&id, &captured.id, None).unwrap();
        assert_eq!(sample.body.as_deref(), Some(r#"{"action":"sample"}"#));
        assert!(
            sample
                .rendered_prompt
                .as_deref()
                .is_some_and(|p| p.contains("sample"))
        );

        assert_eq!(
            post(
                &rig,
                &format!("/v1/hooks/{id}/{token}"),
                &[],
                r#"{"action":"live"}"#
            )
            .await,
            200
        );
        wait_for(&rig.host, &id, "the next request to run", |rows| {
            rows.iter().any(|r| r.firing_accepted == Some(true))
        })
        .await;
    }

    #[tokio::test]
    async fn owner_test_and_replay_go_through_the_intake() {
        let rig = rig().await;
        let svc = rig.host.scheduled_tasks();
        let id = create(&rig.host, webhook(None, false), None);
        let test_id = svc
            .send_owner_webhook(&id, Some(r#"{"action":"tested"}"#.into()), None, None)
            .unwrap();
        wait_for(&rig.host, &id, "the test delivery", |rows| {
            rows.iter()
                .any(|r| r.id == test_id && r.firing_accepted == Some(true))
        })
        .await;
        let replay_id = svc
            .send_owner_webhook(&id, None, Some(&test_id), None)
            .unwrap();
        assert_ne!(replay_id, test_id);
        wait_for(&rig.host, &id, "the replayed delivery", |rows| {
            rows.iter()
                .any(|r| r.id == replay_id && r.firing_accepted == Some(true))
        })
        .await;
        let replayed = svc.get_delivery(&id, &replay_id, None).unwrap();
        assert_eq!(replayed.body.as_deref(), Some(r#"{"action":"tested"}"#));
        assert_eq!(
            replayed
                .headers
                .unwrap()
                .get("x-goat-replay-of")
                .map(String::as_str),
            Some(test_id.as_str())
        );
        assert!(
            svc.send_owner_webhook(&id, None, Some("whdel-missing"), None)
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_standard_webhooks_routine_verifies_svix_requests_and_drops_repeats() {
        use crate::gateway::webhooks::{
            compute_webhook_signature, decode_standard_webhooks_secret,
        };
        let rig = rig().await;
        let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        let signature = StoredWebhookSignature {
            header: "webhook-signature".into(),
            prefix: None,
            encoding: None,
            required: None,
            secret_set: true,
            secret_ref: None,
            scheme: Some("standard_webhooks".into()),
        };
        let id = create(&rig.host, webhook(Some(signature), false), Some(secret));
        assert_eq!(
            rig.host
                .scheduled_tasks()
                .get_task_view(&id)
                .unwrap()
                .unwrap()
                .webhook_auth
                .as_deref(),
            Some("standard_webhooks")
        );
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string();
        let body = r#"{"type":"invoice.paid","data":{"action":"paid"}}"#;
        let key = decode_standard_webhooks_secret(secret).unwrap();
        let sign = |msg_id: &str| {
            format!(
                "v1,{}",
                compute_webhook_signature(
                    &key,
                    Some(&format!("{msg_id}.{ts}")),
                    body.as_bytes(),
                    goat2_contracts::WebhookSignatureEncoding::Base64,
                    None,
                )
            )
        };
        let path = format!("/v1/hooks/{id}");
        let good = sign("msg_1");
        let headers = [
            ("svix-id", "msg_1"),
            ("svix-timestamp", ts.as_str()),
            ("svix-signature", good.as_str()),
            ("x-goat-event-type", "spoofed"),
        ];
        assert_eq!(post(&rig, &path, &headers, body).await, 200);
        assert_eq!(
            post(&rig, &path, &headers, body).await,
            409,
            "the same svix-id is a repeat"
        );
        let forged = [
            ("webhook-id", "msg_2"),
            ("webhook-timestamp", ts.as_str()),
            (
                "webhook-signature",
                "v1,AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
        ];
        assert_eq!(post(&rig, &path, &forged, body).await, 401);
        let rows = wait_for(&rig.host, &id, "the svix delivery", |rows| {
            rows.iter().any(|r| r.firing_accepted == Some(true))
        })
        .await;
        let one = rig
            .host
            .scheduled_tasks()
            .get_delivery(&id, &rows[0].id, None)
            .unwrap();
        let headers = one.headers.unwrap();
        assert_eq!(
            headers.get("x-goat-event-type").map(String::as_str),
            Some("invoice.paid"),
            "event type comes from the verified body, never from the sender's header"
        );
    }

    /// B-03: the owner's WebSocket frames end to end: create a webhook routine with capture mode,
    /// read its path, rotate it, send a test request and read it back with its payload.
    #[tokio::test]
    async fn websocket_frames_create_rotate_test_and_list_a_webhook_routine() {
        use crate::api::WsHost as _;
        use goat2_contracts::{ClientFrame, ScheduledTaskSchedule};
        let rig = rig().await;
        let created = rig
            .host
            .command(ClientFrame::CreateScheduledTask {
                req_id: "ws-wh-create".into(),
                client_request_id: "ws-wh-create".into(),
                project_id: None,
                title: Some("WS hook".into()),
                prompt: "Handle {{body.action}}".into(),
                schedule: ScheduledTaskSchedule::Webhook {
                    signature: None,
                    max_delivery_age_minutes: None,
                    dedupe: None,
                    filters: None,
                    allow_checks_without_pull_request: None,
                    capture_mode: Some(true),
                    semantic_filter: None,
                    delivery_mode: None,
                    post_template: None,
                },
                notification_policy: None,
                enabled: Some(true),
                bound_thread_id: None,
                fresh_session: None,
                gate_script: None,
                gate_timeout_ms: None,
                machine: None,
                expires_at: None,
            })
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        let id = created.scheduled_task_id.clone();
        assert_eq!(created.webhook_auth.as_deref(), Some("url_token"));
        assert_eq!(created.capture_mode, Some(true));
        let first_path = created.webhook_path.clone().unwrap();
        let wire = serde_json::to_value(&created).unwrap();
        assert!(
            wire["schedule"].get("captureMode").is_none(),
            "captureMode stays off the closed schedule shape older decoders read"
        );

        let rotated = rig
            .host
            .command(ClientFrame::RotateWebhookToken {
                req_id: "ws-wh-rotate".into(),
                client_request_id: "ws-wh-rotate".into(),
                scheduled_task_id: id.clone(),
                grace_period_seconds: None,
            })
            .await
            .unwrap()
            .scheduled_task
            .unwrap();
        let path = rotated.webhook_path.unwrap();
        assert_ne!(path, first_path);
        assert_eq!(post(&rig, &first_path, &[], "{}").await, 404);

        let delivery_id = rig
            .host
            .command(ClientFrame::TestWebhookTask {
                req_id: "ws-wh-test".into(),
                client_request_id: "ws-wh-test".into(),
                scheduled_task_id: id.clone(),
                body: Some(r#"{"action":"probe"}"#.into()),
                machine: None,
            })
            .await
            .unwrap()
            .webhook_delivery_id
            .unwrap();
        wait_for(&rig.host, &id, "the captured test request", |rows| {
            rows.iter()
                .any(|r| r.id == delivery_id && r.outcome == "captured")
        })
        .await;
        let listed = rig
            .host
            .command(ClientFrame::ListWebhookDeliveries {
                req_id: "ws-wh-list".into(),
                client_request_id: "ws-wh-list".into(),
                scheduled_task_id: id.clone(),
                delivery_id: Some(delivery_id.clone()),
                machine: None,
            })
            .await
            .unwrap()
            .webhook_deliveries
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].body.as_deref(), Some(r#"{"action":"probe"}"#));
        assert_eq!(
            listed[0]
                .headers
                .as_ref()
                .and_then(|h| h.get("x-goat-test"))
                .map(String::as_str),
            Some("1")
        );
    }

    /// Review fix: a WebSocket schedule update that omits `filters` keeps the stored ones, and
    /// `[]` clears them (the contract's "Omitted: keep stored. [] clears.").
    #[tokio::test]
    async fn websocket_update_keeps_omitted_filters_and_clears_them_with_an_empty_list() {
        use crate::api::WsHost as _;
        use crate::scheduled_tasks::{StoredWebhookFilter, StoredWebhookFilterOp};
        use goat2_contracts::{ClientFrame, ScheduledTaskSchedule};
        let rig = rig().await;
        let svc = rig.host.scheduled_tasks();
        let mut schedule = webhook(None, false);
        if let StoredSchedule::Webhook { filters, .. } = &mut schedule {
            *filters = Some(vec![StoredWebhookFilter {
                path: "body.action".into(),
                op: StoredWebhookFilterOp::Equals,
                value: Some(serde_json::json!("opened")),
            }]);
        }
        let id = create(&rig.host, schedule, None);
        let update =
            |req: &str, filters: Option<Vec<goat2_contracts::ScheduledTaskWebhookFilter>>| {
                ClientFrame::UpdateScheduledTask {
                    req_id: req.into(),
                    client_request_id: req.into(),
                    scheduled_task_id: id.clone(),
                    title: None,
                    prompt: None,
                    schedule: Some(ScheduledTaskSchedule::Webhook {
                        signature: None,
                        max_delivery_age_minutes: None,
                        dedupe: None,
                        filters,
                        allow_checks_without_pull_request: None,
                        capture_mode: Some(true),
                        semantic_filter: None,
                        delivery_mode: None,
                        post_template: None,
                    }),
                    notification_policy: None,
                    enabled: None,
                    bound_thread_id: None,
                    fresh_session: None,
                    gate_script: None,
                    gate_timeout_ms: None,
                    machine: None,
                    expires_at: None,
                }
            };
        rig.host.command(update("ws-keep", None)).await.unwrap();
        let task = svc.get_task(&id).unwrap().unwrap();
        assert!(task.schedule.capture_armed());
        assert!(
            matches!(&task.schedule, StoredSchedule::Webhook { filters: Some(f), .. } if f.len() == 1),
            "omitted filters are kept"
        );
        rig.host
            .command(update("ws-clear", Some(Vec::new())))
            .await
            .unwrap();
        let task = svc.get_task(&id).unwrap().unwrap();
        assert!(
            matches!(
                &task.schedule,
                StoredSchedule::Webhook { filters: None, .. }
            ),
            "[] clears the filters"
        );
    }

    /// Review fix (rounds 1 and 2): request A is queued before capture is armed and B after; both
    /// wait in the intake and are drained in order. A runs normally (its dispatch moves the task's
    /// `updated_at_ms`), and B, the first request after arming, is still the captured sample.
    #[tokio::test]
    async fn the_sample_is_the_first_request_after_arming_even_when_both_were_queued() {
        let rig = rig().await;
        let svc = rig.host.scheduled_tasks();
        let id = create(&rig.host, webhook(None, false), None);
        let a = crate::scheduled_tasks::owner_test_webhook(
            &id,
            Some(r#"{"action":"before"}"#.into()),
            svc.now_ms() - 60_000,
        );
        svc.update_task(UpdateTaskRequest {
            id: id.clone(),
            schedule: Some(webhook(None, true)),
            ..Default::default()
        })
        .unwrap();
        let b = crate::scheduled_tasks::owner_test_webhook(
            &id,
            Some(r#"{"action":"after"}"#.into()),
            svc.now_ms() + 1,
        );
        svc.accept_webhook(&rig.host, &a).await.unwrap();
        let rows = svc.list_deliveries(&id, None).unwrap();
        let row_a = rows.iter().find(|r| r.id == a.delivery_id).unwrap();
        assert_ne!(
            row_a.outcome, "captured",
            "a pre-arm request is not the sample"
        );
        assert!(
            !row_a.signature_verified,
            "an owner test request never claims a verified sender"
        );
        assert!(svc.get_task(&id).unwrap().unwrap().schedule.capture_armed());

        svc.accept_webhook(&rig.host, &b).await.unwrap();
        let rows = svc.list_deliveries(&id, None).unwrap();
        assert_eq!(
            rows.iter().find(|r| r.id == b.delivery_id).unwrap().outcome,
            "captured",
            "the first request after arming is the sample even after A's dispatch"
        );
        assert!(!svc.get_task(&id).unwrap().unwrap().schedule.capture_armed());
    }

    /// Review fix (round 2): a team routine definition cannot take a webhook trigger (the webhook
    /// template would rewrite its step tokens before the team runner parses it).
    #[tokio::test]
    async fn a_team_routine_cannot_take_a_webhook_trigger() {
        let rig = rig().await;
        let refused = rig.host.scheduled_tasks().create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Team hook".into(),
            prompt: "team-routine:ops".into(),
            enabled: true,
            schedule: webhook(None, false),
            notification_policy: StoredNotificationPolicy::AllRuns,
            ..Default::default()
        });
        assert!(
            matches!(refused, Err(crate::scheduled_tasks::ScheduleError::InvalidRequest(ref m)) if m.contains("team routines")),
            "{refused:?}"
        );
    }
}
