use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    GuestShareCreateInput, GuestShareScope, GuestShareStatus, ThreadId, WebhookIngressConfig,
    WebhookIngressVerdict, WebhookSignatureEncoding,
};

use crate::gateway::share_links::{
    ClockFn, GUEST_SHARE_TOKEN_VERSION, GuestShareService, GuestShareSigningKey, MAX_CLOCK_SKEW_MS,
    MAX_LABEL_CHARS, MAX_SHARE_TTL_SECS, MIN_SHARE_TTL_SECS, RawShareMessage, ShareLinkError,
};
use crate::gateway::store::{GatewayStore, PendingWebhook};
use crate::gateway::webhooks::{
    GITHUB_REPLAY_RETENTION_SECS, InboundWebhookRequest, MAX_DELIVERY_ID_LEN, MAX_FUTURE_SKEW_SECS,
    WebhookAuthScheme, WebhookEndpoint, WebhookGatewayError, WebhookIngressGateway, WebhookSecret,
    compute_github_signature, compute_slack_signature, compute_webhook_signature,
};
use crate::secrets::approval_values::ApprovalValues;
use crate::secrets::store::FileSecretStore;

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
    assert!(text.contains("opened") && text.contains("issue") && text.contains("webhook-data-"));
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

struct FakeClock {
    now_ms: Arc<AtomicU64>,
}

impl FakeClock {
    fn new(start_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(start_ms)),
        }
    }

    fn clock_fn(&self) -> ClockFn {
        let now = Arc::clone(&self.now_ms);
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    fn set(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }

    fn advance_ms(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }

    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

fn test_signing_key(seed: u8) -> GuestShareSigningKey {
    GuestShareSigningKey::from_bytes([seed; 32])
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

fn make_signed_webhook_request(
    webhook_id: &str,
    secret: &WebhookSecret,
    timestamp: &str,
    body: &[u8],
    delivery_id: Option<&str>,
) -> InboundWebhookRequest {
    let sig = compute_webhook_signature(
        secret,
        Some(timestamp),
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    );
    let mut headers = BTreeMap::new();
    headers.insert("X-Webhook-Timestamp".to_owned(), timestamp.to_owned());
    headers.insert("X-Hub-Signature-256".to_owned(), sig);
    InboundWebhookRequest {
        webhook_id: webhook_id.to_owned(),
        headers,
        body: body.to_vec(),
        delivery_id: delivery_id.map(str::to_owned),
        source_ip: None,
    }
}

#[test]
fn guest_share_issue_and_verify_happy_paths() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x11), clock.clock_fn());
    let thread_id = ThreadId::from("thr-alpha");

    let (snap_token, snap_record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(42),
            label: Some("  Design review  ".to_owned()),
        })
        .expect("issue snapshot share");

    assert_eq!(snap_record.thread_id, thread_id);
    assert_eq!(snap_record.scope, GuestShareScope::ThreadSnapshot);
    assert_eq!(snap_record.snapshot_seq, Some(42));
    assert_eq!(snap_record.status, GuestShareStatus::Active);
    assert_eq!(snap_record.created_at_ms, 1_764_624_000_000);
    assert_eq!(snap_record.expires_at_ms, 1_764_624_600_000);
    assert!(snap_record.redacted);
    assert_eq!(snap_record.label.as_deref(), Some("Design review"));
    assert!(snap_token.as_str().starts_with("g2s1."));

    let verified_snap = service
        .verify(snap_token.as_str(), &thread_id)
        .expect("verify snapshot share");
    assert_eq!(verified_snap.share_id, snap_record.share_id);
    assert_eq!(verified_snap.thread_id, thread_id);
    assert_eq!(verified_snap.scope, GuestShareScope::ThreadSnapshot);
    assert_eq!(verified_snap.snapshot_seq, Some(42));
    assert!(verified_snap.read_only);

    let (ro_token, ro_record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue read-only share");

    let verified_ro = service
        .verify(ro_token.as_str(), &thread_id)
        .expect("verify read-only share");
    assert_eq!(verified_ro.share_id, ro_record.share_id);
    assert_eq!(verified_ro.scope, GuestShareScope::ThreadReadOnly);
    assert_eq!(verified_ro.snapshot_seq, None);
    assert!(verified_ro.read_only);

    let listed = service.list_for_thread(&thread_id);
    assert_eq!(listed.len(), 2);
}

#[test]
fn guest_share_tampered_or_malformed_tokens_rejected() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x22), clock.clock_fn());
    let other_service = GuestShareService::with_clock(test_signing_key(0x33), clock.clock_fn());
    let thread_id = ThreadId::from("thr-tamper");

    let (token, record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(10),
            label: None,
        })
        .expect("issue share");

    let parts: Vec<&str> = token.as_str().split('.').collect();
    assert_eq!(parts.len(), 3);

    // Tampered payload
    let mut tampered_payload = URL_SAFE_NO_PAD.decode(parts[1]).expect("decode payload");
    tampered_payload[0] ^= 0x01;
    let tampered_payload_token = format!(
        "{}.{}.{}",
        parts[0],
        URL_SAFE_NO_PAD.encode(tampered_payload),
        parts[2]
    );
    assert_eq!(
        service.verify(&tampered_payload_token, &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Tampered signature
    let mut tampered_tag = URL_SAFE_NO_PAD.decode(parts[2]).expect("decode tag");
    tampered_tag[0] ^= 0xff;
    let tampered_tag_token = format!(
        "{}.{}.{}",
        parts[0],
        parts[1],
        URL_SAFE_NO_PAD.encode(tampered_tag)
    );
    assert_eq!(
        service.verify(&tampered_tag_token, &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Wrong signing key
    assert_eq!(
        other_service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Wrong version prefix
    let wrong_version = format!("g2s2.{}.{}", parts[1], parts[2]);
    assert_eq!(
        service.verify(&wrong_version, &thread_id),
        Err(ShareLinkError::InvalidToken)
    );

    // Truncated token, extra segment, malformed base64
    for malformed in [
        "",
        "g2s1",
        &format!("{GUEST_SHARE_TOKEN_VERSION}.{}", parts[1]),
        &format!("{}.extra", token.as_str()),
        &format!("{GUEST_SHARE_TOKEN_VERSION}.{}.!!!not-base64!!!", parts[1]),
        &format!(
            "{GUEST_SHARE_TOKEN_VERSION}.{}.{}",
            parts[1],
            URL_SAFE_NO_PAD.encode([0u8; 16])
        ),
    ] {
        assert!(
            service.verify(malformed, &thread_id).is_err(),
            "expected malformed token to fail"
        );
    }

    // Validly signed claims with read_only = false must be rejected fail-closed
    let non_readonly_claims = serde_json::json!({
        "v": 1,
        "share_id": record.share_id,
        "thread_id": thread_id.as_str(),
        "scope": "thread_snapshot",
        "snapshot_seq": 10,
        "iat_ms": record.created_at_ms,
        "exp_ms": record.expires_at_ms,
        "nonce": "00112233445566778899aabbccddeeff",
        "read_only": false
    });
    let forged_rw =
        service.sign_raw_payload_for_test(&serde_json::to_vec(&non_readonly_claims).unwrap());
    assert_eq!(
        service.verify(&forged_rw, &thread_id),
        Err(ShareLinkError::InvalidToken)
    );
}

#[test]
fn guest_share_expiry_and_clock_skew_enforced() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x44), clock.clock_fn());
    let thread_id = ThreadId::from("thr-expiry");

    let (token, record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 120,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue share");

    // 1 ms before expiry is valid
    clock.set(record.expires_at_ms - 1);
    assert!(service.verify(token.as_str(), &thread_id).is_ok());

    // Exactly at exp_ms is expired
    clock.set(record.expires_at_ms);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::Expired)
    );

    // Past exp_ms is expired and list_for_thread reports Expired
    clock.set(record.expires_at_ms + 5_000);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::Expired)
    );
    let listed = service.list_for_thread(&thread_id);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, GuestShareStatus::Expired);

    // Future-dated iat_ms within MAX_CLOCK_SKEW_MS is accepted, beyond is rejected
    clock.set(record.created_at_ms - MAX_CLOCK_SKEW_MS);
    assert!(service.verify(token.as_str(), &thread_id).is_ok());
    clock.set(record.created_at_ms - MAX_CLOCK_SKEW_MS - 1);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::InvalidToken)
    );
}

#[test]
fn guest_share_input_validation_bounds() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x55), clock.clock_fn());

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("   "),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidThreadId)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MIN_SHARE_TTL_SECS - 1,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidTtl)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MAX_SHARE_TTL_SECS + 1,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidTtl)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::MissingSnapshotSeq)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: Some("x".repeat(MAX_LABEL_CHARS + 1)),
        }),
        Err(ShareLinkError::InvalidLabel)
    );

    let (_, record) = service
        .issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MIN_SHARE_TTL_SECS,
            snapshot_seq: None,
            label: Some("   ".to_owned()),
        })
        .expect("blank label collapses to None");
    assert_eq!(record.label, None);
}

