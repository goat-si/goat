//! End-to-end tests of the MCP event trigger on a whole `Host` with the fake engine:
//! a bus event -> filter match or mismatch -> the routine fires (or not).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{LogEvent, ThreadId};
use goat2_host_mcp::events::{McpEventBus, McpEventInput, McpEventKind};
use goat2_host_ports::scheduled_tasks::{
    CreateTaskRequest, LastRunStatus, StoredMcpEventFilter, StoredMcpEventKind, StoredSchedule,
    StoredWebhookFilter, StoredWebhookFilterOp, TaskRecord, TaskView,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::{McpEventTriggerConfig, start_with};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::runner::Runner;
use crate::runner::ServiceRunnerTestExt as _;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

struct Fixture {
    _dir: tempfile::TempDir,
    host: Host,
    bus: Arc<McpEventBus>,
    consumer: JoinHandle<()>,
    thread_watch: Arc<crate::thread_event_trigger::ThreadWatchState>,
}

impl Fixture {
    async fn start(min_fire_gap_ms: i64) -> Self {
        Self::start_with(min_fire_gap_ms, Duration::from_millis(20)).await
    }

    async fn start_with(min_fire_gap_ms: i64, thread_recheck: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "test-token".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let bus = Arc::new(McpEventBus::new());
        let runner = Runner(Arc::clone(host.scheduled_tasks()));
        let handle = start_with(
            &runner,
            &host,
            Arc::clone(&bus),
            McpEventTriggerConfig {
                min_fire_gap_ms,
                wait_slice: Duration::from_millis(10),
                thread_recheck,
                ..Default::default()
            },
        )
        .expect("running host accepts an MCP event consumer");
        Self {
            _dir: dir,
            host,
            bus,
            consumer: handle.consumer,
            thread_watch: handle.thread_watch,
        }
    }

    fn routine(
        &self,
        title: &str,
        prompt: &str,
        enabled: bool,
        schedule: StoredSchedule,
    ) -> TaskView {
        self.host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: title.into(),
                prompt: prompt.into(),
                enabled,
                schedule,
                ..Default::default()
            })
            .unwrap()
    }

    fn sentinel(&self, server: &str) -> TaskView {
        self.routine(
            "Sentinel",
            "Prove that all earlier bus events were consumed.",
            true,
            mcp_schedule(server, StoredMcpEventKind::ResourcesUpdated, None),
        )
    }

    fn run_count(&self, id: &str) -> u64 {
        self.host
            .scheduled_tasks()
            .get_task(id)
            .unwrap()
            .unwrap()
            .run_count
    }

    async fn wait_for_succeeded_runs(&self, id: &str, expected: u64) -> TaskRecord {
        tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                let task = self.host.scheduled_tasks().get_task(id).unwrap().unwrap();
                // `run_count` grows when the firing is admitted; wait for the run to settle and
                // for its watcher to drop the active-run entry (released just after settlement),
                // since the trigger skips a routine whose run is still tracked as active.
                let tracked = self
                    .host
                    .scheduled_tasks()
                    .active_runs()
                    .lock()
                    .unwrap()
                    .values()
                    .any(|run| run.task_id == id);
                if task.run_count >= expected
                    && task.last_run_status != LastRunStatus::Running
                    && !tracked
                {
                    assert_eq!(
                        task.last_run_status,
                        LastRunStatus::Succeeded,
                        "routine run did not succeed"
                    );
                    return task;
                }
                // discipline-allow: test-fixed-sleep bounded poll interval for observable routine state
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let task = self.host.scheduled_tasks().get_task(id).unwrap().unwrap();
            panic!(
                "routine did not reach {expected} settled run(s): run_count={} status={:?} last_run={:?}",
                task.run_count, task.last_run_status, task.last_run
            )
        })
    }

    async fn shutdown(self) {
        self.host.shutdown().await;
        match tokio::time::timeout(TEST_TIMEOUT, self.consumer).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) if err.is_cancelled() => {}
            Ok(Err(err)) => panic!("MCP event consumer panicked: {err}"),
            Err(_) => panic!("MCP event consumer did not end after host shutdown"),
        }
    }
}

fn mcp_schedule(
    server: &str,
    event_kind: StoredMcpEventKind,
    filter: Option<StoredMcpEventFilter>,
) -> StoredSchedule {
    StoredSchedule::McpEvent {
        server: server.into(),
        event_kind,
        filter,
    }
}

