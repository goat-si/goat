//! B-05: app event routines through the host: gateway email and GitHub deliveries, the drain
//! loop, the pre-run permission check and crash reconciliation.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{
    AppEventAttemptOutcome as O, AppEventCatalogItem, AppEventProvider, AppEventSourceConfig,
    AppEventTransport, LogEvent, ThreadId,
};
use goat2_host_ports::scheduled_tasks::app_events::AppEventCatalogSource;

use crate::api::WsHost as _;
use crate::gateway::store::PendingWebhook;
use crate::runner::ServiceRunnerTestExt as _;
use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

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

async fn user_thread(host: &crate::core::Host, key: &str) -> ThreadId {
    host.command(goat2_contracts::ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        kind: goat2_contracts::ThreadKind::User,
        title: Some("Routine target".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-astra".into(),
            options: None,
        }),
        runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

struct FakeCatalog {
    verified: bool,
    items: Vec<AppEventCatalogItem>,
}

impl AppEventCatalogSource for FakeCatalog {
    fn catalog(&self) -> Vec<AppEventCatalogItem> {
        self.items.clone()
    }
    fn delivery_signature_verified(&self, _delivery_id: &str) -> Result<bool, String> {
        Ok(self.verified)
    }
}

fn catalog_item(provider: AppEventProvider, id: &str) -> AppEventCatalogItem {
    AppEventCatalogItem {
        provider,
        connection_id: id.into(),
        account_id: None,
        label: id.into(),
        event_types: vec!["*".into()],
        transport: AppEventTransport::Push,
        available: true,
        unavailable_reason: None,
    }
}

fn install(host: &crate::core::Host, verified: bool, items: Vec<AppEventCatalogItem>) {
    host.scheduled_tasks()
        .install_app_event_catalog(Arc::new(FakeCatalog { verified, items }));
}

async fn create(
    host: &crate::core::Host,
    provider: AppEventProvider,
    connection: &str,
    config: AppEventSourceConfig,
) -> String {
    let thread = user_thread(host, connection).await;
    host.scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "App event routine".into(),
            prompt: "Triage the event".into(),
            enabled: true,
            schedule: StoredSchedule::AppEvent {
                provider,
                connection_id: connection.into(),
                account_id: None,
                event_type: "*".into(),
                config,
                filters: None,
                coalesce_window_seconds: None,
                same_conversation: false,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            bound_thread_id: Some(thread.as_str().to_owned()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
}

fn email_delivery(id: &str, endpoint: &str, sender: &str, auth_verified: bool) -> PendingWebhook {
    let body = serde_json::json!({
        "messageId": format!("<{id}@mail.example>"), "from": sender, "to": ["bot@example.com"],
        "subject": "Server down", "textBody": "The API returns 502.", "authVerified": auth_verified
    });
    PendingWebhook {
        delivery_id: id.into(),
        webhook_id: endpoint.into(),
        body: body.to_string().into_bytes(),
        headers: BTreeMap::from([
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-goat-trigger".to_owned(), "email".to_owned()),
        ]),
        path: format!("/v1/hooks/{endpoint}"),
        query: String::new(),
        received_at_ms: 1_000,
    }
}

fn strict_email() -> AppEventSourceConfig {
    AppEventSourceConfig {
        allowed_senders: Some(vec!["@example.com".into()]),
        require_verified_auth: Some(true),
        ..Default::default()
    }
}

fn attempts(host: &crate::core::Host, id: &str) -> Vec<(O, Option<String>)> {
    host.scheduled_tasks()
        .store()
        .lock()
        .unwrap()
        .list_app_event_attempts(id, 200)
        .unwrap()
        .into_iter()
        .map(|a| (a.outcome, a.reason))
        .collect()
}

fn firings(host: &crate::core::Host, id: &str) -> Vec<(String, Option<String>)> {
    let task = host.scheduled_tasks().get_task(id).unwrap().unwrap();
    task.recent_runs
        .iter()
        .map(|r| (r.firing_id.clone(), r.thread_id.clone()))
        .collect()
}

/// Red first: before B-05 a delivery to an endpoint that is not a webhook routine was refused as
/// an orphan, so no email routine ever ran.
#[tokio::test]
async fn an_email_delivery_to_a_relay_endpoint_runs_the_app_event_routine_inside_a_frame() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        true,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    runner
        .accept_webhook(
            &host,
            &email_delivery("d1", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    assert_eq!(attempts(&host, &id), [(O::Started, None)]);
    runner.drain_once(&host, "epoch-1").await;
    let runs = firings(&host, &id);
    assert_eq!(runs.len(), 1, "one run for one email");
    assert!(runs[0].0.starts_with("appev-"));
    let task = host.scheduled_tasks().get_task(&id).unwrap().unwrap();
    assert_eq!(
        task.recent_runs[0].dispatch_status, "accepted",
        "{:?}",
        task.recent_runs
    );
    let thread = ThreadId::new(runs[0].1.clone().expect("run thread"));
    let lines = host.store().read_after(&thread, 0).unwrap();
    let text = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(input) if input.client_request_id == runs[0].0 => {
                Some(input.text.clone())
            }
            _ => None,
        })
        .expect("framed input admitted");
    assert!(text.starts_with("Triage the event"));
    assert!(text.contains("[UNTRUSTED_APP_EVENT nonce="));
    assert!(text.contains("The API returns 502."));
    // The same email again is a duplicate and starts nothing.
    let mut again = email_delivery("d1", "relay-1", "ops@example.com", true);
    again.delivery_id = "d1-redelivered".into();
    runner.accept_webhook(&host, &again).await.unwrap();
    assert_eq!(attempts(&host, &id)[0].0, O::Duplicate);
    host.shutdown().await;
}

#[tokio::test]
async fn an_app_event_routine_past_its_end_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let relay = catalog_item(AppEventProvider::Email, "relay-1");
    install(&host, true, vec![relay]);
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    let email = |id: &str| email_delivery(id, "relay-1", "ops@example.com", true);
    // One email is waiting when the end comes, another arrives after it.
    runner.accept_webhook(&host, &email("d1")).await.unwrap();
    {
        let mut store = host.scheduled_tasks().store().lock().unwrap();
        let mut task = store.get_task(&id).unwrap().unwrap();
        task.expires_at_ms = Some(1);
        store.update_task(&task).unwrap();
    }
    let _ = runner.accept_webhook(&host, &email("d2")).await;
    runner.drain_once(&host, "epoch-1").await;
    let task = host.scheduled_tasks().get_task(&id).unwrap().unwrap();
    assert_eq!(task.run_count, 0, "{:?}", task.recent_runs);
    host.shutdown().await;
}

#[tokio::test]
async fn an_unsigned_endpoint_cannot_assert_sender_verification_in_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        false,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    host.scheduled_tasks()
        .runner()
        .accept_webhook(
            &host,
            &email_delivery("d2", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    assert_eq!(
        attempts(&host, &id),
        [(O::Rejected, Some("unverified_auth".into()))]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_routine_turned_off_before_its_batch_runs_is_rejected_without_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        true,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    runner
        .accept_webhook(
            &host,
            &email_delivery("d3", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    let mut task = host.scheduled_tasks().get_task(&id).unwrap().unwrap();
    task.enabled = false;
    host.scheduled_tasks()
        .store()
        .lock()
        .unwrap()
        .update_task(&task)
        .unwrap();
    runner.drain_once(&host, "epoch-1").await;
    assert!(firings(&host, &id).is_empty());
    assert_eq!(
        attempts(&host, &id)[0],
        (O::Rejected, Some("permission_revoked_before_run".into()))
    );

    // A connection the host no longer offers is refused the same way.
    let other = create(&host, AppEventProvider::Email, "relay-gone", strict_email()).await;
    runner
        .accept_webhook(
            &host,
            &email_delivery("d4", "relay-gone", "ops@example.com", true),
        )
        .await
        .unwrap();
    runner.drain_once(&host, "epoch-1").await;
    assert!(firings(&host, &other).is_empty());
    assert_eq!(
        attempts(&host, &other)[0].1.as_deref(),
        Some("permission_revoked_before_run")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_batch_left_by_a_stopped_process_runs_once_and_never_twice() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        true,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    runner
        .accept_webhook(
            &host,
            &email_delivery("d5", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    // The previous process claimed the batch and stopped before running it.
    let svc = host.scheduled_tasks();
    assert_eq!(
        svc.store()
            .lock()
            .unwrap()
            .claim_due_app_event_batches(i64::MAX, "old", 16)
            .unwrap()
            .len(),
        1
    );
    let orphans = svc
        .store()
        .lock()
        .unwrap()
        .take_orphaned_app_event_batches("new")
        .unwrap();
    assert_eq!(orphans.len(), 1);
    let batch = orphans[0].clone();
    runner.reconcile_batch(&host, batch.clone()).await;
    assert_eq!(firings(&host, &id).len(), 1);
    // Reconciling the same batch again finds the recorded firing and does not run it again.
    runner.reconcile_batch(&host, batch).await;
    assert_eq!(firings(&host, &id).len(), 1);
    host.shutdown().await;
}

#[test]
fn github_push_deliveries_carry_event_repository_and_branch_and_raw_mail_is_never_verified() {
    let push = PendingWebhook {
        delivery_id: "g1".into(),
        webhook_id: "gh-1".into(),
        body: serde_json::json!({
            "ref": "refs/heads/main", "repository": {"full_name": "acme/api"},
            "sender": {"login": "octo"}, "head_commit": {"message": "Fix login"}
        })
        .to_string()
        .into_bytes(),
        headers: BTreeMap::from([
            ("x-github-event".to_owned(), "push".to_owned()),
            ("x-github-delivery".to_owned(), "abc-123".to_owned()),
        ]),
        path: String::new(),
        query: String::new(),
        received_at_ms: 5,
    };
    let ev = crate::app_events::gateway_envelope(&push, true).unwrap();
    assert_eq!(ev.provider, AppEventProvider::Github);
    assert_eq!(ev.event_type, "push");
    assert_eq!(ev.dedup_key, "github:gh-1:abc-123");
    assert_eq!(ev.payload["repository"], "acme/api");
    assert_eq!(ev.payload["branch"], "main");
    assert!(ev.text.contains("Fix login"));

    let raw = PendingWebhook {
        delivery_id: "m1".into(),
        webhook_id: "relay-1".into(),
        body: b"From: ops@example.com\r\nTo: bot@example.com\r\nSubject: hi\r\n\r\nbody".to_vec(),
        headers: BTreeMap::from([("content-type".to_owned(), "message/rfc822".to_owned())]),
        path: String::new(),
        query: String::new(),
        received_at_ms: 5,
    };
    let ev = crate::app_events::gateway_envelope(&raw, true).unwrap();
    assert_eq!(ev.payload["authVerified"], false);
}

#[tokio::test]
async fn admin_endpoints_without_app_event_listeners_still_fail_as_orphans() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let runner = host.scheduled_tasks().runner();
    assert!(
        !runner
            .accept_app_event_delivery(&email_delivery("d6", "nobody", "ops@example.com", true))
            .unwrap()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn events_admitted_under_an_older_trigger_do_not_run_after_it_changes() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        true,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    runner
        .accept_webhook(
            &host,
            &email_delivery("d7", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    let mut task = host.scheduled_tasks().get_task(&id).unwrap().unwrap();
    if let StoredSchedule::AppEvent { config, .. } = &mut task.schedule {
        config.subject_contains = Some("invoice".into());
    }
    host.scheduled_tasks()
        .store()
        .lock()
        .unwrap()
        .update_task(&task)
        .unwrap();
    runner.drain_once(&host, "epoch-1").await;
    assert!(firings(&host, &id).is_empty());
    assert_eq!(
        attempts(&host, &id)[0],
        (O::Rejected, Some("routine_changed_before_run".into()))
    );
    host.shutdown().await;
}

#[tokio::test]
async fn email_batches_wait_for_the_gateway_instead_of_being_refused() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let svc = host.scheduled_tasks();
    // The real host catalog before the gateway opened: it cannot list endpoints yet.
    svc.install_app_event_catalog(Arc::new(crate::app_events::HostAppEventCatalog::new(&host)));
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let mut ev = crate::app_events::gateway_envelope(
        &email_delivery("d8", "relay-1", "ops@example.com", true),
        true,
    )
    .unwrap();
    ev.received_at_ms = 1;
    svc.admit_app_event(ev, None).unwrap();
    let runner = svc.runner();
    runner.drain_once(&host, "epoch-1").await;
    assert!(firings(&host, &id).is_empty());
    // Only the admission is recorded: no refusal, and the batch is kept for later.
    assert_eq!(attempts(&host, &id), [(O::Started, None)]);
    assert!(
        svc.store()
            .lock()
            .unwrap()
            .earliest_app_event_due()
            .unwrap()
            .is_some()
    );
    host.shutdown().await;
}

/// Signature proof is read per delivery: only deliveries listed in `signed` carry it.
struct ProofCatalog {
    signed: Vec<String>,
    items: Vec<AppEventCatalogItem>,
}

impl AppEventCatalogSource for ProofCatalog {
    fn catalog(&self) -> Vec<AppEventCatalogItem> {
        self.items.clone()
    }
    fn delivery_signature_verified(&self, delivery_id: &str) -> Result<bool, String> {
        Ok(self.signed.iter().any(|d| d == delivery_id))
    }
}

fn github_delivery(id: &str, endpoint: &str) -> PendingWebhook {
    PendingWebhook {
        delivery_id: id.into(),
        webhook_id: endpoint.into(),
        body: serde_json::json!({
            "ref": "refs/heads/main", "repository": {"full_name": "acme/api"},
            "sender": {"login": "octo"}, "head_commit": {"message": "Fix login"}
        })
        .to_string()
        .into_bytes(),
        headers: BTreeMap::from([
            ("x-github-event".to_owned(), "push".to_owned()),
            ("x-github-delivery".to_owned(), format!("gh-{id}")),
        ]),
        path: format!("/v1/hooks/{endpoint}"),
        query: String::new(),
        received_at_ms: 1_000,
    }
}

/// Red first: a live GitHub delivery without signature proof was recorded as started and queued
/// next to the signed one.
#[tokio::test]
async fn a_live_github_delivery_without_signature_proof_is_rejected_and_never_queued() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let svc = host.scheduled_tasks();
    svc.install_app_event_catalog(Arc::new(ProofCatalog {
        signed: vec!["signed".into()],
        items: vec![catalog_item(AppEventProvider::Github, "gh-1")],
    }));
    let id = create(
        &host,
        AppEventProvider::Github,
        "gh-1",
        AppEventSourceConfig::default(),
    )
    .await;
    let runner = svc.runner();
    runner
        .accept_webhook(&host, &github_delivery("unsigned", "gh-1"))
        .await
        .unwrap();
    assert_eq!(
        attempts(&host, &id),
        [(O::Rejected, Some("signature_unverified".into()))]
    );
    assert!(
        svc.store()
            .lock()
            .unwrap()
            .earliest_app_event_due()
            .unwrap()
            .is_none(),
        "an unsigned delivery must not be queued"
    );
    // The signed control is admitted.
    runner
        .accept_webhook(&host, &github_delivery("signed", "gh-1"))
        .await
        .unwrap();
    assert_eq!(attempts(&host, &id)[0], (O::Started, None));
    runner.drain_once(&host, "epoch-1").await;
    assert_eq!(
        firings(&host, &id).len(),
        1,
        "only the signed delivery runs"
    );
    // The owner's synthetic test event stays available for GitHub routines.
    host.command(goat2_contracts::ClientFrame::TestAppEventTask {
        req_id: "req-test".into(),
        client_request_id: "cid-test".into(),
        scheduled_task_id: id.clone(),
        text: None,
    })
    .await
    .unwrap();
    let after = attempts(&host, &id);
    assert_eq!(
        after.len(),
        3,
        "the test event adds its own attempt: {after:?}"
    );
    assert_eq!(after[0], (O::Started, None));
    host.shutdown().await;
}

/// Red first: every gateway endpoint was listed as a GitHub connection, including token-only ones
/// whose deliveries carry no signature.
#[tokio::test]
async fn only_github_signed_endpoints_are_listed_as_github_connections() {
    use crate::gateway::webhooks::{WebhookAuthScheme, WebhookEndpoint, WebhookSecret};
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let secrets =
        goat2_host_core::secrets::FileSecretStore::open(dir.path().join("catalog-secrets"))
            .unwrap();
    let gateway = Arc::new(
        crate::gateway::store::GatewayStore::open_with_secrets(
            dir.path().join("catalog-gateway.sqlite"),
            secrets,
        )
        .unwrap(),
    );
    let secret = || WebhookSecret::new(b"a-long-enough-test-secret".to_vec()).unwrap();
    for endpoint in [
        WebhookEndpoint::github("gh-signed", secret()),
        WebhookEndpoint::bearer_or_path_secret("token-only", secret()),
        WebhookEndpoint::new(
            WebhookEndpoint::github("standard-hmac", secret()).config,
            secret(),
        )
        .with_scheme(WebhookAuthScheme::Standard),
    ] {
        gateway.upsert_webhook_endpoint(&endpoint).unwrap();
    }
    let catalog = crate::app_events::HostAppEventCatalog::new(&host);
    catalog.attach_gateway(gateway);
    let items = catalog.catalog();
    let ids = |provider: AppEventProvider| {
        let mut ids: Vec<String> = items
            .iter()
            .filter(|i| i.provider == provider)
            .map(|i| i.connection_id.clone())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(AppEventProvider::Github), ["gh-signed"]);
    assert_eq!(
        ids(AppEventProvider::Email),
        ["gh-signed", "standard-hmac", "token-only"]
    );
    host.shutdown().await;
}

/// Red first: admin registration always built a Standard endpoint, so after the catalog lists only
/// GitHub-signed endpoints no production endpoint could feed a GitHub routine.
#[tokio::test]
async fn a_github_endpoint_registered_over_http_runs_a_github_routine_from_a_signed_delivery() {
    use crate::gateway::webhooks::{WebhookEndpoint, WebhookSecret, compute_webhook_signature};
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    let svc = host.scheduled_tasks();
    let catalog = Arc::new(crate::app_events::HostAppEventCatalog::new(&host));
    svc.install_app_event_catalog(catalog.clone());
    let (router, gateway) = crate::gateway::production(&host, "test-token".into()).unwrap();
    catalog.attach_gateway(gateway.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let client = reqwest::Client::new();
    let secret = WebhookSecret::new(b"github-app-secret".to_vec()).unwrap();
    // The caller's config is a Standard one; the scheme picks GitHub's header and prefix.
    let mut cfg = WebhookEndpoint::new(
        WebhookEndpoint::github("gh-http", secret.clone()).config,
        secret.clone(),
    )
    .config;
    cfg.signature_header = "X-Webhook-Signature".into();
    cfg.signature_prefix = None;
    let registered = client
        .post(format!("{base}/api/gateway/webhooks"))
        .bearer_auth("test-token")
        .json(&serde_json::json!({
            "config": cfg, "secret": "github-app-secret", "scheme": "github"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(registered.status(), 204);
    assert!(
        svc.app_event_catalog()
            .iter()
            .any(|i| i.provider == AppEventProvider::Github && i.connection_id == "gh-http"),
        "the GitHub endpoint is offered to GitHub routines"
    );
    let id = create(
        &host,
        AppEventProvider::Github,
        "gh-http",
        AppEventSourceConfig::default(),
    )
    .await;
    let body = serde_json::json!({
        "ref": "refs/heads/main", "repository": {"full_name": "acme/api"},
        "sender": {"login": "octo"}, "head_commit": {"message": "Fix login"}
    })
    .to_string();
    let signature = compute_webhook_signature(
        &secret,
        None,
        body.as_bytes(),
        goat2_contracts::WebhookSignatureEncoding::Hex,
        Some("sha256="),
    );
    let deliver = |delivery: &'static str, signature: String| {
        client
            .post(format!("{base}/v1/hooks/gh-http"))
            .header("X-Hub-Signature-256", signature)
            .header("X-GitHub-Event", "push")
            .header("X-GitHub-Delivery", delivery)
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
    };
    assert_eq!(
        deliver("bad-1", "sha256=00".into()).await.unwrap().status(),
        401
    );
    assert_eq!(deliver("ok-1", signature).await.unwrap().status(), 200);
    let runner = svc.runner();
    for delivery in gateway.pending_webhooks(64).unwrap() {
        runner.accept_webhook(&host, &delivery).await.unwrap();
        gateway.complete_webhook(&delivery.delivery_id).unwrap();
    }
    assert_eq!(attempts(&host, &id), [(O::Started, None)]);
    runner.drain_once(&host, "epoch-1").await;
    assert_eq!(
        firings(&host, &id).len(),
        1,
        "one run for one signed delivery"
    );
    server.abort();
    host.shutdown().await;
}

/// Red first: an unreadable routing made the drain retry while it still held the store lock, so
/// the scheduler deadlocked. The batch must be kept for a later retry instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_routing_keeps_the_batch_without_locking_up_the_drain() {
    let dir = tempfile::tempdir().unwrap();
    let host = host_in(dir.path()).await;
    install(
        &host,
        true,
        vec![catalog_item(AppEventProvider::Email, "relay-1")],
    );
    let id = create(&host, AppEventProvider::Email, "relay-1", strict_email()).await;
    let runner = host.scheduled_tasks().runner();
    runner
        .accept_webhook(
            &host,
            &email_delivery("d9", "relay-1", "ops@example.com", true),
        )
        .await
        .unwrap();
    rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite"))
        .unwrap()
        .execute(
            "UPDATE scheduled_tasks SET webhook_routing_json = '{not json' WHERE id = ?1",
            [&id],
        )
        .unwrap();
    let drained = {
        let host = host.clone();
        tokio::spawn(async move { runner.drain_once(&host, "epoch-1").await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), drained)
        .await
        .expect("the drain finished instead of deadlocking")
        .unwrap();
    assert!(firings(&host, &id).is_empty());
    assert_eq!(attempts(&host, &id), [(O::Started, None)]);
    assert!(
        host.scheduled_tasks()
            .store()
            .lock()
            .unwrap()
            .earliest_app_event_due()
            .unwrap()
            .is_some(),
        "the batch is kept for a retry"
    );
    host.shutdown().await;
}