#[test]
fn guest_share_revocation_single_idempotent_and_bulk_thread() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x66), clock.clock_fn());
    let thread_a = ThreadId::from("thr-a");
    let thread_b = ThreadId::from("thr-b");

    let (tok_a1, rec_a1) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue a1");
    let (tok_a2, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue a2");
    let (tok_b1, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_b.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue b1");

    // Revoke unknown id
    assert_eq!(service.revoke("sh_missing"), Err(ShareLinkError::NotFound));

    // Single revoke
    clock.advance_ms(5_000);
    let revoked_at_first = clock.now_ms();
    let revoked_first = service.revoke(&rec_a1.share_id).expect("revoke a1");
    assert_eq!(revoked_first.status, GuestShareStatus::Revoked);
    assert_eq!(revoked_first.revoked_at_ms, Some(revoked_at_first));
    assert_eq!(
        service.verify(tok_a1.as_str(), &thread_a),
        Err(ShareLinkError::Revoked)
    );

    // Idempotent second revoke preserves original revoked_at_ms
    clock.advance_ms(10_000);
    let revoked_second = service.revoke(&rec_a1.share_id).expect("idempotent revoke");
    assert_eq!(revoked_second.status, GuestShareStatus::Revoked);
    assert_eq!(revoked_second.revoked_at_ms, Some(revoked_at_first));

    // Bulk revoke for thread_a revokes remaining active share (a2) without touching thread_b
    let count = service
        .revoke_for_thread(&thread_a)
        .expect("revoke for thread");
    assert_eq!(count, 1);
    assert_eq!(
        service.verify(tok_a2.as_str(), &thread_a),
        Err(ShareLinkError::Revoked)
    );
    assert!(service.verify(tok_b1.as_str(), &thread_b).is_ok());
}

#[test]
fn guest_share_cross_thread_isolation_and_unknown_share_fail_closed() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x77), clock.clock_fn());
    let thread_a = ThreadId::from("thr-a");
    let thread_b = ThreadId::from("thr-b");

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue for thread_a");

    // Cross-thread verification must fail closed
    assert_eq!(
        service.verify(token.as_str(), &thread_b),
        Err(ShareLinkError::ScopeMismatch)
    );

    // Validly signed token referencing an unregistered share_id must fail closed
    let unregistered_claims = serde_json::json!({
        "v": 1,
        "share_id": "sh_unregistered00000000000000000000",
        "thread_id": thread_a.as_str(),
        "scope": "thread_read_only",
        "iat_ms": 1_764_624_000_000_u64,
        "exp_ms": 1_764_624_600_000_u64,
        "nonce": "ffeeddccbbaa99887766554433221100",
        "read_only": true
    });
    let valid_sig_unregistered =
        service.sign_raw_payload_for_test(&serde_json::to_vec(&unregistered_claims).unwrap());
    assert_eq!(
        service.verify(&valid_sig_unregistered, &thread_a),
        Err(ShareLinkError::RevokedOrUnknown)
    );
}

#[test]
fn guest_share_render_redacted_view_scrubs_secrets_filters_roles_and_caps_seq() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x88), clock.clock_fn());
    let thread_id = ThreadId::from("thr-redact");

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(3),
            label: None,
        })
        .expect("issue snapshot share");
    let verified = service
        .verify(token.as_str(), &thread_id)
        .expect("verify snapshot share");

    let api_key = "sk-proj-ABCDEFGHIJKLMNOP1234";
    let bearer_secret = "abcdefgh12345678";
    let aws_key = "AKIAABCDEFGHIJKLMNOP";
    let password_val = "hunter2-super-secret";

    let raw_title = format!("Deploy notes for {api_key} and {aws_key}");
    let raw_items = [
        RawShareMessage {
            id: "m1".to_owned(),
            role: "user".to_owned(),
            text: format!("Header Authorization: Bearer {bearer_secret}\nKey {api_key}"),
            seq: 1,
            created_at_ms: 1_764_624_001_000,
        },
        RawShareMessage {
            id: "m2".to_owned(),
            role: "tool".to_owned(),
            text: "internal tool output should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_000,
        },
        RawShareMessage {
            id: "m2b".to_owned(),
            role: "system".to_owned(),
            text: "system prompt should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_100,
        },
        RawShareMessage {
            id: "m2c".to_owned(),
            role: "secret".to_owned(),
            text: "secret item should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_200,
        },
        RawShareMessage {
            id: "m3".to_owned(),
            role: "assistant".to_owned(),
            text: format!(r#"Config {{"password": "{password_val}"}} aws={aws_key}"#),
            seq: 3,
            created_at_ms: 1_764_624_003_000,
        },
        RawShareMessage {
            id: "m4".to_owned(),
            role: "user".to_owned(),
            text: "post-snapshot message must be excluded".to_owned(),
            seq: 4,
            created_at_ms: 1_764_624_004_000,
        },
    ];

    let view = service.render_redacted_view(&verified, &raw_title, &raw_items);
    assert!(view.redacted);
    assert!(view.read_only);
    assert_eq!(view.snapshot_seq, Some(3));
    assert!(!view.title.contains(api_key));
    assert!(!view.title.contains(aws_key));
    assert!(view.title.contains("[REDACTED]"));

    // Only m1 (user, seq 1) and m3 (assistant, seq 3) survive role + snapshot_seq filtering
    let ids: Vec<&str> = view.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["m1", "m3"]);

    for msg in &view.items {
        assert!(!msg.text.contains(api_key));
        assert!(!msg.text.contains(bearer_secret));
        assert!(!msg.text.contains(aws_key));
        assert!(!msg.text.contains(password_val));
        assert!(msg.text.contains("[REDACTED]"));
    }
}

#[test]
fn guest_share_debug_and_errors_redact_sensitive_material() {
    let key_bytes = [0xABu8; 32];
    let key = GuestShareSigningKey::from_bytes(key_bytes);
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(key.clone(), clock.clock_fn());

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-debug"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue token");

    let key_dbg = format!("{key:?}");
    let tok_dbg = format!("{token:?}");
    let svc_dbg = format!("{service:?}");

    assert_eq!(key_dbg, "GuestShareSigningKey(<redacted>)");
    assert_eq!(tok_dbg, "GuestShareToken(<redacted>)");
    assert!(!key_dbg.contains("171"));
    assert!(!tok_dbg.contains(token.as_str()));
    assert!(!svc_dbg.contains("171"));

    let bad_token = "g2s1.SENTINEL_TOKEN_LEAK_CANARY.BADTAG";
    let err = service
        .verify(bad_token, &ThreadId::from("thr-debug"))
        .unwrap_err();
    assert!(!err.to_string().contains("SENTINEL_TOKEN_LEAK_CANARY"));
    assert!(!format!("{err:?}").contains("SENTINEL_TOKEN_LEAK_CANARY"));
}

#[test]
fn guest_share_signing_key_loads_from_secret_store() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileSecretStore::open(dir.path().join("secrets")).expect("open store");
    let clock = FakeClock::new(1_764_624_000_000);

    let key1 = GuestShareSigningKey::from_secret_store(&store, "guest_share_hmac_key")
        .expect("create key");
    let key2 = GuestShareSigningKey::from_secret_store(&store, "guest_share_hmac_key")
        .expect("reload key");

    let svc1 = GuestShareService::with_clock(key1, clock.clock_fn());
    let svc2 = GuestShareService::with_clock(key2, clock.clock_fn());
    let thread_id = ThreadId::from("thr-store");

    let (tok, _) = svc1
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue");
    // svc2 shares the persisted key, so signature verification succeeds and fails closed only at
    // registry lookup (`RevokedOrUnknown`) rather than `InvalidSignature`.
    assert_eq!(
        svc2.verify(tok.as_str(), &thread_id),
        Err(ShareLinkError::RevokedOrUnknown)
    );
}