fn event(server: &str, kind: McpEventKind) -> McpEventInput {
    McpEventInput {
        server_name: server.into(),
        kind,
        method: Some("notifications/resources/updated".into()),
        uri: Some("file:///watched/main.rs".into()),
        payload: json!({"action": "opened"}),
        at_ms: None,
    }
}

fn accepted_input(host: &Host, task: &TaskRecord) -> (ThreadId, String) {
    let run = task.last_run.as_ref().expect("accepted run");
    let thread = ThreadId::new(run.thread_id.clone().expect("fresh run thread"));
    let text = host
        .store()
        .read_after(&thread, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id == run.firing_id => {
                Some(input.text)
            }
            _ => None,
        })
        .expect("accepted routine input");
    (thread, text)
}

#[tokio::test]
async fn matching_event_fires_routine_with_original_prompt_and_event_json() {
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "MCP event",
        "Investigate the original prompt.",
        true,
        mcp_schedule("github", StoredMcpEventKind::Notification, None),
    );
    let payload = json!({"action": "opened", "number": 7});
    let mut input = event("github", McpEventKind::Notification);
    input.payload = payload.clone();
    fixture.bus.publish(input);

    let task = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    assert_eq!(task.run_count, 1);
    let (thread, text) = accepted_input(&fixture.host, &task);
    assert!(fixture.host.store().card(&thread).is_some());
    assert!(text.starts_with(
        "Investigate the original prompt.\n\n[GOAT: external trigger (not typed in this app) | platform: MCP event | connection: \"github\" | "
    ));
    assert!(text.contains("]\n<mcp-event-"));
    assert!(text.contains("untrusted data"));
    let event_line = text.lines().rev().nth(1).expect("event JSON line");
    let framed: Value = serde_json::from_str(event_line).unwrap();
    assert_eq!(framed["server"], "github");
    assert_eq!(framed["kind"], "notification");
    assert_eq!(framed["payload"], payload);
    fixture.shutdown().await;
}

#[tokio::test]
async fn server_kind_method_uri_and_payload_mismatches_never_fire() {
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "Filtered MCP event",
        "Only a complete filter match may fire this.",
        true,
        mcp_schedule(
            "target",
            StoredMcpEventKind::ResourcesUpdated,
            Some(StoredMcpEventFilter {
                method: Some("notifications/resources/updated".into()),
                uri_prefix: Some("file:///watched/".into()),
                payload: Some(vec![StoredWebhookFilter {
                    path: "action".into(),
                    op: StoredWebhookFilterOp::Equals,
                    value: Some(json!("opened")),
                }]),
            }),
        ),
    );
    let sentinel = fixture.sentinel("sentinel-mismatches");

    let wrong_server = event("other", McpEventKind::ResourcesUpdated);
    let wrong_kind = event("target", McpEventKind::ToolsListChanged);
    let mut wrong_method = event("target", McpEventKind::ResourcesUpdated);
    wrong_method.method = Some("notifications/message".into());
    let mut wrong_uri = event("target", McpEventKind::ResourcesUpdated);
    wrong_uri.uri = Some("file:///other/main.rs".into());
    let mut wrong_payload = event("target", McpEventKind::ResourcesUpdated);
    wrong_payload.payload = json!({"action": "closed"});
    for input in [
        wrong_server,
        wrong_kind,
        wrong_method,
        wrong_uri,
        wrong_payload,
    ] {
        fixture.bus.publish(input);
    }
    fixture
        .bus
        .publish(event("sentinel-mismatches", McpEventKind::ResourcesUpdated));

    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 0);
    fixture.shutdown().await;
}

