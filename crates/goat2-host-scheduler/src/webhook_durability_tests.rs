//! Webhook deliveries through the real consumer: concurrency between tasks, delivery age, the retry
//! limit, replay keys, burst coalescing and what the delivery log says. Every test drives the durable
//! gateway outbox and reads the durable delivery log, and restarts reopen the same data folder.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{LogEvent, RuntimeMode, ThreadId};
use goat2_host_ports::scheduled_tasks::semantic_filter::{
    ClassificationRequest, ClassificationVerdict, ClassifierError, EventClassifier,
};
use tokio::sync::Semaphore;

use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::gateway::store::{GatewayStore, PendingWebhook};
use crate::runner::ServiceRunnerTestExt as _;
use crate::scheduled_tasks::{
    CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredSemanticFilter,
    StoredWebhookDedupe, StoredWebhookDeliveryMode, StoredWebhookFilter, StoredWebhookFilterOp,
    StoredWebhookRouting, UpdateTaskRequest, WebhookDeliveryView,
};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

/// Longer than any window these tests open.
const TWO_HOURS_MS: i64 = 2 * 60 * 60 * 1000;

pub(crate) struct Rig {
    pub(crate) host: Host,
    pub(crate) gateway: Arc<GatewayStore>,
    /// How far the scheduler's clock is ahead of the real one.
    ahead_ms: Arc<AtomicI64>,
}

impl Rig {
    pub(crate) async fn open(dir: &Path) -> Self {
        let (store, _) = LaneAStore::open(dir).unwrap();
        let ahead_ms = Arc::new(AtomicI64::new(0));
        let ahead = Arc::clone(&ahead_ms);
        let mut options = HostOptions::new(
            dir.to_path_buf(),
            1,
            "tok".into(),
            dir.display().to_string(),
        )
        .with_scheduler_runner(Arc::new(crate::SchedulerDispatch));
        options.schedule_clock = Some(Arc::new(move || {
            crate::app_events::now_ms() + ahead.load(Ordering::SeqCst)
        }));
        let host = Host::open(
            options,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: true,
                ..FakeScript::default()
            })),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let gateway = Arc::new(GatewayStore::open(dir.join("gateway.sqlite")).unwrap());
        Self {
            host,
            gateway,
            ahead_ms,
        }
    }

    fn consume(&self) {
        self.host
            .scheduled_tasks()
            .start_webhook_consumer(&self.host, Arc::clone(&self.gateway));
    }

    /// Moves the scheduler's clock past every open window.
    fn close_windows(&self) {
        self.ahead_ms.store(TWO_HOURS_MS, Ordering::SeqCst);
    }

    pub(crate) async fn close(self) {
        self.host.shutdown().await;
    }

    pub(crate) fn enqueue(&self, delivery: &PendingWebhook) {
        assert!(
            self.gateway
                .enqueue_webhook(
                    delivery,
                    &[],
                    delivery.received_at_ms,
                    delivery.received_at_ms
                )
                .unwrap()
        );
    }

    fn outbox(&self) -> Vec<String> {
        self.gateway
            .pending_webhooks(4096)
            .unwrap()
            .into_iter()
            .map(|row| row.delivery_id)
            .collect()
    }

    pub(crate) fn rows(&self, task: &str) -> Vec<WebhookDeliveryView> {
        self.host
            .scheduled_tasks()
            .list_deliveries(task, None)
            .unwrap()
    }

    fn outcome(&self, task: &str, id: &str) -> Option<String> {
        self.rows(task)
            .into_iter()
            .find(|row| row.id == id)
            .map(|row| row.outcome)
    }

    fn row(&self, task: &str, id: &str) -> WebhookDeliveryView {
        self.rows(task)
            .into_iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("delivery {id} was not recorded"))
    }

    /// The prompt delivery id started its fresh thread with, if it ran.
    pub(crate) fn prompt(&self, id: &str) -> Option<String> {
        self.host
            .store()
            .read_after(&ThreadId::new(format!("thr-{id}")), 0)
            .unwrap_or_default()
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::InputAccepted(input) => Some(input.text.clone()),
                _ => None,
            })
    }

    pub(crate) fn task(&self, prompt: &str, schedule: StoredSchedule, semantic: bool) -> String {
        self.host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: "Hook".into(),
                prompt: prompt.into(),
                enabled: true,
                schedule,
                notification_policy: StoredNotificationPolicy::AllRuns,
                creator_runtime_mode: Some(RuntimeMode::FullAccess),
                webhook_routing: semantic.then(|| StoredWebhookRouting {
                    semantic_filter: Some(StoredSemanticFilter {
                        instruction: "anything".into(),
                        min_confidence: 0.5,
                    }),
                    delivery_mode: StoredWebhookDeliveryMode::Run,
                }),
                ..Default::default()
            })
            .unwrap()
            .scheduled_task_id
    }
}