#[test]
fn webhook_valid_deliveries_hex_base64_timestamp_and_raw_modes() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"whsec_test_signing_secret_32bytes").expect("secret");

    // Mode 1: Hex + "sha256=" prefix + timestamp-bound HMAC + case-insensitive headers
    let cfg_hex = default_webhook_config("wh-hex");
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg_hex, secret.clone()))
        .expect("register hex");

    let ts = "1764624000";
    let body = br#"{"event":"push","ref":"refs/heads/main"}"#;
    let sig_upper =
        compute_webhook_signature(&secret, Some(ts), body, WebhookSignatureEncoding::Hex, None)
            .to_ascii_uppercase();
    let mut headers = BTreeMap::new();
    headers.insert("x-webhook-timestamp".to_owned(), ts.to_owned());
    headers.insert(
        "x-hub-signature-256".to_owned(),
        format!("sha256={sig_upper}"),
    );

    let decision = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-hex".to_owned(),
            headers,
            body: body.to_vec(),
            delivery_id: Some("dlv-hex-1".to_owned()),
            source_ip: None,
        })
        .expect("verify hex");
    assert_eq!(decision.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(decision.delivery_id.as_deref(), Some("dlv-hex-1"));
    assert_eq!(gateway.hmac_evaluations(), 1);

    // Mode 2: Base64 + no prefix + raw-body-only HMAC (timestamp still window-checked)
    let cfg_b64 = WebhookIngressConfig {
        webhook_id: "wh-b64".to_owned(),
        signature_header: "X-Signature-B64".to_owned(),
        timestamp_header: "X-Timestamp".to_owned(),
        signature_prefix: None,
        encoding: WebhookSignatureEncoding::Base64,
        replay_window_secs: 300,
        max_payload_bytes: 4096,
        rate_limit_per_minute: 10,
        held: false,
    };
    gateway
        .register_endpoint(
            WebhookEndpoint::new(cfg_b64, secret.clone()).with_timestamp_in_signed_payload(false),
        )
        .expect("register b64");

    let sig_b64 =
        compute_webhook_signature(&secret, None, body, WebhookSignatureEncoding::Base64, None);
    let mut b64_headers = BTreeMap::new();
    b64_headers.insert("X-TIMESTAMP".to_owned(), ts.to_owned());
    b64_headers.insert("x-signature-b64".to_owned(), sig_b64);
    let b64_decision = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-b64".to_owned(),
            headers: b64_headers,
            body: body.to_vec(),
            delivery_id: Some("dlv-b64-1".to_owned()),
            source_ip: None,
        })
        .expect("verify b64");
    assert_eq!(b64_decision.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(gateway.hmac_evaluations(), 2);
}

#[test]
fn webhook_hold_rejects_post_hmac_without_leaking_hold_state_to_unauthenticated_callers() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"hold_secret_key_value").expect("secret");
    let wrong_secret = WebhookSecret::new(b"wrong_hold_secret_key").expect("wrong secret");

    let mut cfg = default_webhook_config("wh-hold");
    cfg.held = true;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register held");

    let ts = "1764624000";
    let body = br#"{"ping":true}"#;
    let valid_req = make_signed_webhook_request("wh-hold", &secret, ts, body, Some("dlv-hold-1"));

    // 1. Missing signature while held -> RejectedMissingSignature (HTTP 401), ZERO hold oracle!
    let missing_sig_req = InboundWebhookRequest {
        webhook_id: "wh-hold".to_owned(),
        headers: BTreeMap::new(),
        body: b"garbage".to_vec(),
        delivery_id: Some("dlv-hold-bad".to_owned()),
        source_ip: None,
    };
    let d_missing = gateway
        .verify_delivery(&missing_sig_req)
        .expect("verify held missing sig");
    assert_eq!(
        d_missing.verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(d_missing.verdict),
        401
    );
    assert_eq!(gateway.hmac_evaluations(), 0);

    // 2. Wrong HMAC signature while held -> RejectedInvalidSignature (HTTP 401), ZERO hold oracle!
    let wrong_sig_req =
        make_signed_webhook_request("wh-hold", &wrong_secret, ts, body, Some("dlv-hold-wrong"));
    let d_wrong = gateway
        .verify_delivery(&wrong_sig_req)
        .expect("verify held wrong sig");
    assert_eq!(
        d_wrong.verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(d_wrong.verdict),
        401
    );
    assert_eq!(gateway.hmac_evaluations(), 1);

    // 3. Valid HMAC signature while held -> RejectedHold (HTTP 503) AFTER HMAC!
    let d_valid_held = gateway
        .verify_delivery(&valid_req)
        .expect("verify held valid");
    assert_eq!(d_valid_held.verdict, WebhookIngressVerdict::RejectedHold);
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(d_valid_held.verdict),
        503
    );
    assert_eq!(gateway.hmac_evaluations(), 2);

    // 4. Releasing hold lets the same valid delivery succeed (replay cache was NOT poisoned),
    //    and unauthenticated requests still return identical 401 verdicts.
    let updated = gateway.set_held("wh-hold", false).expect("release hold");
    assert!(!updated.held);
    assert_eq!(
        gateway.verify_delivery(&missing_sig_req).unwrap().verdict,
        d_missing.verdict
    );
    assert_eq!(
        gateway.verify_delivery(&wrong_sig_req).unwrap().verdict,
        d_wrong.verdict
    );
    let d_released = gateway
        .verify_delivery(&valid_req)
        .expect("verify after release");
    assert_eq!(d_released.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(
        WebhookIngressGateway::http_status_for_verdict(d_released.verdict),
        200
    );
}