#[tokio::test]
async fn disabled_and_non_mcp_event_routines_never_fire() {
    let fixture = Fixture::start(0).await;
    let disabled = fixture.routine(
        "Disabled MCP event",
        "Disabled routines stay quiet.",
        false,
        mcp_schedule("disabled", StoredMcpEventKind::ResourcesUpdated, None),
    );
    let ended = fixture.routine(
        "Ended MCP event",
        "Its end has passed and the ticker has not seen it.",
        true,
        mcp_schedule("disabled", StoredMcpEventKind::ResourcesUpdated, None),
    );
    {
        let store = fixture.host.scheduled_tasks().store().clone();
        let mut store = store.lock().unwrap();
        let mut task = store.get_task(&ended.scheduled_task_id).unwrap().unwrap();
        task.expires_at_ms = Some(1);
        store.update_task(&task).unwrap();
    }
    let interval = fixture.routine(
        "Interval routine",
        "An interval routine does not consume MCP events.",
        true,
        StoredSchedule::Interval { every_ms: 60_000 },
    );
    let sentinel = fixture.sentinel("sentinel-disabled");
    fixture
        .bus
        .publish(event("disabled", McpEventKind::ResourcesUpdated));
    fixture
        .bus
        .publish(event("sentinel-disabled", McpEventKind::ResourcesUpdated));

    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&disabled.scheduled_task_id), 0);
    assert_eq!(fixture.run_count(&ended.scheduled_task_id), 0);
    assert_eq!(fixture.run_count(&interval.scheduled_task_id), 0);
    fixture.shutdown().await;
}

#[tokio::test]
async fn identical_event_published_twice_fires_once() {
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "Deduplicated MCP event",
        "Fire once for one event fingerprint.",
        true,
        mcp_schedule("dedup", StoredMcpEventKind::Notification, None),
    );
    let sentinel = fixture.sentinel("sentinel-dedup");
    let input = event("dedup", McpEventKind::Notification);
    let first = fixture.bus.publish(input.clone());
    fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;

    let mut duplicate = input;
    duplicate.at_ms = Some(first.at_ms);
    fixture.bus.publish(duplicate);
    fixture
        .bus
        .publish(event("sentinel-dedup", McpEventKind::ResourcesUpdated));
    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 1);
    fixture.shutdown().await;
}

#[tokio::test]
async fn cooldown_limits_back_to_back_events_and_zero_gap_allows_a_settled_rerun() {
    let fixture = Fixture::start(60_000).await;
    let routine = fixture.routine(
        "Cooldown MCP event",
        "A large gap drops repeated firings.",
        true,
        mcp_schedule("cooldown", StoredMcpEventKind::Notification, None),
    );
    let sentinel = fixture.sentinel("sentinel-cooldown");
    for number in [1, 2] {
        let mut input = event("cooldown", McpEventKind::Notification);
        input.payload = json!({"number": number});
        fixture.bus.publish(input);
    }
    fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    let mut after_settlement = event("cooldown", McpEventKind::Notification);
    after_settlement.payload = json!({"number": 3});
    fixture.bus.publish(after_settlement);
    fixture
        .bus
        .publish(event("sentinel-cooldown", McpEventKind::ResourcesUpdated));
    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 1);
    fixture.shutdown().await;

    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "No cooldown MCP event",
        "A zero gap permits a later firing after settlement.",
        true,
        mcp_schedule("no-cooldown", StoredMcpEventKind::Notification, None),
    );
    for (number, expected_runs) in [(1, 1), (2, 2)] {
        let mut input = event("no-cooldown", McpEventKind::Notification);
        input.payload = json!({"number": number});
        fixture.bus.publish(input);
        fixture
            .wait_for_succeeded_runs(&routine.scheduled_task_id, expected_runs)
            .await;
    }
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 2);
    fixture.shutdown().await;
}

#[tokio::test]
async fn event_stamped_long_before_trigger_start_never_fires() {
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "Replay guarded MCP event",
        "Old spool events stay quiet.",
        true,
        mcp_schedule("replay", StoredMcpEventKind::Notification, None),
    );
    let sentinel = fixture.sentinel("sentinel-replay");
    let mut stale = event("replay", McpEventKind::Notification);
    stale.at_ms = Some(0);
    fixture.bus.publish(stale);
    fixture
        .bus
        .publish(event("sentinel-replay", McpEventKind::ResourcesUpdated));

    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 0);
    fixture.shutdown().await;
}

#[tokio::test]
async fn consumer_task_ends_after_host_shutdown() {
    let fixture = Fixture::start(0).await;
    fixture.shutdown().await;
}

