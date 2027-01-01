//! Scheduler runtime for the webhook semantic filter and the 0-LLM post delivery (B-06).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{
    BotRole, ClientFrame, LogEvent, ModelSelection, NotificationSource, NotifyKind, RuntimeMode,
    ThreadId,
};
use goat2_host_ports::scheduled_tasks::semantic_filter::{
    ClassificationRequest, ClassificationVerdict, ClassifierError, EventClassifier,
};
use goat2_host_ports::scheduled_tasks::webhook_template;

use crate::api::WsHost as _;
use crate::core::Host;
use crate::runner::ServiceRunnerTestExt as _;
use crate::scheduled_tasks::{
    CreateTaskRequest, ScheduleError, StoredNotificationPolicy, StoredSchedule,
    StoredSemanticFilter, StoredWebhookDeliveryMode, StoredWebhookFilter, StoredWebhookFilterOp,
    StoredWebhookRouting, WebhookDeliveryRecord,
};
use crate::tests::{open_test_host, start_target};

struct ScriptedClassifier {
    calls: Arc<AtomicUsize>,
    outcome: Result<ClassificationVerdict, ClassifierError>,
}

#[async_trait]
impl EventClassifier for ScriptedClassifier {
    async fn classify(
        &self,
        _request: &ClassificationRequest,
    ) -> Result<ClassificationVerdict, ClassifierError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.outcome.clone()
    }
}

fn verdict(matches: bool, confidence: f64) -> ClassificationVerdict {
    ClassificationVerdict {
        matches,
        confidence,
        reason: "because".into(),
    }
}

fn install(
    host: &Host,
    outcome: Result<ClassificationVerdict, ClassifierError>,
) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    host.scheduled_tasks()
        .set_event_classifier(Arc::new(ScriptedClassifier {
            calls: Arc::clone(&calls),
            outcome,
        }));
    calls
}

async fn open_host() -> (tempfile::TempDir, Host) {
    let (dir, host, _) = open_test_host(true).await;
    (dir, host)
}

async fn start_thread(host: &Host, key: &str, cwd: &str) -> ThreadId {
    start_target(
        host,
        key,
        format!("Target {key}"),
        RuntimeMode::FullAccess,
        cwd,
    )
    .await
}

fn webhook_schedule(filters: Option<Vec<StoredWebhookFilter>>) -> StoredSchedule {
    StoredSchedule::Webhook {
        signature: None,
        max_delivery_age_minutes: None,
        dedupe: None,
        filters,
        allow_checks_without_pull_request: None,
        capture_mode: None,
    }
}

fn semantic(instruction: &str, min_confidence: f64) -> StoredWebhookRouting {
    StoredWebhookRouting {
        semantic_filter: Some(StoredSemanticFilter {
            instruction: instruction.into(),
            min_confidence,
        }),
        delivery_mode: StoredWebhookDeliveryMode::Run,
    }
}

fn post_routing() -> StoredWebhookRouting {
    StoredWebhookRouting {
        semantic_filter: None,
        delivery_mode: StoredWebhookDeliveryMode::Post,
    }
}

fn delivery(task_id: &str, id: &str, body: &str) -> crate::gateway::store::PendingWebhook {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".into(), "application/json".into());
    headers.insert("authorization".into(), "Bearer raw-secret".into());
    crate::gateway::store::PendingWebhook {
        delivery_id: id.into(),
        webhook_id: task_id.into(),
        body: body.as_bytes().to_vec(),
        headers,
        path: format!("/v1/hooks/{task_id}"),
        query: "token=raw-query-secret&env=prod".into(),
        received_at_ms: 1_700_000_000_000,
    }
}

async fn accept(host: &Host, pending: &crate::gateway::store::PendingWebhook) {
    host.scheduled_tasks()
        .accept_webhook(host, pending)
        .await
        .unwrap();
}

fn pending_record(task_id: &str, id: &str) -> WebhookDeliveryRecord {
    WebhookDeliveryRecord {
        id: id.into(),
        task_id: task_id.into(),
        received_at_ms: 1_700_000_000_000,
        method: "POST".into(),
        content_type: None,
        body_bytes: 2,
        outcome: "pending".into(),
        signature_verified: true,
        pending_window: Some(true),
        firing_accepted: Some(false),
        missing_fields: Vec::new(),
        error: None,
        request: None,
    }
}