#[test]
fn webhook_invalid_signature_rejected_without_poisoning_replay_cache() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"real_webhook_secret").expect("secret");
    let wrong_secret = WebhookSecret::new(b"wrong_webhook_secret").expect("wrong secret");

    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-sig"),
            secret.clone(),
        ))
        .expect("register");

    let ts = "1764624000";
    let body = br#"{"id":1}"#;

    // 1. Tampered body with same delivery_id
    let mut tampered_body =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    tampered_body.body = br#"{"id":2}"#.to_vec();
    assert_eq!(
        gateway.verify_delivery(&tampered_body).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 2. Tampered timestamp header
    let mut tampered_ts =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    tampered_ts
        .headers
        .insert("X-Webhook-Timestamp".to_owned(), "1764624001".to_owned());
    assert_eq!(
        gateway.verify_delivery(&tampered_ts).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 3. Wrong secret
    let wrong_key_req =
        make_signed_webhook_request("wh-sig", &wrong_secret, ts, body, Some("dlv-shared"));
    assert_eq!(
        gateway.verify_delivery(&wrong_key_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 4. Wrong prefix & malformed hex
    let mut wrong_prefix =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    let sha1_sig = compute_webhook_signature(
        &secret,
        Some(ts),
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha1="),
    );
    wrong_prefix
        .headers
        .insert("X-Hub-Signature-256".to_owned(), sha1_sig);
    assert_eq!(
        gateway.verify_delivery(&wrong_prefix).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );
    wrong_prefix.headers.insert(
        "X-Hub-Signature-256".to_owned(),
        "sha256=not-hex-at-all".to_owned(),
    );
    assert_eq!(
        gateway.verify_delivery(&wrong_prefix).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 5. Genuine valid delivery with the SAME delivery_id must still succeed!
    let valid_req = make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_missing_signature_rejected() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"sig_required_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-missing-sig"),
            secret,
        ))
        .expect("register");

    let mut headers = BTreeMap::new();
    headers.insert("X-Webhook-Timestamp".to_owned(), "1764624000".to_owned());
    let missing = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-missing-sig".to_owned(),
            headers: headers.clone(),
            body: b"{}".to_vec(),
            delivery_id: None,
            source_ip: None,
        })
        .unwrap();
    assert_eq!(
        missing.verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    assert_eq!(gateway.hmac_evaluations(), 0);

    headers.insert("X-Hub-Signature-256".to_owned(), String::new());
    let empty = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-missing-sig".to_owned(),
            headers,
            body: b"{}".to_vec(),
            delivery_id: None,
            source_ip: None,
        })
        .unwrap();
    assert_eq!(
        empty.verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_window_timestamp_checks() {
    let clock = FakeClock::new(1_764_624_000_000); // 1764624000 secs
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"ts_window_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-ts"),
            secret.clone(),
        ))
        .expect("register");

    let now_secs = 1_764_624_000_i64;
    let body = b"{}";

    // Stale (301s old > 300s replay window)
    let stale_ts = (now_secs - 301).to_string();
    let stale_req = make_signed_webhook_request("wh-ts", &secret, &stale_ts, body, None);
    assert_eq!(
        gateway.verify_delivery(&stale_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );

    // Future beyond MAX_FUTURE_SKEW_SECS
    let future_ts = (now_secs + MAX_FUTURE_SKEW_SECS + 1).to_string();
    let future_req = make_signed_webhook_request("wh-ts", &secret, &future_ts, body, None);
    assert_eq!(
        gateway.verify_delivery(&future_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );

    // Missing, non-numeric, negative, and whitespace-padded timestamps (with syntactically valid
    // 32-byte hex signature so signature format passes and timestamp check fires)
    let dummy_sig = format!("sha256={}", "00".repeat(32));
    for bad_ts in [
        None,
        Some(""),
        Some("abc"),
        Some("-10"),
        Some(" 1764624000 "),
    ] {
        let mut headers = BTreeMap::new();
        if let Some(val) = bad_ts {
            headers.insert("X-Webhook-Timestamp".to_owned(), val.to_owned());
        }
        headers.insert("X-Hub-Signature-256".to_owned(), dummy_sig.clone());
        let decision = gateway
            .verify_delivery(&InboundWebhookRequest {
                webhook_id: "wh-ts".to_owned(),
                headers,
                body: body.to_vec(),
                delivery_id: None,
                source_ip: None,
            })
            .unwrap();
        assert_eq!(
            decision.verdict,
            WebhookIngressVerdict::RejectedTimestampOutOfWindow
        );
    }

    // Malformed signature with missing timestamp still returns 401 RejectedInvalidSignature first.
    let mut bad_sig_headers = BTreeMap::new();
    bad_sig_headers.insert("X-Hub-Signature-256".to_owned(), "sha256=00".to_owned());
    assert_eq!(
        gateway
            .verify_delivery(&InboundWebhookRequest::new(
                "wh-ts",
                bad_sig_headers,
                body.to_vec(),
            ))
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // None of the timestamp or signature-format rejections should have invoked HMAC
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_deduplication_by_delivery_id_and_fallback_digest() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"replay_dedup_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-replay"),
            secret.clone(),
        ))
        .expect("register");

    let ts1 = "1764624000";
    let body = br#"{"action":"opened"}"#;
    let req_with_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, body, Some("dlv-unique-1"));

    assert_eq!(
        gateway.verify_delivery(&req_with_id).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&req_with_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Stripping or changing the unsigned delivery_id on the exact same signed delivery MUST still
    // be rejected as a replay, and must NOT poison the forged delivery_id for a real new delivery.
    let req_stripped_id = make_signed_webhook_request("wh-replay", &secret, ts1, body, None);
    assert_eq!(
        gateway.verify_delivery(&req_stripped_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    let req_forged_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, body, Some("dlv-future-real"));
    assert_eq!(
        gateway.verify_delivery(&req_forged_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // The legitimate new delivery with "dlv-future-real" and a distinct payload is NOT poisoned.
    let req_distinct_with_id = make_signed_webhook_request(
        "wh-replay",
        &secret,
        ts1,
        br#"{"action":"closed"}"#,
        Some("dlv-future-real"),
    );
    assert_eq!(
        gateway
            .verify_delivery(&req_distinct_with_id)
            .unwrap()
            .verdict,
        WebhookIngressVerdict::Accepted
    );

    // Without delivery_id, a distinct payload is accepted once and then deduplicated by signed digest.
    let req_no_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, br#"{"action":"edited"}"#, None);
    assert_eq!(
        gateway.verify_delivery(&req_no_id).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&req_no_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // A future-skewed delivery (+55s) must remain blocked in the replay cache for as long as its
    // timestamp still falls inside the 300s replay window (e.g. at +330s).
    let ts_future = (clock.now_ms() / 1000 + 55).to_string();
    let req_future = make_signed_webhook_request(
        "wh-replay",
        &secret,
        &ts_future,
        body,
        Some("dlv-future-skew"),
    );
    assert_eq!(
        gateway.verify_delivery(&req_future).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    clock.advance_ms(330_000);
    assert_eq!(
        gateway.verify_delivery(&req_future).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Advance past full retention (replay_window_secs + MAX_FUTURE_SKEW_SECS + 1) and send a
    // freshly signed delivery with the original id.
    clock.advance_ms(32_000);
    let ts2 = (clock.now_ms() / 1000).to_string();
    let req_after_window =
        make_signed_webhook_request("wh-replay", &secret, &ts2, body, Some("dlv-unique-1"));
    assert_eq!(
        gateway.verify_delivery(&req_after_window).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_payload_too_large_rejected_pre_hmac() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"size_limit_secret").expect("secret");
    let mut cfg = default_webhook_config("wh-size");
    cfg.max_payload_bytes = 16;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let big_body = [b'a'; 17];
    let req =
        make_signed_webhook_request("wh-size", &secret, "1764624000", &big_body, Some("dlv-big"));
    let decision = gateway.verify_delivery(&req).unwrap();
    assert_eq!(
        decision.verdict,
        WebhookIngressVerdict::RejectedPayloadTooLarge
    );
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn gateway_outbox_claim_is_atomic_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("outbox.sqlite");
    let endpoint = WebhookEndpoint::new(
        default_webhook_config("outbox"),
        WebhookSecret::new(b"outbox-secret").unwrap(),
    );
    let delivery = PendingWebhook {
        delivery_id: "stable-delivery".into(),
        webhook_id: "outbox".into(),
        body: b"payload".to_vec(),
        headers: [
            ("content-type".into(), "application/json".into()),
            ("x-event".into(), "opened".into()),
        ]
        .into_iter()
        .collect(),
        path: "/v1/hooks/outbox".into(),
        query: "a=1".into(),
        received_at_ms: 100,
    };
    {
        let store = GatewayStore::open(&path).unwrap();
        store.upsert_webhook_endpoint(&endpoint).unwrap();
        assert!(
            store
                .enqueue_webhook(&delivery, &["signed".into()], 1000, 100)
                .unwrap()
        );
        assert!(
            !store
                .enqueue_webhook(&delivery, &["signed".into()], 1000, 100)
                .unwrap()
        );
    }
    let store = GatewayStore::open(&path).unwrap();
    let rows = store.pending_webhooks(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].body, b"payload");
    assert_eq!(rows[0].headers, delivery.headers);
    assert_eq!(rows[0].path, delivery.path);
    assert_eq!(rows[0].query, delivery.query);
    assert!(
        !store
            .enqueue_webhook(&delivery, &["signed".into()], 1000, 100)
            .unwrap()
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM webhook_outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn gateway_outbox_concurrent_claim_has_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("concurrent.sqlite");
    let store = Arc::new(GatewayStore::open(&path).unwrap());
    store
        .upsert_webhook_endpoint(&WebhookEndpoint::new(
            default_webhook_config("concurrent"),
            WebhookSecret::new(b"secret").unwrap(),
        ))
        .unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut workers = Vec::new();
    for _ in 0..8 {
        let store = store.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            let delivery = PendingWebhook {
                delivery_id: "same".into(),
                webhook_id: "concurrent".into(),
                body: b"payload".to_vec(),
                headers: Default::default(),
                path: String::new(),
                query: String::new(),
                received_at_ms: 100,
            };
            barrier.wait();
            store
                .enqueue_webhook(&delivery, &["signed".into()], 1000, 100)
                .unwrap()
        }));
    }
    assert_eq!(
        workers
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|won| *won)
            .count(),
        1
    );
}

#[test]
fn gateway_outbox_rejects_total_body_bytes_without_claiming_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("capacity.sqlite");
    let store = GatewayStore::open(&path).unwrap();
    store
        .upsert_webhook_endpoint(&WebhookEndpoint::new(
            default_webhook_config("capacity"),
            WebhookSecret::new(b"secret").unwrap(),
        ))
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO webhook_outbox (delivery_id, webhook_id, body, received_at_ms) VALUES ('existing', 'capacity', zeroblob(?1), 100)",
        [crate::gateway::store::MAX_PENDING_WEBHOOK_BYTES],
    )
    .unwrap();
    let delivery = PendingWebhook {
        delivery_id: "new".into(),
        webhook_id: "capacity".into(),
        body: vec![1],
        headers: Default::default(),
        path: String::new(),
        query: String::new(),
        received_at_ms: 100,
    };
    assert!(
        store
            .enqueue_webhook(&delivery, &["new-key".into()], 1000, 100)
            .is_err()
    );
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM webhook_replay_nonces WHERE replay_key = 'new-key'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn webhook_sqlite_never_persists_new_secret_in_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gateway.sqlite");
    let gateway = WebhookIngressGateway::open_sqlite(&path).unwrap();
    let secret = b"gateway-storage-canary-secret-84592";
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("vault-test"),
            WebhookSecret::new(secret.as_slice()).unwrap(),
        ))
        .unwrap();
    drop(gateway);
    for suffix in ["", "-wal", "-shm"] {
        let path = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        if let Ok(bytes) = std::fs::read(path) {
            assert!(!bytes.windows(secret.len()).any(|window| window == secret));
        }
    }
    let reopened = WebhookIngressGateway::open_sqlite(&path).unwrap();
    assert!(reopened.get_config("vault-test").is_some());
}

#[test]
fn webhook_sqlite_migrates_legacy_secret_without_changing_signature() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.sqlite");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE webhook_endpoints (webhook_id TEXT PRIMARY KEY NOT NULL, scheme TEXT NOT NULL, signature_header TEXT NOT NULL, timestamp_header TEXT NOT NULL, signature_prefix TEXT, encoding TEXT NOT NULL, replay_window_secs INTEGER NOT NULL, max_payload_bytes INTEGER NOT NULL, rate_limit_per_minute INTEGER NOT NULL, held INTEGER NOT NULL, timestamp_in_signed_payload INTEGER NOT NULL, secret BLOB NOT NULL);").unwrap();
        conn.execute("INSERT INTO webhook_endpoints VALUES ('old', 'standard', 'X-Hub-Signature-256', 'X-Webhook-Timestamp', 'sha256=', 'hex', 300, 65536, 10, 0, 1, ?1)", [b"legacy-secret-canary-71904".as_slice()]).unwrap();
    }
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::open_sqlite_with_clock(&path, clock.clock_fn()).unwrap();
    let secret = WebhookSecret::new(b"legacy-secret-canary-71904").unwrap();
    let req = make_signed_webhook_request("old", &secret, "1764624000", b"body", None);
    assert_eq!(
        gateway.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    drop(gateway);
    for suffix in ["", "-wal", "-shm"] {
        let file = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        if let Ok(bytes) = std::fs::read(file) {
            assert!(
                !bytes
                    .windows(secret.as_bytes().len())
                    .any(|w| w == secret.as_bytes())
            );
        }
    }
}