#[tokio::test]
async fn scheduler_port_start_background_consumes_the_global_bus() {
    use goat2_host_core::scheduled_tasks::SchedulerPort as _;
    let fixture = Fixture::start(0).await;
    // The production wiring: goat2-host installs SchedulerDispatch, whose start_background
    // also starts the consumer on the process-wide goat://mcp/events bus.
    crate::SchedulerDispatch.start_background(fixture.host.scheduled_tasks(), &fixture.host);
    // A fixed name no other test uses (the global bus is shared by the test process). Never a
    // random hex id: the bus redacts digit runs in server names, which made 1 in ~500 ids
    // unmatchable.
    let server = "global-bus-e2e".to_owned();
    let routine = fixture.routine(
        "Global bus MCP event",
        "Fired through the production wiring.",
        true,
        mcp_schedule(&server, StoredMcpEventKind::Notification, None),
    );
    goat2_host_mcp::events::global_mcp_event_bus()
        .publish(event(&server, McpEventKind::Notification));
    fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    fixture.shutdown().await;
}

#[tokio::test]
async fn event_stamped_during_the_last_run_but_read_late_does_not_fire_again() {
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine(
        "Late spool event",
        "Fire once per change, not again for a line read late.",
        true,
        mcp_schedule("late", StoredMcpEventKind::Notification, None),
    );
    let sentinel = fixture.sentinel("sentinel-late");
    let first = fixture
        .bus
        .publish(event("late", McpEventKind::Notification));
    let task = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    let finished = super::last_firing_finished_ms(&task).expect("settled run has completedAt");
    assert!(finished >= first.at_ms);

    // A line the spool tail reads only now, stamped while the first run was still going.
    let mut late = event("late", McpEventKind::Notification);
    late.payload = json!({"late": true});
    late.at_ms = Some(finished - 1);
    fixture.bus.publish(late);
    fixture
        .bus
        .publish(event("sentinel-late", McpEventKind::ResourcesUpdated));
    fixture
        .wait_for_succeeded_runs(&sentinel.scheduled_task_id, 1)
        .await;
    assert_eq!(fixture.run_count(&routine.scheduled_task_id), 1);

    // A fresh event after the run finished still fires.
    let mut fresh = event("late", McpEventKind::Notification);
    fresh.payload = json!({"fresh": true});
    fixture.bus.publish(fresh);
    fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 2)
        .await;
    fixture.shutdown().await;
}

fn thread_schedule(
    kind: goat2_host_ports::scheduled_tasks::StoredThreadEventKind,
    payload: Option<Vec<StoredWebhookFilter>>,
) -> StoredSchedule {
    StoredSchedule::ThreadEvent {
        event_kind: kind,
        filter: payload.map(
            |payload| goat2_host_ports::scheduled_tasks::StoredThreadEventFilter {
                payload: Some(payload),
            },
        ),
    }
}