pub(crate) fn schedule(
    max_age: Option<u32>,
    dedupe: Option<StoredWebhookDedupe>,
    filters: Option<Vec<StoredWebhookFilter>>,
) -> StoredSchedule {
    StoredSchedule::Webhook {
        signature: None,
        max_delivery_age_minutes: max_age,
        dedupe,
        filters,
        allow_checks_without_pull_request: None,
        capture_mode: None,
    }
}

fn replay(key: &str) -> Option<StoredWebhookDedupe> {
    Some(StoredWebhookDedupe {
        replay_key: Some(key.into()),
        coalesce_key: None,
        coalesce_window_seconds: None,
    })
}

pub(crate) fn coalesce(key: &str) -> Option<StoredWebhookDedupe> {
    Some(StoredWebhookDedupe {
        replay_key: None,
        coalesce_key: Some(key.into()),
        coalesce_window_seconds: Some(3600),
    })
}

pub(crate) fn now_ms() -> u64 {
    u64::try_from(crate::app_events::now_ms()).unwrap()
}

pub(crate) fn delivery(task: &str, id: &str, body: &str, received_at_ms: u64) -> PendingWebhook {
    PendingWebhook {
        delivery_id: id.into(),
        webhook_id: task.into(),
        body: body.as_bytes().to_vec(),
        headers: BTreeMap::from([
            ("content-type".into(), "application/json".into()),
            ("x-event-id".into(), format!("evt-{id}")),
        ]),
        path: format!("/v1/hooks/{task}"),
        query: String::new(),
        received_at_ms,
    }
}

/// Waits (bounded) until the real consumer made done true.
pub(crate) async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}"); // discipline-allow: test-wall-clock bounded wait on the real webhook consumer
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll interval of the wait above
    }
}

/// A classifier that answers only when the test hands out a permit, and records what it was asked.
struct HeldClassifier {
    asked: Arc<Mutex<Vec<String>>>,
    permits: Arc<Semaphore>,
}

#[async_trait]
impl EventClassifier for HeldClassifier {
    async fn classify(
        &self,
        request: &ClassificationRequest,
    ) -> Result<ClassificationVerdict, ClassifierError> {
        self.asked.lock().unwrap().push(request.event.clone());
        self.permits.acquire().await.unwrap().forget();
        Ok(ClassificationVerdict {
            matches: true,
            confidence: 1.0,
            reason: "ok".into(),
        })
    }
}

fn hold_classifier(host: &Host) -> (Arc<Mutex<Vec<String>>>, Arc<Semaphore>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let permits = Arc::new(Semaphore::new(0));
    host.scheduled_tasks()
        .set_event_classifier(Arc::new(HeldClassifier {
            asked: Arc::clone(&asked),
            permits: Arc::clone(&permits),
        }));
    (asked, permits)
}