#[test]
fn webhook_replay_does_not_consume_authenticated_rate_budget() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"rate-replay-test").unwrap();
    let mut cfg = default_webhook_config("wh-replay-rate");
    cfg.rate_limit_per_minute = 2;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .unwrap();
    let first =
        make_signed_webhook_request("wh-replay-rate", &secret, "1764624000", b"first", None);
    let second =
        make_signed_webhook_request("wh-replay-rate", &secret, "1764624000", b"second", None);
    assert_eq!(
        gateway.verify_delivery(&first).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&first).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    assert_eq!(
        gateway.verify_delivery(&second).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_replay_expiry_order_survives_window_shrink() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"expiry-order-test").unwrap();
    let mut cfg = default_webhook_config("wh-expiry");
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg.clone(), secret.clone()))
        .unwrap();
    gateway.set_max_replay_entries_for_test("wh-expiry", 2);
    let first = make_signed_webhook_request("wh-expiry", &secret, "1764624000", b"first", None);
    assert_eq!(
        gateway.verify_delivery(&first).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    cfg.replay_window_secs = 10;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .unwrap();
    let second = make_signed_webhook_request("wh-expiry", &secret, "1764624000", b"second", None);
    assert_eq!(
        gateway.verify_delivery(&second).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    clock.advance_ms(72_000);
    let ts = (clock.now_ms() / 1000).to_string();
    let third = make_signed_webhook_request("wh-expiry", &secret, &ts, b"third", None);
    assert_eq!(
        gateway.verify_delivery(&third).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_rate_limit_sliding_window_and_recovery() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"rate_limit_secret").expect("secret");
    let mut cfg = default_webhook_config("wh-rate");
    cfg.rate_limit_per_minute = 2;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let ts = "1764624000";
    for idx in 1..=2 {
        let req = make_signed_webhook_request(
            "wh-rate",
            &secret,
            ts,
            format!(r#"{{"n":{idx}}}"#).as_bytes(),
            Some(&format!("dlv-rl-{idx}")),
        );
        assert_eq!(
            gateway.verify_delivery(&req).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
    }
    assert_eq!(gateway.hmac_evaluations(), 2);

    // 3rd valid request within the 60s window is rate-limited AFTER HMAC
    clock.advance_ms(10_000);
    let req3 = make_signed_webhook_request("wh-rate", &secret, ts, br#"{"n":3}"#, Some("dlv-rl-3"));
    let limited = gateway.verify_delivery(&req3).unwrap();
    assert_eq!(limited.verdict, WebhookIngressVerdict::RejectedRateLimited);
    assert_eq!(limited.retry_after_secs, Some(50));
    assert_eq!(gateway.hmac_evaluations(), 3);

    // Advancing past the 60s window restores acceptance
    clock.advance_ms(50_000);
    let ts_next = (clock.now_ms() / 1000).to_string();
    let req4 = make_signed_webhook_request(
        "wh-rate",
        &secret,
        &ts_next,
        br#"{"n":4}"#,
        Some("dlv-rl-4"),
    );
    assert_eq!(
        gateway.verify_delivery(&req4).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(gateway.hmac_evaluations(), 4);
}

#[test]
fn webhook_registration_validation_and_unknown_endpoint() {
    let gateway = WebhookIngressGateway::new();
    assert_eq!(
        WebhookSecret::new(b"").unwrap_err(),
        WebhookGatewayError::EmptySecret
    );

    let secret = WebhookSecret::new(b"valid_secret").expect("secret");
    let mut bad_cfg = default_webhook_config("wh-bad");
    bad_cfg.replay_window_secs = 5;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_cfg, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    let mut bad_size = default_webhook_config("wh-bad-size");
    bad_size.max_payload_bytes = 0;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_size, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    let mut bad_rate = default_webhook_config("wh-bad-rate");
    bad_rate.rate_limit_per_minute = 0;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_rate, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    assert_eq!(
        gateway.set_held("wh-unknown", true),
        Err(WebhookGatewayError::UnknownEndpoint)
    );
    assert_eq!(
        gateway.verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-unknown".to_owned(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            delivery_id: None,
            source_ip: None,
        }),
        Err(WebhookGatewayError::UnknownEndpoint)
    );

    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-temp"),
            secret,
        ))
        .expect("register temp");
    assert!(gateway.get_config("wh-temp").is_some());
    assert!(gateway.remove_endpoint("wh-temp").expect("remove endpoint"));
    assert!(
        !gateway
            .remove_endpoint("wh-temp")
            .expect("remove missing endpoint")
    );
}

#[test]
fn webhook_debug_and_decisions_never_leak_secret() {
    let secret_canary = "WHSEC_ULTRA_SECRET_CANARY_9911";
    let secret = WebhookSecret::new(secret_canary.as_bytes()).expect("secret");
    let cfg = default_webhook_config("wh-canary");
    let endpoint = WebhookEndpoint::new(cfg.clone(), secret.clone());

    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    gateway
        .register_endpoint(endpoint.clone())
        .expect("register");

    let mut req = make_signed_webhook_request(
        "wh-canary",
        &secret,
        "1764624000",
        b"BODY_SECRET_CANARY_4242",
        Some("dlv-canary"),
    );
    req.headers.insert(
        "Authorization".to_owned(),
        "Bearer AUTH_HEADER_CANARY_7777".to_owned(),
    );
    let raw_sig = req.headers["X-Hub-Signature-256"].clone();
    let decision = gateway.verify_delivery(&req).expect("verify");

    let req_dbg = format!("{req:?}");
    assert!(!req_dbg.contains("AUTH_HEADER_CANARY_7777"));
    assert!(!req_dbg.contains("BODY_SECRET_CANARY_4242"));
    assert!(!req_dbg.contains(&raw_sig));
    assert!(req_dbg.contains("Authorization"));
    assert!(req_dbg.contains("body_len: 23"));

    for rendered in [
        format!("{secret:?}"),
        format!("{endpoint:?}"),
        format!("{gateway:?}"),
        format!("{cfg:?}"),
        format!("{decision:?}"),
        req_dbg,
        serde_json::to_string(&decision).expect("serialize decision"),
        serde_json::to_string(&cfg).expect("serialize cfg"),
    ] {
        assert!(
            !rendered.contains(secret_canary),
            "secret leaked in {rendered}"
        );
    }
    assert_eq!(format!("{secret:?}"), "WebhookSecret(<redacted>)");
}

#[test]
fn webhook_unsigned_timestamp_mode_blocks_mutated_timestamp_replay() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"raw_body_replay_secret").expect("secret");
    gateway
        .register_endpoint(
            WebhookEndpoint::new(default_webhook_config("wh-raw-ts"), secret.clone())
                .with_timestamp_in_signed_payload(false),
        )
        .expect("register");

    let body = br#"{"event":"deploy"}"#;
    let raw_sig = compute_webhook_signature(
        &secret,
        None,
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    );

    let mut headers1 = BTreeMap::new();
    headers1.insert("X-Webhook-Timestamp".to_owned(), "1764624000".to_owned());
    headers1.insert("X-Hub-Signature-256".to_owned(), raw_sig.clone());
    let req1 = InboundWebhookRequest {
        webhook_id: "wh-raw-ts".to_owned(),
        headers: headers1,
        body: body.to_vec(),
        delivery_id: Some("dlv-raw-1".to_owned()),
        source_ip: None,
    };
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // Mutating the unsigned timestamp header AND delivery_id on the exact same signed body must
    // still be rejected as a replay within the retention window.
    let mut headers2 = BTreeMap::new();
    headers2.insert("X-Webhook-Timestamp".to_owned(), "1764624010".to_owned());
    headers2.insert("X-Hub-Signature-256".to_owned(), raw_sig);
    let req2 = InboundWebhookRequest {
        webhook_id: "wh-raw-ts".to_owned(),
        headers: headers2,
        body: body.to_vec(),
        delivery_id: Some("dlv-raw-2".to_owned()),
        source_ip: None,
    };
    assert_eq!(
        gateway.verify_delivery(&req2).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn webhook_delivery_id_bounds_enforced_pre_hmac() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"dlv_bounds_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-dlv"),
            secret.clone(),
        ))
        .expect("register");

    let oversized = "a".repeat(MAX_DELIVERY_ID_LEN + 1);
    let req_long =
        make_signed_webhook_request("wh-dlv", &secret, "1764624000", b"{}", Some(&oversized));
    let d1 = gateway.verify_delivery(&req_long).unwrap();
    assert_eq!(d1.verdict, WebhookIngressVerdict::RejectedPayloadTooLarge);
    assert_eq!(d1.delivery_id, None);

    let req_ctrl = make_signed_webhook_request(
        "wh-dlv",
        &secret,
        "1764624000",
        b"{}",
        Some("bad\nid\tvalue"),
    );
    let d2 = gateway.verify_delivery(&req_ctrl).unwrap();
    assert_eq!(d2.verdict, WebhookIngressVerdict::RejectedPayloadTooLarge);
    assert_eq!(d2.delivery_id, None);

    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_cache_capacity_fails_closed_without_evicting_live_entries() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"replay_cap_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-cap"),
            secret.clone(),
        ))
        .expect("register");
    gateway.set_max_replay_entries_for_test("wh-cap", 2);

    let ts = "1764624000";
    // First delivery with delivery_id occupies 2 entries (signed_key + id_key) -> fills cap.
    let req1 = make_signed_webhook_request("wh-cap", &secret, ts, br#"{"n":1}"#, Some("dlv-cap-1"));
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // A brand-new delivery while the cache is saturated with live entries MUST fail closed
    // instead of evicting req1.
    let req2 = make_signed_webhook_request("wh-cap", &secret, ts, br#"{"n":2}"#, Some("dlv-cap-2"));
    let saturated = gateway.verify_delivery(&req2).unwrap();
    assert_eq!(
        saturated.verdict,
        WebhookIngressVerdict::RejectedRateLimited
    );
    assert!(saturated.retry_after_secs.is_some_and(|s| s >= 1));

    // req1 was NOT evicted and is still rejected as a replay.
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Once the retention window expires, new deliveries are accepted again.
    clock.advance_ms(362_000);
    let ts2 = (clock.now_ms() / 1000).to_string();
    let req3 =
        make_signed_webhook_request("wh-cap", &secret, &ts2, br#"{"n":3}"#, Some("dlv-cap-3"));
    assert_eq!(
        gateway.verify_delivery(&req3).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_reregistration_preserves_replay_cache() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"rereg_secret").expect("secret");
    let cfg = default_webhook_config("wh-rereg");
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg.clone(), secret.clone()))
        .expect("register");

    let req = make_signed_webhook_request(
        "wh-rereg",
        &secret,
        "1764624000",
        br#"{"k":"v"}"#,
        Some("dlv-rereg-1"),
    );
    assert_eq!(
        gateway.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // Re-registering the same webhook_id must NOT wipe its live replay cache.
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret))
        .expect("re-register");
    assert_eq!(
        gateway.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn webhook_unauthenticated_flood_cannot_exhaust_authenticated_rate_limit_and_ip_guard_is_isolated()
{
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn()).with_unauth_ip_rate_limit(3);
    let secret = WebhookSecret::new(b"auth_budget_secret").expect("secret");
    let wrong_secret = WebhookSecret::new(b"attacker_wrong_secret").expect("wrong secret");

    let mut cfg = default_webhook_config("wh-dos");
    cfg.rate_limit_per_minute = 2;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let ts = "1764624000";

    // 1. Flood 10 unauthenticated requests (no source_ip) — well above rate_limit_per_minute = 2.
    for i in 0..10 {
        let bad = make_signed_webhook_request(
            "wh-dos",
            &wrong_secret,
            ts,
            format!(r#"{{"bad":{i}}}"#).as_bytes(),
            None,
        );
        let d = gateway.verify_delivery(&bad).unwrap();
        assert_eq!(d.verdict, WebhookIngressVerdict::RejectedInvalidSignature);
        assert_eq!(
            WebhookIngressGateway::http_status_for_verdict(d.verdict),
            401
        );
    }

    // 2. Flood from one shared source_ip (e.g. GitHub/Slack IP pool): further invalid requests
    //    from that IP hit the separate unauth IP guard (HTTP 429) without touching the endpoint's
    //    authenticated rate budget, AND without blocking legitimate signed deliveries from the
    //    exact same IP!
    let shared_ip = "203.0.113.77";
    for i in 0..3 {
        let bad_ip = make_signed_webhook_request(
            "wh-dos",
            &wrong_secret,
            ts,
            format!(r#"{{"ip_bad":{i}}}"#).as_bytes(),
            None,
        )
        .with_source_ip(shared_ip);
        assert_eq!(
            gateway.verify_delivery(&bad_ip).unwrap().verdict,
            WebhookIngressVerdict::RejectedInvalidSignature
        );
    }
    let blocked_ip = make_signed_webhook_request("wh-dos", &wrong_secret, ts, b"{}", None)
        .with_source_ip(shared_ip);
    let d_ip_limited = gateway.verify_delivery(&blocked_ip).unwrap();
    assert_eq!(
        d_ip_limited.verdict,
        WebhookIngressVerdict::RejectedRateLimited
    );
    assert!(d_ip_limited.retry_after_secs.is_some_and(|s| s >= 1));

    // Also verify missing-signature probes from the flooded IP receive 429.
    let missing_sig_flooded = InboundWebhookRequest::new("wh-dos", BTreeMap::new(), b"{}".to_vec())
        .with_source_ip(shared_ip);
    assert_eq!(
        gateway
            .verify_delivery(&missing_sig_flooded)
            .unwrap()
            .verdict,
        WebhookIngressVerdict::RejectedRateLimited
    );

    // 3. Validly signed Standard, GitHub, and Slack deliveries from that EXACT SAME flooded IP
    //    STILL pass HMAC and succeed (no shared-IP DoS!), and the endpoint's authenticated budget
    //    remains completely intact.
    for i in 1..=2 {
        let valid = make_signed_webhook_request(
            "wh-dos",
            &secret,
            ts,
            format!(r#"{{"ok":{i}}}"#).as_bytes(),
            Some(&format!("dlv-ok-{i}")),
        )
        .with_source_ip(shared_ip);
        assert_eq!(
            gateway.verify_delivery(&valid).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
    }

    let gh_secret = WebhookSecret::new(b"gh_shared_ip_secret").expect("gh secret");
    gateway
        .register_endpoint(WebhookEndpoint::github("wh-dos-gh", gh_secret.clone()))
        .expect("register gh");
    let gh_body = br#"{"event":"push"}"#;
    let mut gh_headers = BTreeMap::new();
    gh_headers.insert(
        "X-Hub-Signature-256".to_owned(),
        compute_github_signature(&gh_secret, gh_body),
    );
    gh_headers.insert("X-GitHub-Delivery".to_owned(), "gh-shared-1".to_owned());
    let gh_valid = InboundWebhookRequest::new("wh-dos-gh", gh_headers, gh_body.to_vec())
        .with_source_ip(shared_ip);
    assert_eq!(
        gateway.verify_delivery(&gh_valid).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    let slack_secret = WebhookSecret::new(b"slack_shared_ip_secret").expect("slack secret");
    gateway
        .register_endpoint(WebhookEndpoint::slack("wh-dos-slack", slack_secret.clone()))
        .expect("register slack");
    let slack_body = br#"{"type":"event_callback"}"#;
    let mut slack_headers = BTreeMap::new();
    slack_headers.insert("X-Slack-Request-Timestamp".to_owned(), ts.to_owned());
    slack_headers.insert(
        "X-Slack-Signature".to_owned(),
        compute_slack_signature(&slack_secret, ts, slack_body),
    );
    let slack_valid =
        InboundWebhookRequest::new("wh-dos-slack", slack_headers, slack_body.to_vec())
            .with_source_ip(shared_ip);
    assert_eq!(
        gateway.verify_delivery(&slack_valid).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_github_scheme_verifies_raw_body_without_timestamp_and_enforces_post_hmac_hold() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"gh_webhook_signing_secret").expect("secret");
    let wrong_secret = WebhookSecret::new(b"gh_wrong_secret").expect("wrong");

    let mut endpoint = WebhookEndpoint::github("wh-github", secret.clone());
    endpoint.config.held = true;
    gateway
        .register_endpoint(endpoint)
        .expect("register github");
    assert_eq!(
        gateway.get_scheme("wh-github"),
        Some(WebhookAuthScheme::GitHub)
    );

    let body = br#"{"zen":"Keep it logically awesome."}"#;
    let valid_sig = compute_github_signature(&secret, body);
    let wrong_sig = compute_github_signature(&wrong_secret, body);

    // No timestamp header at all! Missing sig while held -> 401 (no hold leak).
    let no_sig = InboundWebhookRequest::new("wh-github", BTreeMap::new(), body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&no_sig).unwrap().verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );

    // Wrong GitHub HMAC while held -> 401 (no hold leak).
    let mut bad_headers = BTreeMap::new();
    bad_headers.insert("X-Hub-Signature-256".to_owned(), wrong_sig);
    bad_headers.insert("X-GitHub-Delivery".to_owned(), "gh-dlv-1".to_owned());
    let bad_req = InboundWebhookRequest::new("wh-github", bad_headers, body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&bad_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // Valid GitHub HMAC while held -> RejectedHold (post-HMAC, does NOT poison replay).
    let mut valid_headers = BTreeMap::new();
    valid_headers.insert("X-Hub-Signature-256".to_owned(), valid_sig);
    valid_headers.insert("X-GitHub-Delivery".to_owned(), "gh-dlv-1".to_owned());
    let valid_req = InboundWebhookRequest::new("wh-github", valid_headers, body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedHold
    );

    // Release hold -> valid GitHub delivery accepted with X-GitHub-Delivery extracted!
    gateway.set_held("wh-github", false).expect("unhold");
    let accepted = gateway.verify_delivery(&valid_req).unwrap();
    assert_eq!(accepted.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(accepted.delivery_id.as_deref(), Some("gh-dlv-1"));

    // Replay of same GitHub delivery is rejected.
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn webhook_slack_scheme_verifies_v0_timestamped_hmac_and_enforces_post_hmac_hold() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"slack_signing_secret_value").expect("secret");
    let wrong_secret = WebhookSecret::new(b"slack_wrong_secret").expect("wrong");

    let mut endpoint = WebhookEndpoint::slack("wh-slack", secret.clone());
    endpoint.config.held = true;
    gateway.register_endpoint(endpoint).expect("register slack");
    assert_eq!(
        gateway.get_scheme("wh-slack"),
        Some(WebhookAuthScheme::Slack)
    );

    let ts = "1764624000";
    let body = br#"{"type":"event_callback","event":{"type":"app_mention"}}"#;
    let valid_sig = compute_slack_signature(&secret, ts, body);
    let wrong_sig = compute_slack_signature(&wrong_secret, ts, body);

    // Wrong Slack signature while held -> 401 (no hold leak).
    let mut bad_headers = BTreeMap::new();
    bad_headers.insert("X-Slack-Request-Timestamp".to_owned(), ts.to_owned());
    bad_headers.insert("X-Slack-Signature".to_owned(), wrong_sig);
    let bad_req = InboundWebhookRequest::new("wh-slack", bad_headers, body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&bad_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // Stale Slack timestamp -> RejectedTimestampOutOfWindow identically while held or active.
    let stale_ts = "1764623000";
    let mut stale_headers = BTreeMap::new();
    stale_headers.insert("X-Slack-Request-Timestamp".to_owned(), stale_ts.to_owned());
    stale_headers.insert(
        "X-Slack-Signature".to_owned(),
        compute_slack_signature(&secret, stale_ts, body),
    );
    let stale_req = InboundWebhookRequest::new("wh-slack", stale_headers, body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&stale_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );

    // Valid Slack signature while held -> RejectedHold (post-HMAC).
    let mut valid_headers = BTreeMap::new();
    valid_headers.insert("X-Slack-Request-Timestamp".to_owned(), ts.to_owned());
    valid_headers.insert("X-Slack-Signature".to_owned(), valid_sig);
    let valid_req = InboundWebhookRequest::new("wh-slack", valid_headers, body.to_vec());
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedHold
    );

    // Release hold -> accepted once, then replay rejected.
    gateway.set_held("wh-slack", false).expect("unhold");
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn guest_share_and_webhook_redact_dynamic_approval_values_canaries() {
    let clock = FakeClock::new(1_764_624_000_000);
    let approval_values = Arc::new(ApprovalValues::default());
    // Runtime canary that does NOT match any static regex pattern (no sk-, AKIA, Bearer, etc.)
    let canary = "Z9Q_RUNTIME_CANARY_ALPHA_7319";
    let reg = approval_values.register(canary).expect("register canary");

    let share_svc = GuestShareService::with_clock(test_signing_key(0x99), clock.clock_fn())
        .with_approval_values(Arc::clone(&approval_values));
    let thread_id = ThreadId::from("thr-canary");

    let (token, record) = share_svc
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: Some(format!("Share label with {canary}")),
        })
        .expect("issue");
    assert!(
        !record.label.as_deref().unwrap_or("").contains(canary),
        "canary must be scrubbed from guest share label"
    );

    let verified = share_svc
        .verify(token.as_str(), &thread_id)
        .expect("verify");
    let view = share_svc.render_redacted_view(
        &verified,
        &format!("Thread title carrying {canary}"),
        &[RawShareMessage {
            id: "msg-1".to_owned(),
            role: "assistant".to_owned(),
            text: format!("Output leaked {canary} here"),
            seq: 1,
            created_at_ms: 1_764_624_001_000,
        }],
    );
    assert!(
        !view.title.contains(canary),
        "title leaked canary: {}",
        view.title
    );
    assert!(view.title.contains("[REDACTED]"));
    assert_eq!(view.items.len(), 1);
    assert!(
        !view.items[0].text.contains(canary),
        "message text leaked canary: {}",
        view.items[0].text
    );
    assert!(view.items[0].text.contains("[REDACTED]"));

    // Webhook gateway redacts live approval_values canaries and registered webhook secrets too.
    let gw_secret_str = "MY_RAW_WEBHOOK_SECRET_CANARY_5512";
    let gw_secret = WebhookSecret::new(gw_secret_str.as_bytes()).expect("secret");
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn())
        .with_approval_values(Arc::clone(&approval_values));
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-dyn-canary"),
            gw_secret.clone(),
        ))
        .expect("register");

    let redacted_diag = gateway.redact_text(&format!("diag canary={canary} sec={gw_secret_str}"));
    assert!(!redacted_diag.contains(canary));
    assert!(!redacted_diag.contains(gw_secret_str));

    let req = make_signed_webhook_request(
        "wh-dyn-canary",
        &gw_secret,
        "1764624000",
        b"{}",
        Some(canary),
    );
    let decision = gateway.verify_delivery(&req).unwrap();
    assert_eq!(decision.verdict, WebhookIngressVerdict::Accepted);
    assert!(
        !decision
            .delivery_id
            .as_deref()
            .unwrap_or("")
            .contains(canary),
        "decision delivery_id must redact registered canary"
    );

    drop(reg);
    let view_after_drop =
        share_svc.render_redacted_view(&verified, &format!("After unregister {canary}"), &[]);
    assert!(view_after_drop.title.contains(canary));
}

#[test]
fn guest_share_sqlite_persistence_across_restart_and_0600_permissions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gateway").join("state.sqlite");
    let clock = FakeClock::new(1_764_624_000_000);
    let key = test_signing_key(0xAA);
    let thread_id = ThreadId::from("thr-persist");

    let (active_tok, active_rec, revoked_tok, revoked_rec) = {
        let svc =
            GuestShareService::open_sqlite_with_clock(&db_path, key.clone(), clock.clock_fn())
                .expect("open sqlite");
        let (t1, r1) = svc
            .issue(GuestShareCreateInput {
                thread_id: thread_id.clone(),
                scope: GuestShareScope::ThreadReadOnly,
                ttl_seconds: 600,
                snapshot_seq: None,
                label: Some("Active share".to_owned()),
            })
            .expect("issue active");
        let (t2, r2) = svc
            .issue(GuestShareCreateInput {
                thread_id: thread_id.clone(),
                scope: GuestShareScope::ThreadSnapshot,
                ttl_seconds: 600,
                snapshot_seq: Some(7),
                label: Some("Revoked share".to_owned()),
            })
            .expect("issue revoked");
        svc.revoke(&r2.share_id).expect("revoke");
        (t1, r1, t2, r2)
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "sqlite DB must be 0600, got {:o}", mode);
        for suffix in ["-wal", "-shm"] {
            let mut os = db_path.as_os_str().to_os_string();
            os.push(suffix);
            let sidecar = std::path::PathBuf::from(os);
            if sidecar.exists() {
                let smode = std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
                assert_eq!(
                    smode, 0o600,
                    "sidecar {suffix} must be 0600, got {:o}",
                    smode
                );
            }
        }

        // Symlinked DB path must be refused fail-closed.
        let link_path = dir.path().join("gateway-link.sqlite");
        std::os::unix::fs::symlink(&db_path, &link_path).unwrap();
        assert!(GatewayStore::open(&link_path).is_err());
    }

    // Reopen from same SQLite path after restart: active verifies, revoked stays Revoked.
    let reopened = GuestShareService::open_sqlite_with_clock(&db_path, key, clock.clock_fn())
        .expect("reopen sqlite");
    let verified = reopened
        .verify(active_tok.as_str(), &thread_id)
        .expect("active token must survive restart");
    assert_eq!(verified.share_id, active_rec.share_id);
    assert_eq!(
        reopened.verify(revoked_tok.as_str(), &thread_id),
        Err(ShareLinkError::Revoked)
    );
    let listed = reopened.list_for_thread(&thread_id);
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .any(|r| r.share_id == revoked_rec.share_id && r.status == GuestShareStatus::Revoked)
    );
}