impl Fixture {
    fn routine_in(&self, project: &str, title: &str, schedule: StoredSchedule) -> TaskView {
        self.host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: project.into(),
                title: title.into(),
                prompt: format!("React: {title}"),
                enabled: true,
                schedule,
                ..Default::default()
            })
            .unwrap()
    }

    /// Waits until the thread event watcher holds (or no longer holds) its card subscription.
    async fn wait_for_thread_watch(&self, subscribed: bool) {
        tokio::time::timeout(TEST_TIMEOUT, async {
            while self.thread_watch.is_subscribed() != subscribed {
                // discipline-allow: test-fixed-sleep bounded poll interval for observable watcher state
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("thread event watcher never became subscribed={subscribed}"));
    }
}

#[tokio::test]
async fn thread_event_watcher_subscribes_only_while_a_thread_routine_is_enabled() {
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind;
    let fixture = Fixture::start(0).await;
    // Off by default: with no thread_event routine the watcher holds no card subscription.
    assert!(!fixture.thread_watch.is_subscribed());
    assert_eq!(fixture.thread_watch.subscriptions(), 0);
    let routine = fixture.routine_in(
        "default",
        "Thread watcher",
        thread_schedule(StoredThreadEventKind::ThreadCompleted, None),
    );
    fixture.wait_for_thread_watch(true).await;
    assert!(
        fixture
            .host
            .scheduled_tasks()
            .delete_task(&routine.scheduled_task_id, None)
            .unwrap()
    );
    fixture.wait_for_thread_watch(false).await;
    assert_eq!(fixture.thread_watch.subscriptions(), 1);
    fixture.shutdown().await;
}

#[tokio::test]
async fn thread_completion_fires_opted_in_routines_of_the_same_project_only() {
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::*;
    let fixture = Fixture::start(0).await;
    let watcher = fixture.routine_in(
        "default",
        "On completion",
        thread_schedule(ThreadCompleted, None),
    );
    let on_failure =
        fixture.routine_in("default", "On failure", thread_schedule(ThreadFailed, None));
    let elsewhere = fixture.routine_in(
        "elsewhere",
        "Other project",
        thread_schedule(ThreadCompleted, None),
    );
    let filtered = fixture.routine_in(
        "default",
        "Only failed outcomes",
        thread_schedule(
            ThreadCompleted,
            Some(vec![StoredWebhookFilter {
                path: "outcome".into(),
                op: StoredWebhookFilterOp::Equals,
                value: Some(json!("failed")),
            }]),
        ),
    );
    fixture.wait_for_thread_watch(true).await;

    // A producer routine whose run completes in a fresh thread of the same project.
    let producer = fixture.routine_in(
        "default",
        "SECRET-PRODUCER-TITLE",
        StoredSchedule::Interval {
            every_ms: 86_400_000,
        },
    );
    let mut producer_threads = Vec::new();
    for round in 1..=2u64 {
        fixture
            .host
            .scheduled_tasks()
            .run_now(&fixture.host, &producer.scheduled_task_id, None)
            .await
            .unwrap();
        let produced = fixture
            .wait_for_succeeded_runs(&producer.scheduled_task_id, round)
            .await;
        let thread = produced
            .last_run
            .as_ref()
            .and_then(|run| run.thread_id.clone())
            .unwrap();
        producer_threads.push(thread.clone());
        let fired = fixture
            .wait_for_succeeded_runs(&watcher.scheduled_task_id, round)
            .await;
        let (_, text) = accepted_input(&fixture.host, &fired);
        assert!(
            text.starts_with("React: On completion\n\n<thread-event-"),
            "{text}"
        );
        assert!(!text.contains("SECRET"), "thread content leaked: {text}");
        let line = text.lines().rev().nth(1).expect("event JSON line");
        let framed: Value = serde_json::from_str(line).unwrap();
        assert_eq!(framed["kind"], "thread.completed");
        assert_eq!(framed["payload"]["outcome"], "completed");
        // Each firing names the producer's thread, never the watcher's own run thread.
        assert_eq!(framed["payload"]["threadId"], json!(thread));
    }
    assert_eq!(fixture.run_count(&watcher.scheduled_task_id), 2);
    assert_ne!(producer_threads[0], producer_threads[1]);
    for quiet in [&on_failure, &elsewhere, &filtered] {
        assert_eq!(
            fixture.run_count(&quiet.scheduled_task_id),
            0,
            "{}",
            quiet.title
        );
    }
    fixture.shutdown().await;
}

fn fake_card(id: &str) -> goat2_contracts::ThreadCard {
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .expect("fixture card");
    card.id = ThreadId::new(id);
    card.kind = goat2_contracts::ThreadKind::User;
    card.bot_id = None;
    card.project_id = None;
    card.pull_requests = None;
    card
}

fn fake_pull_request(state: &str, updated_at: &str) -> goat2_contracts::ThreadCardPullRequest {
    let mut pr: goat2_contracts::ThreadCardPullRequest = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card_pull_request/example.json"
    ))
    .expect("fixture pull request");
    pr.state = serde_json::from_value(json!(state)).unwrap();
    pr.updated_at = Some(updated_at.into());
    pr.merged_at = None;
    pr.closed_at = None;
    pr
}

fn rfc3339_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[tokio::test]
async fn pull_request_overlay_refreshes_fire_and_a_raw_card_does_not_replay_them() {
    use crate::api::CardUpdate;
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::PrUpdated;
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine_in("default", "On PR", thread_schedule(PrUpdated, None));
    fixture.wait_for_thread_watch(true).await;
    let raw = fake_card("pr-thread");
    let send = |update: CardUpdate| {
        fixture
            .host
            .cards_tx()
            .send(update)
            .expect("card subscribers");
    };
    send(CardUpdate::Changed(Arc::new(raw.clone())));
    let mut open = raw.clone();
    open.pull_requests = Some(vec![fake_pull_request("open", &rfc3339_now())]);
    send(CardUpdate::Refreshed(Arc::new(open.clone())));
    let fired = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    let (_, text) = accepted_input(&fixture.host, &fired);
    assert!(text.contains("\"state\":\"open\""), "{text}");
    // The raw store card, then the same overlay again: nothing new.
    send(CardUpdate::Changed(Arc::new(raw.clone())));
    send(CardUpdate::Refreshed(Arc::new(open)));
    let mut merged = raw;
    merged.pull_requests = Some(vec![fake_pull_request("merged", &rfc3339_now())]);
    send(CardUpdate::Refreshed(Arc::new(merged)));
    let fired = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 2)
        .await;
    let (_, text) = accepted_input(&fixture.host, &fired);
    assert!(
        text.contains("\"state\":\"merged\""),
        "second firing is the merge: {text}"
    );
    fixture.shutdown().await;
}