#[tokio::test]
async fn a_slow_classifier_on_one_task_never_delays_another_and_its_own_deliveries_stay_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let (asked, permits) = hold_classifier(&rig.host);
    let slow = rig.task("Slow {{body.n}}", schedule(None, None, None), true);
    let quick = rig.task("Quick {{body.n}}", schedule(None, None, None), false);
    let at = now_ms();
    rig.enqueue(&delivery(&slow, "slow-1", r#"{"n":"first"}"#, at));
    rig.enqueue(&delivery(&slow, "slow-2", r#"{"n":"second"}"#, at + 1));
    rig.enqueue(&delivery(&quick, "quick-1", r#"{"n":"b"}"#, at + 2));
    rig.consume();

    eventually("the other task's delivery", || {
        rig.outcome(&quick, "quick-1").as_deref() == Some("accepted")
    })
    .await;
    eventually("the classifier call", || !asked.lock().unwrap().is_empty()).await;
    {
        let asked = asked.lock().unwrap();
        assert_eq!(
            asked.len(),
            1,
            "one delivery of a task at a time: {asked:?}"
        );
        assert!(asked[0].contains("first"));
    }
    assert_eq!(rig.outcome(&slow, "slow-2"), None);

    permits.add_permits(1);
    eventually("the second classifier call", || {
        asked.lock().unwrap().len() == 2
    })
    .await;
    assert_eq!(rig.outcome(&slow, "slow-1").as_deref(), Some("accepted"));
    assert!(asked.lock().unwrap()[1].contains("second"));
    permits.add_permits(1);
    eventually("the second delivery", || {
        rig.outcome(&slow, "slow-2").as_deref() == Some("accepted")
    })
    .await;
    rig.close().await;
}

#[tokio::test]
async fn a_long_backlog_of_a_blocked_task_does_not_hide_another_tasks_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let (asked, _permits) = hold_classifier(&rig.host);
    let slow = rig.task("Slow", schedule(None, None, None), true);
    let quick = rig.task("Quick", schedule(None, None, None), false);
    let at = now_ms();
    for n in 0..200 {
        rig.enqueue(&delivery(&slow, &format!("slow-{n:03}"), "{}", at + n));
    }
    rig.enqueue(&delivery(&quick, "quick-1", "{}", at + 500));
    rig.consume();
    eventually("the delivery behind the backlog", || {
        rig.outcome(&quick, "quick-1").as_deref() == Some("accepted")
    })
    .await;
    assert_eq!(asked.lock().unwrap().len(), 1);
    rig.close().await;
}

#[tokio::test]
async fn a_delivery_older_than_the_limit_is_logged_as_expired_and_never_runs() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run {{body.n}}", schedule(Some(5), None, None), false);
    let at = now_ms();
    rig.enqueue(&delivery(&task, "stale", r#"{"n":1}"#, at - 6 * 60_000));
    rig.enqueue(&delivery(&task, "recent", r#"{"n":2}"#, at - 60_000));
    rig.consume();
    eventually("both deliveries", || rig.outbox().is_empty()).await;
    let stale = rig.row(&task, "stale");
    assert_eq!(stale.outcome, "expired");
    assert_eq!(stale.firing_accepted, Some(false));
    assert_eq!(stale.pending_window, Some(false));
    let error = stale.error.unwrap();
    assert!(
        error.starts_with("delivery exceeded maxDeliveryAgeMinutes (5)"),
        "{error}"
    );
    assert_eq!(rig.prompt("stale"), None);
    assert_eq!(rig.outcome(&task, "recent").as_deref(), Some("accepted"));
    rig.close().await;
}

#[tokio::test]
async fn a_delivery_that_keeps_failing_leaves_the_outbox_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let broken = rig.task("Broken", schedule(None, None, None), false);
    let healthy = rig.task("Healthy", schedule(None, None, None), false);
    let db = rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite")).unwrap();
    db.execute(
        "UPDATE scheduled_tasks SET schedule_json = 'not json' WHERE id = ?1",
        [&broken],
    )
    .unwrap();
    let at = now_ms();
    rig.enqueue(&delivery(&broken, "poison", "{}", at));
    rig.enqueue(&delivery(&healthy, "fine", "{}", at + 1));
    rig.consume();
    eventually("the outbox to drain", || rig.outbox().is_empty()).await;
    let (outcome, error): (String, String) = db
        .query_row(
            "SELECT outcome, error FROM webhook_deliveries WHERE id = 'poison'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(outcome, "dispatch_failed");
    assert!(error.starts_with("gave up after 5 attempts"), "{error}");
    assert_eq!(rig.outcome(&healthy, "fine").as_deref(), Some("accepted"));
    rig.close().await;
}

#[tokio::test]
async fn a_replay_key_is_dropped_as_a_duplicate_across_a_restart_and_only_for_its_own_task() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Run",
        schedule(None, replay("{{headers.x-event-id}}"), None),
        false,
    );
    let other = rig.task(
        "Run",
        schedule(None, replay("{{headers.x-event-id}}"), None),
        false,
    );
    let at = now_ms();
    rig.enqueue(&delivery(&task, "one", "{}", at));
    rig.consume();
    eventually("the first delivery", || rig.outbox().is_empty()).await;
    assert_eq!(rig.outcome(&task, "one").as_deref(), Some("accepted"));
    rig.close().await;

    let rig = Rig::open(dir.path()).await;
    let same_event = |task: &str, id: &str, n: u64| {
        let mut again = delivery(task, id, "{}", at + n);
        again.headers.insert("x-event-id".into(), "evt-one".into());
        again
    };
    rig.enqueue(&same_event(&task, "two", 1));
    rig.enqueue(&same_event(&other, "elsewhere", 2));
    rig.enqueue(&delivery(&task, "three", "{}", at + 3));
    rig.consume();
    eventually("the later deliveries", || rig.outbox().is_empty()).await;
    let duplicate = rig.row(&task, "two");
    assert_eq!(duplicate.outcome, "duplicate");
    assert_eq!(duplicate.firing_accepted, Some(false));
    let error = duplicate.error.unwrap();
    assert!(error.contains("dedupe.replayKey"), "{error}");
    assert!(error.contains("evt-one"), "{error}");
    assert!(error.contains("delivery one"), "{error}");
    assert_eq!(rig.prompt("two"), None);
    assert_eq!(
        rig.outcome(&other, "elsewhere").as_deref(),
        Some("accepted")
    );
    assert_eq!(rig.outcome(&task, "three").as_deref(), Some("accepted"));
    rig.close().await;
}

#[tokio::test]
async fn a_failed_start_gives_its_replay_key_back() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run", schedule(None, replay("{{body.id}}"), None), false);
    let set_gate = |script: Option<&str>| {
        rig.host
            .scheduled_tasks()
            .update_task(UpdateTaskRequest {
                id: task.clone(),
                gate_script: Some(script.map(str::to_owned)),
                ..Default::default()
            })
            .unwrap();
    };
    set_gate(Some("exit 126"));
    let at = now_ms();
    rig.enqueue(&delivery(&task, "refused", r#"{"id":"a"}"#, at));
    rig.consume();
    eventually("the failed start", || rig.outbox().is_empty()).await;
    assert_eq!(
        rig.outcome(&task, "refused").as_deref(),
        Some("dispatch_failed")
    );
    set_gate(None);
    rig.enqueue(&delivery(&task, "again", r#"{"id":"a"}"#, at + 1));
    eventually("the redelivery", || rig.outbox().is_empty()).await;
    assert_eq!(rig.outcome(&task, "again").as_deref(), Some("accepted"));
    rig.close().await;
}

#[tokio::test]
async fn a_redacted_replay_key_never_makes_different_events_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Run",
        schedule(None, replay("{{headers.x-api-key}}"), None),
        false,
    );
    let at = now_ms();
    for n in 0..2_u64 {
        let mut event = delivery(&task, &format!("d{n}"), "{}", at + n);
        event
            .headers
            .insert("x-api-key".into(), format!("value-{n}"));
        rig.enqueue(&event);
    }
    rig.consume();
    eventually("both deliveries", || rig.outbox().is_empty()).await;
    for id in ["d0", "d1"] {
        assert_eq!(rig.outcome(&task, id).as_deref(), Some("accepted"), "{id}");
    }
    rig.close().await;
}

#[tokio::test]
async fn a_burst_with_one_coalesce_key_is_one_run_with_the_latest_event_and_a_summary() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Build {{body.sha}}",
        schedule(None, coalesce("{{body.pr}}"), None),
        false,
    );
    let at = now_ms();
    rig.enqueue(&delivery(&task, "b1", r#"{"pr":7,"sha":"aaa"}"#, at));
    rig.enqueue(&delivery(&task, "b2", r#"{"pr":7,"sha":"bbb"}"#, at + 100));
    rig.enqueue(&delivery(&task, "b3", r#"{"pr":7,"sha":"ccc"}"#, at + 200));
    rig.enqueue(&delivery(
        &task,
        "other",
        r#"{"pr":8,"sha":"zzz"}"#,
        at + 300,
    ));
    rig.consume();
    eventually("the burst to be held", || {
        rig.outcome(&task, "b3").as_deref() == Some("coalesced")
    })
    .await;
    assert_eq!(rig.outcome(&task, "b1").as_deref(), Some("pending"));
    assert_eq!(rig.prompt("b1"), None, "nothing runs inside the window");
    rig.close_windows();
    eventually("the window to fire", || rig.outbox().is_empty()).await;

    assert_eq!(rig.outcome(&task, "b1").as_deref(), Some("accepted"));
    assert_eq!(rig.outcome(&task, "b2").as_deref(), Some("coalesced"));
    assert_eq!(rig.outcome(&task, "other").as_deref(), Some("accepted"));
    let prompt = rig.prompt("b1").unwrap();
    let head = prompt.lines().next().unwrap();
    assert!(
        head.starts_with("Build") && head.contains("ccc"),
        "{prompt}"
    );
    assert!(prompt.contains("3 webhook events"), "{prompt}");
    assert!(prompt.contains("aaa") && prompt.contains("bbb"), "{prompt}");
    assert!(!prompt.contains("zzz"), "{prompt}");
    for id in ["b2", "b3"] {
        assert_eq!(rig.prompt(id), None, "{id} has no run of its own");
    }
    assert!(!rig.prompt("other").unwrap().contains("webhook events"));
    rig.close().await;
}

#[tokio::test]
async fn an_open_window_survives_a_restart_and_still_fires_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Build {{body.sha}}",
        schedule(None, coalesce("{{body.pr}}"), None),
        false,
    );
    let at = now_ms();
    for (n, sha) in [(0, "aaa"), (1, "bbb"), (2, "ccc")] {
        rig.enqueue(&delivery(
            &task,
            &format!("r{n}"),
            &format!(r#"{{"pr":7,"sha":"{sha}"}}"#),
            at + n,
        ));
    }
    rig.consume();
    eventually("the burst to be held", || {
        rig.outcome(&task, "r2").as_deref() == Some("coalesced")
    })
    .await;
    rig.close().await;

    let rig = Rig::open(dir.path()).await;
    assert_eq!(rig.prompt("r0"), None);
    rig.close_windows();
    rig.consume();
    eventually("the window to fire", || rig.outbox().is_empty()).await;
    let prompt = rig.prompt("r0").unwrap();
    assert!(prompt.lines().next().unwrap().contains("ccc"), "{prompt}");
    assert!(prompt.contains("3 webhook events"), "{prompt}");
    assert!(prompt.contains("aaa") && prompt.contains("bbb"), "{prompt}");
    let runs = rig
        .host
        .scheduled_tasks()
        .get_task(&task)
        .unwrap()
        .unwrap()
        .run_count;
    assert_eq!(runs, 1);
    rig.close().await;
}

#[tokio::test]
async fn an_unsigned_delivery_is_logged_as_unverified() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run", schedule(None, None, None), false);
    let at = now_ms();
    // The public enqueue path stores no signature proof, as for a URL-token request.
    rig.enqueue(&delivery(&task, "unsigned", "{}", at));
    rig.enqueue(&delivery(&task, "signed", "{}", at + 1));
    rusqlite::Connection::open(dir.path().join("gateway.sqlite"))
        .unwrap()
        .execute(
            "UPDATE webhook_signature_proofs SET verified = 1 WHERE delivery_id = 'signed'",
            [],
        )
        .unwrap();
    rig.consume();
    eventually("both deliveries", || rig.outbox().is_empty()).await;
    assert!(!rig.row(&task, "unsigned").signature_verified);
    assert!(rig.row(&task, "signed").signature_verified);
    rig.close().await;
}

#[tokio::test]
async fn a_filtered_delivery_says_which_filter_did_not_match() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let filter = |path: &str, value: &str| StoredWebhookFilter {
        path: path.into(),
        op: StoredWebhookFilterOp::Equals,
        value: Some(value.into()),
    };
    let filters = vec![filter("body.kind", "pr"), filter("body.action", "closed")];
    let task = rig.task("Run", schedule(None, None, Some(filters)), false);
    rig.enqueue(&delivery(
        &task,
        "d",
        r#"{"kind":"pr","action":"opened"}"#,
        now_ms(),
    ));
    rig.consume();
    eventually("the delivery", || rig.outbox().is_empty()).await;
    let row = rig.row(&task, "d");
    assert_eq!(row.outcome, "filtered");
    assert_eq!(
        row.error.as_deref(),
        Some("filter #2 (body.action equals 'closed') did not match")
    );
    rig.close().await;
}

#[tokio::test]
async fn a_wake_starts_a_queued_delivery_without_waiting_for_the_tick() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run", schedule(None, None, None), false);
    let wake = Arc::new(tokio::sync::Notify::new());
    // The tick is an hour away: only the wake can start anything.
    rig.host.scheduled_tasks().runner().consume_webhooks(
        &rig.host,
        Arc::clone(&rig.gateway),
        Arc::clone(&wake),
        Duration::from_secs(3600),
    );
    for id in ["first", "second"] {
        rig.enqueue(&delivery(&task, id, "{}", now_ms()));
        wake.notify_one();
        eventually(id, || rig.outcome(&task, id).as_deref() == Some("accepted")).await;
    }
    rig.close().await;
}

struct PanickingClassifier;

#[async_trait]
impl EventClassifier for PanickingClassifier {
    async fn classify(
        &self,
        _request: &ClassificationRequest,
    ) -> Result<ClassificationVerdict, ClassifierError> {
        panic!("classifier bug");
    }
}

#[tokio::test]
async fn a_panic_in_one_delivery_is_bounded_and_the_consumer_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    rig.host
        .scheduled_tasks()
        .set_event_classifier(Arc::new(PanickingClassifier));
    let bad = rig.task("Bad", schedule(None, None, None), true);
    let good = rig.task("Good", schedule(None, None, None), false);
    rig.enqueue(&delivery(&bad, "bad", "{}", now_ms()));
    rig.consume();
    eventually("the panicking delivery to be given up", || {
        rig.outbox().is_empty()
    })
    .await;
    let row = rig.row(&bad, "bad");
    assert_eq!(row.outcome, "dispatch_failed");
    assert!(row.error.unwrap().contains("stopped unexpectedly"));
    rig.enqueue(&delivery(&good, "good", "{}", now_ms()));
    eventually("the next delivery", || {
        rig.outcome(&good, "good").as_deref() == Some("accepted")
    })
    .await;
    rig.close().await;
}

#[tokio::test]
async fn a_busy_task_is_waited_for_and_not_counted_as_failing() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run", schedule(None, None, None), false);
    let guard = rig
        .host
        .scheduled_tasks()
        .acquire_dispatch_guard_for_test(&task);
    rig.enqueue(&delivery(&task, "d", "{}", now_ms()));
    rig.consume();
    let state = dir.path().join("webhook-intake");
    eventually("the first refused start", || {
        std::fs::read_dir(&state).is_ok_and(|mut files| files.next().is_some())
    })
    .await;
    assert_eq!(rig.outcome(&task, "d").as_deref(), Some("pending"));
    drop(guard);
    eventually("the delivery", || {
        rig.outcome(&task, "d").as_deref() == Some("accepted")
    })
    .await;
    rig.close().await;
}

#[tokio::test]
async fn a_burst_whose_state_file_is_lost_still_runs_once_with_the_latest_event() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Build {{body.sha}}",
        schedule(None, coalesce("{{body.pr}}"), None),
        false,
    );
    let at = now_ms();
    for (n, sha) in [(0, "aaa"), (1, "bbb"), (2, "ccc")] {
        let body = format!(r#"{{"pr":7,"sha":"{sha}"}}"#);
        rig.enqueue(&delivery(&task, &format!("l{n}"), &body, at + n));
    }
    rig.consume();
    eventually("the replaced event to leave the outbox", || {
        rig.outbox() == ["l0", "l2"]
    })
    .await;
    rig.close().await;
    std::fs::remove_dir_all(dir.path().join("webhook-intake")).unwrap();

    let rig = Rig::open(dir.path()).await;
    rig.close_windows();
    rig.consume();
    eventually("the window to fire", || rig.outbox().is_empty()).await;
    let prompt = rig.prompt("l0").unwrap();
    assert!(prompt.lines().next().unwrap().contains("ccc"), "{prompt}");
    assert_eq!(rig.prompt("l2"), None);
    rig.close().await;
}

#[tokio::test]
async fn an_outbox_row_that_outlived_its_run_is_removed_and_never_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task("Run", schedule(None, replay("{{body.id}}"), None), false);
    let event = delivery(&task, "d", r#"{"id":"a"}"#, now_ms());
    rig.enqueue(&event);
    rig.consume();
    eventually("the run", || rig.outbox().is_empty()).await;
    // The host stopped after the run was recorded and before the row was removed.
    rig.enqueue(&event);
    eventually("the leftover row", || rig.outbox().is_empty()).await;
    assert_eq!(rig.outcome(&task, "d").as_deref(), Some("accepted"));
    let task = rig.host.scheduled_tasks().get_task(&task).unwrap().unwrap();
    assert_eq!(task.run_count, 1);
    rig.close().await;
}

#[tokio::test]
async fn an_owner_test_or_replay_ignores_dedupe_and_runs_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let mut dedupe = replay("{{body.id}}").unwrap();
    dedupe.coalesce_key = Some("{{body.id}}".into());
    dedupe.coalesce_window_seconds = Some(3600);
    let task = rig.task("Run", schedule(None, Some(dedupe), None), false);
    let at = now_ms();
    for (n, id) in ["whtest-1", "whreplay-2"].into_iter().enumerate() {
        rig.enqueue(&delivery(&task, id, r#"{"id":"a"}"#, at + n as u64));
    }
    rig.consume();
    eventually("both owner requests", || rig.outbox().is_empty()).await;
    for id in ["whtest-1", "whreplay-2"] {
        assert_eq!(rig.outcome(&task, id).as_deref(), Some("accepted"), "{id}");
    }
    rig.close().await;
}

#[tokio::test]
async fn a_window_that_closed_long_before_the_host_came_back_expires() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Run",
        schedule(Some(1), coalesce("{{body.pr}}"), None),
        false,
    );
    let at = now_ms();
    rig.enqueue(&delivery(&task, "w", r#"{"pr":1}"#, at));
    rig.consume();
    eventually("the event to be held", || {
        rig.outcome(&task, "w").as_deref() == Some("pending")
    })
    .await;
    rig.close().await;
    // Back two hours later: the window closed an hour ago.
    let rig = Rig::open(dir.path()).await;
    rig.close_windows();
    rig.consume();
    eventually("the window to settle", || rig.outbox().is_empty()).await;
    let row = rig.row(&task, "w");
    assert_eq!(row.outcome, "dispatch_failed");
    let error = row.error.unwrap();
    assert!(
        error.starts_with("delivery exceeded maxDeliveryAgeMinutes (1)"),
        "{error}"
    );
    assert_eq!(rig.prompt("w"), None);
    rig.close().await;
}

#[tokio::test]
async fn a_burst_posted_to_a_thread_says_how_many_events_it_combines() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let first = rig.task("Run", schedule(None, None, None), false);
    rig.enqueue(&delivery(&first, "target", "{}", now_ms()));
    rig.consume();
    eventually("a thread to post to", || rig.outbox().is_empty()).await;
    let task = rig
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Post".into(),
            prompt: "Build {{body.sha}}".into(),
            enabled: true,
            bound_thread_id: Some("thr-target".into()),
            schedule: schedule(None, coalesce("{{body.pr}}"), None),
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            webhook_routing: Some(StoredWebhookRouting {
                semantic_filter: None,
                delivery_mode: StoredWebhookDeliveryMode::Post,
            }),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let at = now_ms();
    rig.enqueue(&delivery(&task, "p1", r#"{"pr":7,"sha":"aaa"}"#, at));
    rig.enqueue(&delivery(&task, "p2", r#"{"pr":7,"sha":"bbb"}"#, at + 1));
    eventually("the burst to be held", || {
        rig.outcome(&task, "p2").as_deref() == Some("coalesced")
    })
    .await;
    rig.close_windows();
    eventually("the post", || rig.outbox().is_empty()).await;
    let posts: Vec<String> = rig
        .host
        .store()
        .read_after(&ThreadId::new("thr-target"), 0)
        .unwrap()
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::UserNotified(notice) => Some(notice.text.clone()),
            _ => None,
        })
        .filter(|text| text.starts_with("Build"))
        .collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(
        posts[0].starts_with("Build bbb\n\nCombines 2 webhook events"),
        "{posts:?}"
    );
    rig.close().await;
}

#[tokio::test]
async fn a_run_that_already_started_is_not_recorded_as_failed_after_the_task_is_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let target = rig.task("Target", schedule(None, None, None), false);
    rig.enqueue(&delivery(&target, "target", "{}", now_ms()));
    rig.consume();
    eventually("a thread to run in", || rig.outbox().is_empty()).await;
    let fresh = rig.task("Run", schedule(None, None, None), false);
    let bound = rig.task("Run", schedule(None, None, None), false);
    let scheduler = rig.host.scheduled_tasks();
    let update = |id: &str, bound: Option<&str>, enabled: bool| {
        scheduler
            .update_task(UpdateTaskRequest {
                id: id.into(),
                bound_thread_id: bound.map(|thread| Some(thread.to_owned())),
                enabled: Some(enabled),
                ..Default::default()
            })
            .unwrap();
    };
    update(&bound, Some("thr-target"), true);
    let db = rusqlite::Connection::open(dir.path().join("scheduled-tasks.sqlite")).unwrap();
    for (task, id) in [(&fresh, "fresh"), (&bound, "bound")] {
        let event = delivery(task, id, "{}", now_ms());
        rig.enqueue(&event);
        eventually("the run", || rig.outbox().is_empty()).await;
        // The host stopped between the input's admission and its record, then the task was turned off.
        db.execute(
            "UPDATE webhook_admissions SET state = 'pending' WHERE delivery_id = ?1",
            [id],
        )
        .unwrap();
        db.execute(
            "UPDATE webhook_deliveries SET outcome = 'pending' WHERE id = ?1",
            [id],
        )
        .unwrap();
        update(task, None, false);
        rig.enqueue(&event);
        eventually("the recovery", || rig.outbox().is_empty()).await;
        assert_eq!(rig.outcome(task, id).as_deref(), Some("accepted"), "{id}");
    }
    rig.close().await;
}

#[tokio::test]
async fn a_burst_of_signed_and_unsigned_events_is_one_run_and_the_log_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    let task = rig.task(
        "Build {{body.sha}}",
        schedule(None, coalesce("{{body.pr}}"), None),
        false,
    );
    let at = now_ms();
    rig.enqueue(&delivery(&task, "signed", r#"{"pr":7,"sha":"aaa"}"#, at));
    rig.enqueue(&delivery(
        &task,
        "unsigned",
        r#"{"pr":7,"sha":"bbb"}"#,
        at + 1,
    ));
    rusqlite::Connection::open(dir.path().join("gateway.sqlite"))
        .unwrap()
        .execute(
            "UPDATE webhook_signature_proofs SET verified = 1 WHERE delivery_id = 'signed'",
            [],
        )
        .unwrap();
    rig.consume();
    eventually("both events to be held", || rig.rows(&task).len() == 2).await;
    rig.close_windows();
    eventually("the window", || rig.outbox().is_empty()).await;
    assert!(rig.prompt("signed").unwrap().contains("bbb"));
    assert_eq!(rig.prompt("unsigned"), None);
    let run = rig.row(&task, "signed");
    assert_eq!(run.outcome, "accepted");
    assert_eq!(
        run.error.as_deref(),
        Some("ran with the request of delivery unsigned, which had no verified signature")
    );
    assert!(!rig.row(&task, "unsigned").signature_verified);
    rig.close().await;
}