#[test]
fn webhook_sqlite_persistence_across_restart_retains_endpoints_hold_and_replay_nonces() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gateway").join("webhooks.sqlite");
    let clock = FakeClock::new(1_764_624_000_000);

    let std_secret = WebhookSecret::new(b"persist_std_secret").expect("secret");
    let gh_secret = WebhookSecret::new(b"persist_gh_secret").expect("secret");
    let slack_secret = WebhookSecret::new(b"persist_slack_secret").expect("secret");

    let ts = "1764624000";
    let std_req = make_signed_webhook_request(
        "wh-persist-std",
        &std_secret,
        ts,
        br#"{"k":"std"}"#,
        Some("dlv-persist-std-1"),
    );

    let gh_body = br#"{"k":"gh"}"#;
    let mut gh_headers = BTreeMap::new();
    gh_headers.insert(
        "X-Hub-Signature-256".to_owned(),
        compute_github_signature(&gh_secret, gh_body),
    );
    gh_headers.insert("X-GitHub-Delivery".to_owned(), "gh-persist-1".to_owned());
    let gh_req = InboundWebhookRequest::new("wh-persist-gh", gh_headers, gh_body.to_vec());

    let slack_body = br#"{"k":"slack"}"#;
    let mut slack_headers = BTreeMap::new();
    slack_headers.insert("X-Slack-Request-Timestamp".to_owned(), ts.to_owned());
    slack_headers.insert(
        "X-Slack-Signature".to_owned(),
        compute_slack_signature(&slack_secret, ts, slack_body),
    );
    let slack_req =
        InboundWebhookRequest::new("wh-persist-slack", slack_headers, slack_body.to_vec());

    // First run: register all three schemes, accept std + gh, hold slack.
    {
        let gw = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
            .expect("open webhook sqlite");
        gw.register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-persist-std"),
            std_secret.clone(),
        ))
        .expect("register std");
        gw.register_endpoint(WebhookEndpoint::github("wh-persist-gh", gh_secret.clone()))
            .expect("register gh");
        gw.register_endpoint(WebhookEndpoint::slack(
            "wh-persist-slack",
            slack_secret.clone(),
        ))
        .expect("register slack");
        gw.set_held("wh-persist-slack", true).expect("hold slack");

        assert_eq!(
            gw.verify_delivery(&std_req).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
        assert_eq!(
            gw.verify_delivery(&gh_req).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
        assert_eq!(
            gw.verify_delivery(&slack_req).unwrap().verdict,
            WebhookIngressVerdict::RejectedHold
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "webhook sqlite DB must be 0600, got {:o}",
            mode
        );
    }

    // Second run (restart): endpoints, schemes, held state, and replay nonces all survive!
    let reopened = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
        .expect("reopen webhook sqlite");
    assert_eq!(
        reopened.get_scheme("wh-persist-std"),
        Some(WebhookAuthScheme::Standard)
    );
    assert_eq!(
        reopened.get_scheme("wh-persist-gh"),
        Some(WebhookAuthScheme::GitHub)
    );
    assert_eq!(
        reopened.get_scheme("wh-persist-slack"),
        Some(WebhookAuthScheme::Slack)
    );
    assert!(reopened.get_config("wh-persist-slack").unwrap().held);

    // Replaying previously accepted deliveries MUST still be rejected after restart!
    assert_eq!(
        reopened.verify_delivery(&std_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    assert_eq!(
        reopened.verify_delivery(&gh_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    // Held Slack endpoint remains held after restart; unholding lets it succeed.
    assert_eq!(
        reopened.verify_delivery(&slack_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedHold
    );
    reopened
        .set_held("wh-persist-slack", false)
        .expect("unhold slack");
    assert_eq!(
        reopened.verify_delivery(&slack_req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_github_replay_retained_for_72_hours_across_sqlite_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gateway").join("github_replay.sqlite");
    let clock = FakeClock::new(1_764_624_000_000);
    let secret = WebhookSecret::new(b"gh_72h_replay_secret").expect("secret");
    let body = br#"{"action":"synchronize","number":42}"#;
    let mut headers = BTreeMap::new();
    headers.insert(
        "X-Hub-Signature-256".to_owned(),
        compute_github_signature(&secret, body),
    );
    headers.insert("X-GitHub-Delivery".to_owned(), "gh-dlv-72h-1".to_owned());
    let req = InboundWebhookRequest::new("wh-gh-72h", headers, body.to_vec());

    {
        let gw = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
            .expect("open sqlite");
        gw.register_endpoint(WebhookEndpoint::github("wh-gh-72h", secret.clone()))
            .expect("register gh");
        assert_eq!(
            gw.verify_delivery(&req).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
    }

    // Advance 1 hour (well past the 300s default replay_window_secs) and reopen SQLite.
    clock.advance_ms(3_600 * 1000);
    {
        let reopened = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
            .expect("reopen after 1h");
        assert_eq!(
            reopened.verify_delivery(&req).unwrap().verdict,
            WebhookIngressVerdict::RejectedReplay
        );
    }

    // Still rejected at 71h 59m 59s.
    clock.advance_ms((GITHUB_REPLAY_RETENTION_SECS - 3_600 - 1) * 1000);
    {
        let reopened = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
            .expect("reopen before 72h expiry");
        assert_eq!(
            reopened.verify_delivery(&req).unwrap().verdict,
            WebhookIngressVerdict::RejectedReplay
        );
    }

    // At >= 72 hours, the replay entry expires.
    clock.advance_ms(1_000);
    let after_72h = WebhookIngressGateway::open_sqlite_with_clock(&db_path, clock.clock_fn())
        .expect("reopen after 72h");
    assert_eq!(
        after_72h.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_concurrent_verify_redact_and_approval_values_never_deadlock() {
    let clock = FakeClock::new(1_764_624_000_000);
    let approval_values = Arc::new(ApprovalValues::default());
    let secret_str = "CONCURRENT_WH_SECRET_CANARY_8821";
    let secret = WebhookSecret::new(secret_str.as_bytes()).expect("secret");
    let gateway = Arc::new(
        WebhookIngressGateway::with_clock(clock.clock_fn())
            .with_approval_values(Arc::clone(&approval_values)),
    );
    let mut cfg = default_webhook_config("wh-concurrent");
    cfg.rate_limit_per_minute = 10_000;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let iterations = 200;
    let gw1 = Arc::clone(&gateway);
    let sec1 = secret.clone();
    let t_verify = std::thread::spawn(move || {
        for i in 0..iterations {
            let req = make_signed_webhook_request(
                "wh-concurrent",
                &sec1,
                "1764624000",
                format!(r#"{{"i":{i}}}"#).as_bytes(),
                Some(&format!("dlv-conc-{i}")),
            );
            let decision = gw1.verify_delivery(&req).expect("verify");
            assert_eq!(decision.verdict, WebhookIngressVerdict::Accepted);
        }
    });

    let gw2 = Arc::clone(&gateway);
    let t_redact = std::thread::spawn(move || {
        for i in 0..iterations {
            let text = gw2.redact_text(&format!("iter={i} sec={secret_str}"));
            assert!(!text.contains(secret_str));
        }
    });

    let av3 = Arc::clone(&approval_values);
    let t_register = std::thread::spawn(move || {
        for i in 0..iterations {
            let canary = format!("CONC_APPROVAL_CANARY_{i:04}_XYZ");
            let guard = av3.register(&canary).expect("register canary");
            std::thread::yield_now();
            drop(guard);
        }
    });

    t_verify.join().expect("verify thread panicked");
    t_redact.join().expect("redact thread panicked");
    t_register.join().expect("register thread panicked");
}

#[test]
fn gateway_store_enables_full_sync_secure_delete_and_preserves_memory_on_storage_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gateway").join("hardened.sqlite");
    let clock = FakeClock::new(1_764_624_000_000);
    let store = Arc::new(GatewayStore::open(&db_path).expect("open store"));

    // F7: PRAGMA synchronous = FULL (2) and PRAGMA secure_delete = ON (1).
    assert_eq!(store.query_pragma_i64_for_test("synchronous"), 2);
    assert_eq!(store.query_pragma_i64_for_test("secure_delete"), 1);

    let key = test_signing_key(0xCD);
    let thread_id = ThreadId::from("thr-err-sync");
    let share_svc = GuestShareService::with_store(key, clock.clock_fn(), Arc::clone(&store))
        .expect("share service");
    let (tok, _) = share_svc
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue");

    let gw = WebhookIngressGateway::with_store(clock.clock_fn(), Arc::clone(&store))
        .expect("webhook gateway");
    let secret = WebhookSecret::new(b"err_sync_secret").expect("secret");
    gw.register_endpoint(WebhookEndpoint::new(
        default_webhook_config("wh-err-sync"),
        secret,
    ))
    .expect("register");

    // Simulate a SQLite failure on subsequent mutations by dropping the tables externally.
    {
        let raw = rusqlite::Connection::open(&db_path).expect("raw sqlite open");
        raw.execute_batch(
            "DROP TABLE guest_shares; DROP TABLE webhook_replay_nonces; DROP TABLE webhook_endpoints;",
        )
        .expect("drop tables");
    }

    // F4: revoke_for_thread must fail with Storage error WITHOUT mutating in-memory shares.
    assert!(matches!(
        share_svc.revoke_for_thread(&thread_id),
        Err(ShareLinkError::Storage(_))
    ));
    assert!(
        share_svc.verify(tok.as_str(), &thread_id).is_ok(),
        "failed SQLite revoke_for_thread must not mutate in-memory share state"
    );

    // F4: remove_endpoint must fail with Storage error WITHOUT removing in-memory endpoint.
    assert!(matches!(
        gw.remove_endpoint("wh-err-sync"),
        Err(WebhookGatewayError::Storage(_))
    ));
    assert!(
        gw.get_config("wh-err-sync").is_some(),
        "failed SQLite remove_endpoint must not remove in-memory endpoint"
    );
}