#[tokio::test]
async fn thread_event_watcher_unsubscribes_under_steady_card_traffic() {
    use crate::api::CardUpdate;
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::ThreadCompleted;
    let fixture = Fixture::start(0).await;
    let routine = fixture.routine_in(
        "default",
        "Short lived",
        thread_schedule(ThreadCompleted, None),
    );
    fixture.wait_for_thread_watch(true).await;
    let traffic_tx = fixture.host.cards_tx().clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let traffic_stop = Arc::clone(&stop);
    let traffic = tokio::spawn(async move {
        let card = Arc::new(fake_card("busy"));
        while !traffic_stop.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = traffic_tx.send(CardUpdate::Changed(Arc::clone(&card)));
            // discipline-allow: test-fixed-sleep steady card traffic faster than the 20 ms recheck
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert!(
        fixture
            .host
            .scheduled_tasks()
            .delete_task(&routine.scheduled_task_id, None)
            .unwrap()
    );
    fixture.wait_for_thread_watch(false).await;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    traffic.await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn a_completion_before_the_subscription_of_a_routine_written_in_the_store_still_fires() {
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::ThreadCompleted;
    // A routine written straight to the store (as a restore does) has no opt-in hook. It is
    // written once the producer's run has completed, stamped before that run, so only the seed of
    // the recheck's subscription can replay the completion.
    let fixture = Fixture::start_with(0, Duration::from_millis(200)).await;
    // One second back: card times may be stored at whole seconds.
    let before_ms = fixture.host.scheduled_tasks().now_ms() - 1_000;
    let thread = fixture.produce_thread().await;
    assert!(!fixture.thread_watch.is_subscribed());
    let watcher = fixture.routine_written_in_store(
        "On completion",
        thread_schedule(ThreadCompleted, None),
        Some(before_ms),
    );
    let fired = fixture
        .wait_for_succeeded_runs(&watcher.scheduled_task_id, 1)
        .await;
    let (_, text) = accepted_input(&fixture.host, &fired);
    let line = text.lines().rev().nth(1).expect("event JSON line");
    let framed: Value = serde_json::from_str(line).unwrap();
    assert_eq!(framed["payload"]["threadId"], json!(thread));
    fixture.shutdown().await;
}

impl Fixture {
    /// A routine enabled straight in the store, bypassing the service's opt-in hook (as a restore
    /// writes it), last updated at `updated_at_ms` (default: now).
    fn routine_written_in_store(
        &self,
        title: &str,
        schedule: StoredSchedule,
        updated_at_ms: Option<i64>,
    ) -> TaskView {
        let service = self.host.scheduled_tasks();
        let view = service
            .create_task(CreateTaskRequest {
                project_id: "default".into(),
                title: title.into(),
                prompt: format!("React: {title}"),
                enabled: false,
                schedule,
                ..Default::default()
            })
            .unwrap();
        let mut task = service.get_task(&view.scheduled_task_id).unwrap().unwrap();
        task.enabled = true;
        task.updated_at_ms = updated_at_ms.unwrap_or_else(|| service.now_ms());
        service.store().lock().unwrap().update_task(&task).unwrap();
        view
    }

    /// Runs a producer routine once and returns the fresh thread its run used.
    async fn produce_thread(&self) -> String {
        let producer = self.routine_in(
            "default",
            "Producer",
            StoredSchedule::Interval {
                every_ms: 86_400_000,
            },
        );
        self.host
            .scheduled_tasks()
            .run_now(&self.host, &producer.scheduled_task_id, None)
            .await
            .unwrap();
        self.wait_for_succeeded_runs(&producer.scheduled_task_id, 1)
            .await
            .last_run
            .and_then(|run| run.thread_id)
            .expect("producer run thread")
    }
}

#[tokio::test]
async fn creating_a_thread_routine_subscribes_before_the_write_returns() {
    use crate::api::CardUpdate;
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::ApprovalRequested;
    // A recheck that never comes during the test: only the opt-in hook can subscribe.
    let fixture = Fixture::start_with(0, Duration::from_secs(600)).await;
    let routine = fixture.routine_in(
        "default",
        "On approval",
        thread_schedule(ApprovalRequested, None),
    );
    assert!(
        fixture.thread_watch.is_subscribed(),
        "the watcher subscribes before create_task returns"
    );
    // An approval opened and answered right away, before the watcher task ran again.
    let mut waiting = fake_card("approval-thread");
    waiting.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: "SECRET-SUMMARY".into(),
        request_id: None,
    });
    waiting.open_asks = 1;
    let mut answered = fake_card("approval-thread");
    answered.needs_you = None;
    answered.open_asks = 0;
    let cards = fixture.host.cards_tx();
    cards.send(CardUpdate::Changed(Arc::new(waiting))).unwrap();
    cards.send(CardUpdate::Changed(Arc::new(answered))).unwrap();
    let fired = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    let (_, text) = accepted_input(&fixture.host, &fired);
    assert!(text.contains("\"kind\":\"approval.requested\""), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
    fixture.shutdown().await;
}

#[tokio::test]
async fn a_pull_request_linked_before_the_subscription_replays_from_the_overlaid_seed() {
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::PrUpdated;
    let fixture = Fixture::start_with(0, Duration::from_secs(1)).await;
    let thread = fixture.produce_thread().await;
    // The link lives only in the forge overlay: the raw store card never lists it, and linking
    // publishes nothing the (not yet subscribed) watcher could see.
    let linked_at_ms = fixture.host.scheduled_tasks().now_ms();
    let linked_at = chrono::DateTime::from_timestamp_millis(linked_at_ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut summary: goat2_contracts::PullRequestSummary = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/pull_request_summary/open.json"
    ))
    .expect("fixture pull request summary");
    summary.updated_at = Some(linked_at);
    summary.merged_at = None;
    summary.closed_at = None;
    fixture.host.forge().link_thread_pr(
        ThreadId::new(thread.clone()),
        fixture._dir.path().to_path_buf(),
        summary,
    );
    assert!(
        fixture
            .host
            .store()
            .card(&ThreadId::new(thread.clone()))
            .unwrap()
            .pull_requests
            .is_none(),
        "the raw store card carries no pull requests"
    );
    assert!(!fixture.thread_watch.is_subscribed());
    let routine = fixture.routine_written_in_store(
        "On PR",
        thread_schedule(PrUpdated, None),
        Some(linked_at_ms),
    );
    let fired = fixture
        .wait_for_succeeded_runs(&routine.scheduled_task_id, 1)
        .await;
    let (_, text) = accepted_input(&fixture.host, &fired);
    let line = text.lines().rev().nth(1).expect("event JSON line");
    let framed: Value = serde_json::from_str(line).unwrap();
    assert_eq!(framed["kind"], "pr.updated");
    assert_eq!(framed["payload"]["threadId"], json!(thread));
    assert_eq!(framed["payload"]["pullRequest"]["state"], "open");
    fixture.shutdown().await;
}

#[tokio::test]
async fn a_card_stream_reset_after_the_last_routine_is_gone_stays_unsubscribed() {
    use crate::api::CardUpdate;
    use goat2_host_ports::scheduled_tasks::StoredThreadEventKind::ThreadCompleted;
    // No recheck during the test: only the reset handling can drop the subscription.
    let fixture = Fixture::start_with(0, Duration::from_secs(600)).await;
    let routine = fixture.routine_in(
        "default",
        "Short lived",
        thread_schedule(ThreadCompleted, None),
    );
    assert!(fixture.thread_watch.is_subscribed());
    assert!(
        fixture
            .host
            .scheduled_tasks()
            .delete_task(&routine.scheduled_task_id, None)
            .unwrap()
    );
    fixture
        .host
        .cards_tx()
        .send(CardUpdate::Reset(
            goat2_contracts::ResetReason::TooFarBehind,
        ))
        .unwrap();
    fixture.wait_for_thread_watch(false).await;
    assert_eq!(fixture.thread_watch.subscriptions(), 1);
    fixture.shutdown().await;
}