fn create_task(
    host: &Host,
    title: &str,
    prompt: &str,
    bound: Option<&str>,
    schedule: StoredSchedule,
    routing: Option<StoredWebhookRouting>,
    cwd: &str,
) -> String {
    host.scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: title.into(),
            prompt: prompt.into(),
            enabled: true,
            bound_thread_id: bound.map(str::to_owned),
            schedule,
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.to_owned()),
            webhook_routing: routing,
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
}

fn delivery_row(
    host: &Host,
    task_id: &str,
    id: &str,
) -> crate::scheduled_tasks::WebhookDeliveryView {
    host.scheduled_tasks()
        .list_deliveries(task_id, None)
        .unwrap()
        .into_iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("delivery {id} was not recorded"))
}

fn admits_input(host: &Host, thread: &ThreadId) -> Vec<(String, String)> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(input) => {
                Some((input.client_request_id.clone(), input.text.clone()))
            }
            _ => None,
        })
        .collect()
}

fn run_started(host: &Host, thread: &ThreadId) -> usize {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .iter()
        .filter(|line| matches!(line.event, LogEvent::RunStarted(_)))
        .count()
}

#[tokio::test]
async fn semantic_filter_rejects_without_a_run() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "reject", &cwd).await;
    let task_id = create_task(
        &host,
        "Semantic reject",
        "Check {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(semantic("a failed production deploy", 0.7)),
        &cwd,
    );
    let seq = host.store().last_seq(&thread).unwrap_or(0);

    let missed = install(&host, Ok(verdict(false, 1.0)));
    accept(
        &host,
        &delivery(&task_id, "whdel-miss", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(missed.load(Ordering::SeqCst), 1);

    let low = install(&host, Ok(verdict(true, 0.2)));
    accept(
        &host,
        &delivery(&task_id, "whdel-low", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(low.load(Ordering::SeqCst), 1);

    assert_eq!(host.store().last_seq(&thread).unwrap_or(0), seq);
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(run_started(&host, &thread), 0);
    assert!(
        host.store()
            .card(&ThreadId::new("thr-whdel-miss"))
            .is_none()
    );
    assert!(host.store().card(&ThreadId::new("thr-whdel-low")).is_none());
    for id in ["whdel-miss", "whdel-low"] {
        let row = delivery_row(&host, &task_id, id);
        assert_eq!(row.outcome, "filtered", "{id}");
        assert!(
            row.error
                .as_deref()
                .unwrap_or("")
                .contains("semantic filter"),
            "{id} {:?}",
            row.error
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn semantic_filter_pass_dispatches_the_run() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "pass", &cwd).await;
    let task_id = create_task(
        &host,
        "Semantic pass",
        "Check {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(semantic("a failed production deploy", 0.7)),
        &cwd,
    );
    let calls = install(&host, Ok(verdict(true, 0.91)));
    let body = r#"{"status":"deploy-failed"}"#;
    accept(&host, &delivery(&task_id, "whdel-pass", body)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let inputs = admits_input(&host, &thread);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0].0, "whdel-pass");
    assert!(inputs[0].1.contains("deploy-failed"), "{}", inputs[0].1);
    assert!(inputs[0].1.contains("webhook-data-"), "{}", inputs[0].1);
    assert!(!inputs[0].1.contains("raw-secret"), "{}", inputs[0].1);
    assert!(!inputs[0].1.contains("raw-query-secret"), "{}", inputs[0].1);
    let row = delivery_row(&host, &task_id, "whdel-pass");
    assert_eq!(row.outcome, "accepted");
    host.shutdown().await;
}

#[tokio::test]
async fn classifier_error_fails_closed() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "closed", &cwd).await;
    let task_id = create_task(
        &host,
        "Classifier down",
        "Check {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(semantic("a failed production deploy", 0.0)),
        &cwd,
    );
    let seq = host.store().last_seq(&thread).unwrap_or(0);
    let calls = install(&host, Err(ClassifierError::Failed));
    accept(
        &host,
        &delivery(&task_id, "whdel-down", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(host.store().last_seq(&thread).unwrap_or(0), seq);
    let row = delivery_row(&host, &task_id, "whdel-down");
    assert_eq!(row.outcome, "filtered");
    assert!(
        row.error
            .as_deref()
            .unwrap_or("")
            .starts_with("semantic filter unavailable"),
        "{:?}",
        row.error
    );
    host.shutdown().await;
}

#[tokio::test]
async fn json_filter_skips_the_classifier() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "json", &cwd).await;
    let task_id = create_task(
        &host,
        "JSON first",
        "Check {{body.action}}",
        Some(thread.as_str()),
        webhook_schedule(Some(vec![StoredWebhookFilter {
            path: "body.action".into(),
            op: StoredWebhookFilterOp::Equals,
            value: Some(serde_json::json!("opened")),
        }])),
        Some(semantic("a failed production deploy", 0.0)),
        &cwd,
    );
    let calls = install(&host, Ok(verdict(true, 1.0)));
    accept(
        &host,
        &delivery(&task_id, "whdel-json", r#"{"action":"closed"}"#),
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(run_started(&host, &thread), 0);
    let row = delivery_row(&host, &task_id, "whdel-json");
    assert_eq!(row.outcome, "filtered");
    host.shutdown().await;
}

#[tokio::test]
async fn post_mode_notifies_the_bound_thread_and_redacts_credentials() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "post", &cwd).await;
    let prompt = "Status {{body.status}} auth={{headers.authorization}} token={{query.token}}";
    let task_id = create_task(
        &host,
        "Post thread",
        prompt,
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    let pending = delivery(&task_id, "whdel-post", r#"{"status":"shipped-7f3a"}"#);
    let (expected, missing) = webhook_template::render_post(prompt, &pending);
    assert!(missing.is_empty(), "{missing:?}");
    accept(&host, &pending).await;
    let lines = host.store().read_after(&thread, 0).unwrap();
    let notices: Vec<_> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::UserNotified(notice) if notice.kind == NotifyKind::Notice => Some(notice),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].text, expected);
    assert!(notices[0].text.contains("shipped-7f3a"));
    assert!(notices[0].text.contains("[redacted]"));
    assert!(!notices[0].text.contains("raw-secret"));
    assert!(!notices[0].text.contains("raw-query-secret"));
    assert_eq!(notices[0].run_id, None);
    assert!(notices[0].stall.is_none());
    assert_eq!(notices[0].source, Some(NotificationSource::Fixed));
    // The line says it is a webhook's text, so no brief or replay takes it for the bot's words.
    let origin = notices[0].webhook.as_ref().expect("webhook origin");
    assert_eq!(
        (&origin.webhook_id, origin.delivery_id.as_str()),
        (&task_id, "whdel-post")
    );
    assert_eq!(origin.verified_service, None);
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(run_started(&host, &thread), 0);
    let row = delivery_row(&host, &task_id, "whdel-post");
    assert_eq!(row.outcome, "accepted");
    host.shutdown().await;
}

#[tokio::test]
async fn post_mode_replay_posts_once() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "replay", &cwd).await;
    let task_id = create_task(
        &host,
        "Post replay",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    let pending = delivery(&task_id, "whdel-replay", r#"{"status":"once-only"}"#);
    accept(&host, &pending).await;
    accept(&host, &pending).await;
    let notices: Vec<_> = host
        .store()
        .read_after(&thread, 0)
        .unwrap()
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::UserNotified(notice) if notice.text.contains("once-only") => {
                Some(notice.text.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(
        delivery_row(&host, &task_id, "whdel-replay").outcome,
        "accepted"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn post_mode_restart_and_missing_target_do_not_post() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "guard", &cwd).await;
    let seq = host.store().last_seq(&thread).unwrap_or(0);

    let missing_card = create_task(
        &host,
        "Missing card",
        "Status {{body.status}}",
        Some("thr-does-not-exist"),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    accept(
        &host,
        &delivery(&missing_card, "whdel-nocard", r#"{"status":"x"}"#),
    )
    .await;
    let missing = delivery_row(&host, &missing_card, "whdel-nocard");
    assert_eq!(missing.outcome, "dispatch_failed");
    assert_eq!(
        missing.error.as_deref(),
        Some("webhook target is unavailable")
    );

    let unbound = create_task(
        &host,
        "Unbound post",
        "Status {{body.status}}",
        None,
        webhook_schedule(None),
        None,
        &cwd,
    );
    host.scheduled_tasks()
        .store()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .set_webhook_routing(&unbound, Some(&post_routing()))
        .unwrap();
    accept(
        &host,
        &delivery(&unbound, "whdel-unbound", r#"{"status":"x"}"#),
    )
    .await;
    let unbound_row = delivery_row(&host, &unbound, "whdel-unbound");
    assert_eq!(unbound_row.outcome, "dispatch_failed");
    assert_eq!(
        unbound_row.error.as_deref(),
        Some("post delivery needs a bound thread")
    );

    let restart = create_task(
        &host,
        "Restart mid post",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    let record = pending_record(&restart, "whdel-restart");
    {
        let mut store = host
            .scheduled_tasks()
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        store.intake_webhook(&record).unwrap();
        assert!(
            store
                .begin_webhook_post("whdel-restart", &restart, 1)
                .unwrap()
        );
    }
    accept(
        &host,
        &delivery(&restart, "whdel-restart", r#"{"status":"restarted"}"#),
    )
    .await;
    let restarted = delivery_row(&host, &restart, "whdel-restart");
    assert_eq!(restarted.outcome, "dispatch_failed");
    assert_eq!(
        restarted.error.as_deref(),
        Some("host restarted while posting; the post may be missing")
    );
    assert_eq!(host.store().last_seq(&thread).unwrap_or(0), seq);
    host.shutdown().await;
}

/// A classifier double that runs a side effect on the scheduled-task service while "thinking",
/// standing in for an edit or deletion that lands during the model call.
struct MutatingClassifier {
    calls: Arc<AtomicUsize>,
    mutate: Box<dyn Fn() + Send + Sync>,
}

#[async_trait]
impl EventClassifier for MutatingClassifier {
    async fn classify(
        &self,
        _request: &ClassificationRequest,
    ) -> Result<ClassificationVerdict, ClassifierError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        (self.mutate)();
        Ok(verdict(true, 0.99))
    }
}

fn notices(host: &Host, thread: &ThreadId) -> usize {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .iter()
        .filter(
            |line| matches!(&line.event, LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice),
        )
        .count()
}

fn admission(dir: &tempfile::TempDir, delivery_id: &str) -> (String, Option<String>) {
    let db = rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite")).unwrap();
    db.query_row(
        "SELECT state, error FROM webhook_admissions WHERE delivery_id = ?1",
        [delivery_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

#[tokio::test]
async fn task_deleted_while_classifying_never_posts() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "deleted", &cwd).await;
    let routing = StoredWebhookRouting {
        delivery_mode: StoredWebhookDeliveryMode::Post,
        ..semantic("a failed deploy", 0.5)
    };
    let task_id = create_task(
        &host,
        "Deleted mid classify",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(routing),
        &cwd,
    );
    let service = Arc::clone(host.scheduled_tasks());
    let doomed = task_id.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    host.scheduled_tasks()
        .set_event_classifier(Arc::new(MutatingClassifier {
            calls: Arc::clone(&calls),
            mutate: Box::new(move || {
                service.delete_task(&doomed, None).unwrap();
            }),
        }));
    accept(
        &host,
        &delivery(&task_id, "whdel-doomed", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(notices(&host, &thread), 0, "a deleted task never posts");
    assert!(admits_input(&host, &thread).is_empty());
    let (state, error) = admission(&dir, "whdel-doomed");
    assert_eq!(state, "failed");
    assert_eq!(
        error.as_deref(),
        Some("scheduled task was deleted while the event was classified")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn task_edited_while_classifying_is_held_back() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "edited", &cwd).await;
    let routing = StoredWebhookRouting {
        delivery_mode: StoredWebhookDeliveryMode::Post,
        ..semantic("a failed deploy", 0.5)
    };
    let task_id = create_task(
        &host,
        "Edited mid classify",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(routing),
        &cwd,
    );
    let service = Arc::clone(host.scheduled_tasks());
    let edited = task_id.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    host.scheduled_tasks()
        .set_event_classifier(Arc::new(MutatingClassifier {
            calls: Arc::clone(&calls),
            mutate: Box::new(move || {
                // The owner switches the task back to a normal run while the model answers.
                service
                    .update_task(crate::scheduled_tasks::UpdateTaskRequest {
                        id: edited.clone(),
                        webhook_routing: Some(Some(semantic("a failed deploy", 0.5))),
                        ..Default::default()
                    })
                    .unwrap();
            }),
        }));
    accept(
        &host,
        &delivery(&task_id, "whdel-edited", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(notices(&host, &thread), 0);
    assert!(admits_input(&host, &thread).is_empty());
    let row = delivery_row(&host, &task_id, "whdel-edited");
    assert_eq!(row.outcome, "dispatch_failed");
    assert_eq!(
        row.error.as_deref(),
        Some("scheduled task changed while the event was classified")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn prior_admission_is_settled_before_the_classifier_runs() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let task_id = create_task(
        &host,
        "Admitted before restart",
        "Status {{body.status}}",
        None,
        webhook_schedule(None),
        Some(semantic("a failed deploy", 0.5)),
        &cwd,
    );
    let first = install(&host, Ok(verdict(true, 0.9)));
    let pending = delivery(&task_id, "whdel-admitted", r#"{"status":"failed"}"#);
    accept(&host, &pending).await;
    assert_eq!(first.load(Ordering::SeqCst), 1);
    let target = ThreadId::new("thr-whdel-admitted".to_owned());
    assert_eq!(admits_input(&host, &target).len(), 1);

    // The host stopped after the actor admitted the input and before the scheduler recorded it.
    let db = rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite")).unwrap();
    db.execute(
        "UPDATE webhook_admissions SET state = 'pending' WHERE delivery_id = 'whdel-admitted'",
        [],
    )
    .unwrap();
    // Now the classifier would reject the event: it must not even be asked.
    let second = install(&host, Ok(verdict(false, 1.0)));
    accept(&host, &pending).await;
    assert_eq!(second.load(Ordering::SeqCst), 0);
    assert_eq!(admits_input(&host, &target).len(), 1);
    let (state, _) = admission(&dir, "whdel-admitted");
    assert_eq!(state, "accepted");
    host.shutdown().await;
}

#[tokio::test]
async fn post_to_an_archived_thread_is_refused() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "archived", &cwd).await;
    let task_id = create_task(
        &host,
        "Archived target",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    host.command(ClientFrame::ArchiveThread {
        req_id: "r-archive".into(),
        client_request_id: "c-archive".into(),
        thread_id: thread.clone(),
        archived: true,
        machine: None,
    })
    .await
    .unwrap();
    accept(
        &host,
        &delivery(&task_id, "whdel-archived", r#"{"status":"x"}"#),
    )
    .await;
    assert_eq!(notices(&host, &thread), 0);
    let row = delivery_row(&host, &task_id, "whdel-archived");
    assert_eq!(row.outcome, "dispatch_failed");
    assert_eq!(row.error.as_deref(), Some("webhook target is archived"));
    host.shutdown().await;
}

/// #7240: a scheduled run bound to an archived thread is refused and recorded, never run there.
#[tokio::test]
async fn a_firing_never_runs_an_archived_bound_thread() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "archived-bound", &cwd).await;
    let task_id = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Bound".into(),
            prompt: "Check in".into(),
            enabled: true,
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            bound_thread_id: Some(thread.as_str().to_owned()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    host.command(ClientFrame::ArchiveThread {
        req_id: "r-archive-bound".into(),
        client_request_id: "c-archive-bound".into(),
        thread_id: thread.clone(),
        archived: true,
        machine: None,
    })
    .await
    .unwrap();
    let before = host.store().last_seq(&thread);
    let refused = host.scheduled_tasks().run_now(&host, &task_id, None).await;
    let message = refused
        .expect_err("an archived thread takes no firing")
        .to_string();
    assert!(message.contains("archived"), "{message}");
    assert_eq!(
        host.store().last_seq(&thread),
        before,
        "nothing reached the thread"
    );
    let task = host.scheduled_tasks().get_task(&task_id).unwrap().unwrap();
    let last = task.last_run.expect("the skipped firing is recorded");
    assert_eq!(last.error.as_deref(), Some("bound thread is archived"));
    host.shutdown().await;
}

/// Nobody looks at the screen when a schedule or a webhook fires, so its run would wait for the answer to macOS.
#[tokio::test]
async fn only_by_hand_a_routine_starts_a_program_that_macos_asks_about() {
    let (dir, host, fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "asks", &cwd).await;
    let program = dir.path().join("codex");
    fake.set_checked_program(&program);
    let asks = goat2_engine_api::macos_asks::test_support::ask_about(&program);
    let classified = install(&host, Ok(verdict(true, 0.9)));
    let hook = create_task(
        &host,
        "Hook",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        Some(semantic("anything", 0.5)),
        &cwd,
    );
    let tasks = host.scheduled_tasks();
    let hourly = |title: &str, prompt: &str, bound: Option<&ThreadId>| {
        let request = CreateTaskRequest {
            project_id: "default".into(),
            title: title.into(),
            prompt: prompt.into(),
            enabled: true,
            bound_thread_id: bound.map(|id| id.as_str().to_owned()),
            schedule: StoredSchedule::Interval {
                every_ms: 3_600_000,
            },
            creator_model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            ..Default::default()
        };
        tasks.create_task(request).unwrap().scheduled_task_id
    };
    let bots = host.bots_snapshot();
    let bot = bots.iter().find(|bot| bot.role == BotRole::Main).unwrap();
    let team = r#"goat-team-routine/v1
id = "one-step"
name = "One step"
[schedule]
type = "interval"
everyMs = 3600000
[[steps]]
id = "only"
prompt = "Check in"
"#;
    let routines = [
        hourly("New thread", "Check in", None),
        hourly("Bot", "Check in", Some(&bot.session_thread_id)),
        hourly("Team", team, None),
    ];
    let task = |id: &str| tasks.get_task(id).unwrap().unwrap();

    // No check of the providers has run yet, so the first firing waits for it.
    let waits = delivery(&hook, "whdel-asks", r#"{"status":"x"}"#);
    for _ in 0..2 {
        let refused = tasks.accept_webhook(&host, &waits).await.unwrap_err();
        let waiting =
            matches!(&refused, ScheduleError::Conflict(why) if why.contains("macOS asks"));
        assert!(waiting, "{refused:?}");
    }
    assert_eq!(delivery_row(&host, &hook, "whdel-asks").outcome, "pending");
    assert_eq!(classified.load(Ordering::SeqCst), 0);
    let why = task(&hook).last_run.unwrap().error.unwrap();
    assert!(why.contains("macOS asks"), "{why}");
    assert_eq!(task(&hook).recent_runs.len(), 1, "a delivery fails once");
    let due = routines.iter().filter_map(|id| task(id).next_run_at_ms);
    let fired = tasks.fire_due_for_test(&host, due.max().unwrap()).await;
    assert_eq!(fired, routines.len());
    for id in &routines {
        let last = task(id).last_run.unwrap();
        let why = last.error.unwrap();
        assert!(why.contains("macOS asks"), "{}: {why}", task(id).title);
    }
    let last = task(&routines[0]).last_run.unwrap();
    assert_eq!(last.thread_id, None, "no empty thread is left behind");
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());

    // With the policy on, the bot has a rule of its own for a model that cannot run.
    crate::bot::model_policy::set_enabled(&host, true);
    let of_bot = tasks.dispatch_claimed_for_test(&host, task(&routines[1]));
    assert_eq!(of_bot.await.unwrap().dispatch_status, "accepted");

    tasks.run_now(&host, &routines[0], None).await.unwrap();
    let start = async {
        while fake.calls().is_empty() {
            // discipline-allow: test-fixed-sleep bounded poll step (10 s deadline) for the start of the run
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), start)
        .await
        .expect("a person asked for this run");

    drop(asks);
    let providers = host.providers_service();
    providers.refresh(&host, Some("codex")).await.unwrap();
    accept(&host, &waits).await;
    assert_eq!(delivery_row(&host, &hook, "whdel-asks").outcome, "accepted");
    assert_eq!(classified.load(Ordering::SeqCst), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn gate_script_removed_while_classifying_is_held_back() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let task_id = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Gated hook".into(),
            prompt: "Status {{body.status}}".into(),
            enabled: true,
            schedule: webhook_schedule(None),
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            gate_script: Some("true".into()),
            webhook_routing: Some(semantic("a failed deploy", 0.5)),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let service = Arc::clone(host.scheduled_tasks());
    let gated = task_id.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    host.scheduled_tasks()
        .set_event_classifier(Arc::new(MutatingClassifier {
            calls: Arc::clone(&calls),
            mutate: Box::new(move || {
                service
                    .update_task(crate::scheduled_tasks::UpdateTaskRequest {
                        id: gated.clone(),
                        gate_script: Some(None),
                        ..Default::default()
                    })
                    .unwrap();
            }),
        }));
    accept(
        &host,
        &delivery(&task_id, "whdel-gated", r#"{"status":"failed"}"#),
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let row = delivery_row(&host, &task_id, "whdel-gated");
    assert_eq!(row.outcome, "dispatch_failed");
    assert_eq!(
        row.error.as_deref(),
        Some("scheduled task changed while the event was classified")
    );
    assert!(
        host.store()
            .card(&ThreadId::new("thr-whdel-gated".to_owned()))
            .is_none(),
        "no run thread was created"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_stale_post_snapshot_is_refused_at_the_claim() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let first = start_thread(&host, "first", &cwd).await;
    let second = start_thread(&host, "second", &cwd).await;
    let task_id = create_task(
        &host,
        "Rebound",
        "Status {{body.status}}",
        Some(first.as_str()),
        webhook_schedule(None),
        Some(post_routing()),
        &cwd,
    );
    let service = host.scheduled_tasks();
    let stale = service.get_task(&task_id).unwrap().unwrap();
    let stale_routing = service.webhook_routing(&task_id).unwrap().unwrap();
    let intake = |id: &str| {
        let record = pending_record(&task_id, id);
        service
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .intake_webhook(&record)
            .unwrap();
    };

    let origin = |delivery_id: &str| goat2_contracts::NotifiedWebhook {
        webhook_id: task_id.clone(),
        delivery_id: delivery_id.into(),
        verified_service: None,
    };

    // Rebound to another thread while the bot checks awaited.
    intake("whdel-rebound");
    service
        .update_task(crate::scheduled_tasks::UpdateTaskRequest {
            id: task_id.clone(),
            bound_thread_id: Some(Some(second.as_str().to_owned())),
            ..Default::default()
        })
        .unwrap();
    service
        .runner()
        .deliver_webhook_post(
            &host,
            &stale,
            &stale_routing,
            origin("whdel-rebound"),
            "hello",
        )
        .await
        .unwrap();
    assert_eq!(notices(&host, &first), 0);
    assert_eq!(notices(&host, &second), 0);
    assert_eq!(
        admission(&dir, "whdel-rebound"),
        (
            "failed".to_owned(),
            Some("scheduled task changed while the event was classified".to_owned())
        )
    );

    // Switched back to run while the bot checks awaited.
    let rebound = service.get_task(&task_id).unwrap().unwrap();
    let rebound_routing = service.webhook_routing(&task_id).unwrap().unwrap();
    intake("whdel-switched");
    service
        .update_task(crate::scheduled_tasks::UpdateTaskRequest {
            id: task_id.clone(),
            webhook_routing: Some(None),
            ..Default::default()
        })
        .unwrap();
    service
        .runner()
        .deliver_webhook_post(
            &host,
            &rebound,
            &rebound_routing,
            origin("whdel-switched"),
            "hello",
        )
        .await
        .unwrap();
    assert_eq!(notices(&host, &second), 0);
    assert_eq!(admission(&dir, "whdel-switched").0, "failed");

    // An unchanged snapshot posts once.
    let current = service.get_task(&task_id).unwrap().unwrap();
    service
        .update_task(crate::scheduled_tasks::UpdateTaskRequest {
            id: task_id.clone(),
            webhook_routing: Some(Some(post_routing())),
            ..Default::default()
        })
        .unwrap();
    let current = service.get_task(&task_id).unwrap().unwrap_or(current);
    intake("whdel-fresh");
    service
        .runner()
        .deliver_webhook_post(
            &host,
            &current,
            &post_routing(),
            origin("whdel-fresh"),
            "hello",
        )
        .await
        .unwrap();
    assert_eq!(notices(&host, &second), 1);
    assert_eq!(admission(&dir, "whdel-fresh").0, "accepted");
    host.shutdown().await;
}

#[tokio::test]
async fn a_webhook_run_is_refused_at_dispatch_when_the_task_changed() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "switched", &cwd).await;
    let task_id = create_task(
        &host,
        "Switched",
        "Status {{body.status}}",
        Some(thread.as_str()),
        webhook_schedule(None),
        None,
        &cwd,
    );
    let service = host.scheduled_tasks();
    let snapshot = service.get_task(&task_id).unwrap().unwrap();
    let routing = StoredWebhookRouting::default();

    // Switched to post while the delivery was on its way: no turn starts.
    service
        .update_task(crate::scheduled_tasks::UpdateTaskRequest {
            id: task_id.clone(),
            webhook_routing: Some(Some(post_routing())),
            ..Default::default()
        })
        .unwrap();
    let to_post = service
        .runner()
        .dispatch_task_inner(
            &host,
            snapshot.clone(),
            service.now_ms(),
            Some(crate::runner::WebhookFiring {
                delivery_id: "whdel-to-post",
                snapshot: &snapshot,
                routing: &routing,
            }),
            false,
        )
        .await;
    assert!(
        matches!(
            to_post,
            Err(crate::scheduled_tasks::ScheduleError::PermissionDenied(_))
        ),
        "{to_post:?}"
    );

    // Switched to an interval trigger (its routing is dropped): no turn starts either.
    service
        .update_task(crate::scheduled_tasks::UpdateTaskRequest {
            id: task_id.clone(),
            schedule: Some(StoredSchedule::Interval {
                every_ms: 3_600_000,
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(service.webhook_routing(&task_id).unwrap(), None);
    let to_interval = service
        .runner()
        .dispatch_task_inner(
            &host,
            snapshot.clone(),
            service.now_ms(),
            Some(crate::runner::WebhookFiring {
                delivery_id: "whdel-to-interval",
                snapshot: &snapshot,
                routing: &routing,
            }),
            false,
        )
        .await;
    assert!(
        matches!(
            to_interval,
            Err(crate::scheduled_tasks::ScheduleError::PermissionDenied(_))
        ),
        "{to_interval:?}"
    );
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(run_started(&host, &thread), 0);
    host.shutdown().await;
}

/// Capture mode (B-03) on a filtered post task (B-06): the sample is kept with the post preview,
/// and the request is never classified, posted or run (0 LLM).
#[tokio::test]
async fn capture_mode_skips_the_classifier_and_the_post() {
    let (dir, host) = open_host().await;
    let cwd = dir.path().display().to_string();
    let thread = start_thread(&host, "capture", &cwd).await;
    let prompt = "Status {{body.status}} auth={{headers.authorization}}";
    let task_id = create_task(
        &host,
        "Capture post",
        prompt,
        Some(thread.as_str()),
        StoredSchedule::Webhook {
            signature: None,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: Some(true),
        },
        Some(StoredWebhookRouting {
            semantic_filter: Some(StoredSemanticFilter {
                instruction: "a failed deploy".into(),
                min_confidence: 0.5,
            }),
            delivery_mode: StoredWebhookDeliveryMode::Post,
        }),
        &cwd,
    );
    let calls = install(&host, Ok(verdict(true, 1.0)));
    let mut pending = delivery(&task_id, "whdel-capture", r#"{"status":"failed"}"#);
    pending.received_at_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() + 1_000;
    accept(&host, &pending).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0, "capture never classifies");
    assert_eq!(notices(&host, &thread), 0, "capture never posts");
    assert!(admits_input(&host, &thread).is_empty());
    assert_eq!(run_started(&host, &thread), 0);
    let service = host.scheduled_tasks();
    let row = service
        .get_delivery(&task_id, "whdel-capture", None)
        .unwrap();
    assert_eq!(row.outcome, "captured");
    let (expected, _) = webhook_template::render_post(prompt, &pending);
    assert_eq!(row.rendered_prompt.as_deref(), Some(expected.as_str()));
    assert!(!expected.contains("raw-secret"));
    let task = service.get_task(&task_id).unwrap().unwrap();
    assert!(!task.schedule.capture_armed(), "capture switches off");
    host.shutdown().await;
}
