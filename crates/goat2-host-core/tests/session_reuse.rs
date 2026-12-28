//! What a live engine session may still be used for: its access mode, native work that outlives
//! its turn, and the detail of its workflow agents. On a whole host with the fake engine.

use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandValue, ItemId, LogEvent, ProviderCapabilities, SubagentActivity,
    SubagentOrigin, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{EngineEvent, SubagentDetail};
use goat2_host_core::api::WsHost;
use goat2_host_core::core::test_hosts::{MODEL, make_host_with};
use goat2_host_core::core::{Host, HostOptions};
use goat2_host_core::engine::fake::{FakeCall, FakeEngine, FakeScript};
// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use serde_json::{Value, json};

struct Fixture {
    host: Host,
    fake: FakeEngine,
    thread: ThreadId,
    _dir: tempfile::TempDir,
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let polled = tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            // discipline-allow: test-fixed-sleep polls a condition; the 10 s timeout is only a hang guard
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(polled.is_ok(), "timed out waiting for: {what}");
}

fn frame(value: Value) -> ClientFrame {
    serde_json::from_value(value).unwrap()
}

/// The fake engine's capabilities, with an access mode that is fixed at launch or not.
fn caps(fake: &FakeEngine, switches: bool) -> ProviderCapabilities {
    use goat2_engine_api::EngineFactory;
    let mut caps = fake.capabilities();
    caps.sessions.supports_runtime_mode_switch_in_session = switches;
    caps
}

impl Fixture {
    /// A thread in full access whose first turn is sent, on an engine that switches modes in its
    /// session or not.
    async fn new(switches: bool, configure: impl FnOnce(&mut HostOptions)) -> Self {
        let script = FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        };
        let (host, dir, fake) = make_host_with(configure, script).await;
        fake.set_supports_plan_mode(true);
        fake.set_live_capabilities(Some(caps(&fake, switches)));
        let thread = host
            .command(frame(json!({
                "type": "start_thread", "reqId": "start", "clientRequestId": "start",
                "kind": "user", "title": "t", "cwd": dir.path(), "text": "first",
                "runtimeMode": "full-access",
                "modelSelection": {"instanceId": "codex", "model": MODEL}
            })))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        Self {
            host,
            fake,
            thread,
            _dir: dir,
        }
    }

    /// [Self::new] whose first turn ended.
    async fn idle(switches: bool) -> Self {
        let f = Self::new(switches, |opts| opts.plan_mode_enabled = true).await;
        f.finish(1).await;
        f
    }

    async fn change(&self, key: &str, mut fields: Value) {
        fields["type"] = json!("change_thread");
        fields["reqId"] = json!(key);
        fields["clientRequestId"] = json!(key);
        fields["threadId"] = json!(self.thread);
        self.host.command(frame(fields)).await.unwrap();
    }

    async fn send(&self, key: &str) {
        self.host
            .command(frame(json!({
                "type": "send_input", "reqId": key, "clientRequestId": key,
                "threadId": self.thread, "text": key, "mode": "followup"
            })))
            .await
            .unwrap();
    }

    /// Ends the running turn, the thread's `runs`th.
    async fn finish(&self, runs: usize) {
        until("the running turn", || {
            self.host
                .runtime_of(&self.thread)
                .is_some_and(|rt| rt.active_run.is_some())
                && self.fake.active_turn(&self.thread).is_some()
        })
        .await;
        assert!(self.fake.finish_turn(&self.thread, "done"));
        until("the run's end", || {
            self.runs() == runs
                && self
                    .host
                    .runtime_of(&self.thread)
                    .is_some_and(|rt| !rt.busy && rt.active_run.is_none())
        })
        .await;
    }

    async fn turn(&self, key: &str, runs: usize) {
        self.send(key).await;
        self.finish(runs).await;
    }

    fn events(&self) -> Vec<LogEvent> {
        let lines = self.host.store().read_after(&self.thread, 0).unwrap();
        lines.into_iter().map(|line| line.event).collect()
    }

    fn runs(&self) -> usize {
        let ended = |event: &LogEvent| matches!(event, LogEvent::RunFinished(_));
        self.events().iter().filter(|event| ended(event)).count()
    }

    /// What the engine was asked, in order: process starts (with whether they resume), stops, turns,
    /// continuations, modes set between turns and goal changes.
    fn calls(&self) -> Vec<String> {
        self.fake
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                FakeCall::Start { resume: None, .. } => Some("start".into()),
                FakeCall::Start { .. } => Some("resume".into()),
                FakeCall::Shutdown { .. } => Some("stop".into()),
                FakeCall::Turn { texts, .. } => Some(texts.join("|")),
                FakeCall::Continuation { .. } => Some("continuation".into()),
                FakeCall::SetConfig { runtime_mode, .. } => Some(runtime_mode.as_str().into()),
                FakeCall::GoalControl { .. } => Some("goal".into()),
                _ => None,
            })
            .collect()
    }

    async fn item(&self, key: &str, id: &str, run: Option<&str>) -> Result<CommandValue, String> {
        let mut read = json!({
            "type": "get_turn_item", "reqId": key, "clientRequestId": key,
            "threadId": self.thread, "itemId": id
        });
        if let Some(run) = run {
            read["runId"] = json!(run);
        }
        let answer = self.host.command(frame(read)).await;
        answer.map_err(|error| error.message)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_fixed_at_launch_takes_a_new_process_that_resumes_the_conversation() {
    let f = Fixture::idle(false).await;
    f.turn("same mode", 2).await;
    assert_eq!(f.calls(), ["start", "first", "same mode"]);

    f.change("ask", json!({"runtimeMode": "approval-required"}))
        .await;
    f.turn("asks", 3).await;
    let respawned = ["start", "first", "same mode", "stop", "resume", "asks"];
    assert_eq!(f.calls(), respawned, "never the full-access process");
    f.turn("asks again", 4).await;
    assert_eq!(f.calls().len(), respawned.len() + 1, "one restart only");
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entering_and_leaving_plan_takes_a_new_process_when_modes_are_fixed_at_launch() {
    let f = Fixture::idle(false).await;
    f.change("plan", json!({"interactionMode": "plan"})).await;
    f.turn("plan it", 2).await;
    f.change("default", json!({"interactionMode": "default"}))
        .await;
    f.turn("do it", 3).await;
    let calls = [
        "start", "first", "stop", "resume", "plan it", "stop", "resume", "do it",
    ];
    assert_eq!(f.calls(), calls);
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_that_switches_modes_in_its_session_keeps_its_process() {
    let f = Fixture::idle(true).await;
    f.change("ask", json!({"runtimeMode": "approval-required"}))
        .await;
    f.turn("asks", 2).await;
    assert_eq!(f.calls(), ["start", "first", "asks"]);

    // The switch was recorded: that this session can switch no further is no reason to restart it.
    f.fake.set_live_capabilities(Some(caps(&f.fake, false)));
    f.turn("asks again", 3).await;
    assert_eq!(f.calls(), ["start", "first", "asks", "asks again"]);
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_cannot_resume_is_not_replaced() {
    let f = Fixture::idle(false).await;
    f.fake.set_resumable(&f.thread, false);
    f.change("ask", json!({"runtimeMode": "approval-required"}))
        .await;
    f.turn("asks", 2).await;
    assert_eq!(f.calls(), ["start", "first", "asks"]);
    f.host.shutdown().await;
}

/// A continuation is the rest of a turn the process already runs. It says nothing about the mode that
/// process was started in, so the next message still gets a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_keeps_the_process_and_the_next_message_replaces_it() {
    let f = Fixture::idle(false).await;
    f.change("ask", json!({"runtimeMode": "approval-required"}))
        .await;
    assert!(f.fake.emit(
        &f.thread,
        EngineEvent::ContinuationRequested {
            key: "wake".into(),
            text: "background work ended".into(),
            trigger: None,
        },
    ));
    f.finish(2).await;
    assert_eq!(f.calls(), ["start", "first", "continuation"]);
    f.turn("asks", 3).await;
    let calls = ["start", "first", "continuation", "stop", "resume", "asks"];
    assert_eq!(f.calls(), calls);
    f.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_changed_while_the_process_starts_never_runs_on_it() {
    for switches in [false, true] {
        let f = Fixture::new(switches, |_| {}).await;
        f.finish(1).await;
        f.fake.mark_exited(&f.thread);
        f.fake.hold_starts(true);
        f.send("next").await;
        until("the held start", || f.fake.starts_in_flight() == 1).await;
        f.change("ask", json!({"runtimeMode": "approval-required"}))
            .await;
        f.fake.hold_starts(false);
        f.finish(2).await;
        let calls: &[&str] = match switches {
            false => &["start", "first", "stop", "resume", "stop", "resume", "next"],
            true => &["start", "first", "stop", "resume", "next"],
        };
        assert_eq!(f.calls(), calls, "switches in its session: {switches}");
        f.host.shutdown().await;
    }
}

/// A resumed goal carries no settings: the session must have the thread's mode before it goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_resumes_only_in_the_mode_the_thread_asks_for() {
    let f = Fixture::idle(true).await;
    f.fake.set_takes_settings(false);
    f.change("ask", json!({"runtimeMode": "approval-required"}))
        .await;
    until("the refusal", || {
        let told = |event: &LogEvent| matches!(event, LogEvent::UserNotified(_));
        f.events().iter().any(told)
    })
    .await;
    let resume = |key: &str| {
        f.host.command(frame(json!({
            "type": "goal_control", "reqId": key, "clientRequestId": key,
            "threadId": f.thread, "action": "resume"
        })))
    };
    let refused = resume("refused").await.map(|_| f.calls());
    let refused = refused.expect_err("the old mode").message;
    assert!(refused.contains("this mode is refused"), "{refused}");
    assert_eq!(f.calls(), ["start", "first"]);

    f.fake.set_takes_settings(true);
    resume("taken").await.unwrap();
    assert_eq!(f.calls(), ["start", "first", "approval-required", "goal"]);
    f.host.shutdown().await;
}

fn subagent(id: &str, thread: &ThreadId, prompt: &str) -> TurnItem {
    TurnItem {
        id: ItemId::new(format!("item-{id}")),
        thread_id: thread.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 1,
        status: TurnItemStatus::Running,
        title: None,
        started_at: None,
        completed_at: None,
        updated_at: "2026-12-27T00:00:00Z".into(),
        body: TurnItemBody::Subagent {
            subagent_id: id.into(),
            origin: SubagentOrigin::ProviderNative,
            driver: "codex".into(),
            provider_instance_id: "codex".into(),
            child_thread_id: None,
            child_session_id: None,
            model: None,
            duration_ms: None,
            prompt: prompt.into(),
            progress: None,
            result: None,
            workflow: None,
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_started_after_its_turn_is_shown_on_that_run_without_secrets() {
    let f = Fixture::new(true, |_| {}).await;
    until("the turn", || f.fake.active_turn(&f.thread).is_some()).await;
    let turn = f.fake.active_turn(&f.thread).unwrap();
    f.finish(1).await;
    let run = f.events().into_iter().find_map(|event| match event {
        LogEvent::RunStarted(started) => Some(started.run_id),
        _ => None,
    });

    let secret = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ";
    let item = subagent("late", &f.thread, &format!("use {secret}"));
    assert!(f.fake.emit(
        &f.thread,
        EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: Box::new(item),
        },
    ));
    until("the row", || !f.host.running_items(&f.thread).is_empty()).await;
    let rows = f.host.running_items(&f.thread);
    assert_eq!(rows.len(), 1);
    assert_eq!((&rows[0].run_id, rows[0].id.as_str()), (&run, "item-late"));
    let shown = serde_json::to_string(&*rows[0]).unwrap();
    assert!(!shown.contains(secret), "{shown}");

    // The row that is stored in the end says no more than the live one.
    let mut done = subagent("late", &f.thread, &format!("use {secret}"));
    done.status = TurnItemStatus::Completed;
    if let TurnItemBody::Subagent { result, .. } = &mut done.body {
        *result = Some(format!("used {secret}"));
    }
    assert!(f.fake.emit(
        &f.thread,
        EngineEvent::ItemCompleted {
            turn_id: turn,
            item: Box::new(done),
            locator: None,
        },
    ));
    let stored = || {
        f.events().into_iter().find_map(|event| match event {
            LogEvent::ItemCompleted(done) if done.item.id.as_str() == "item-late" => {
                Some(serde_json::to_string(&done.item).unwrap())
            }
            _ => None,
        })
    };
    until("the stored row", || stored().is_some()).await;
    let stored = stored().unwrap();
    assert!(!stored.contains(secret), "{stored}");

    // A turn this session did not start has no run to show it on.
    let stray = subagent("stray", &f.thread, "look");
    assert!(f.fake.emit(
        &f.thread,
        EngineEvent::ItemStarted {
            turn_id: "another-turn".into(),
            item: Box::new(stray),
        },
    ));
    f.turn("next", 2).await;
    assert!(
        f.host
            .running_items(&f.thread)
            .iter()
            .all(|row| row.id.as_str() != "item-stray")
    );
    f.host.shutdown().await;
}

fn detail(result: &str) -> SubagentDetail {
    SubagentDetail {
        activity: SubagentActivity {
            steps: Vec::new(),
            truncated: false,
        },
        result: Some(result.into()),
        model: Some("agent-model".into()),
        duration_ms: Some(1200),
    }
}

/// A workflow's agents have no turn item of their own: the live session knows them by their id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_agent_without_an_item_is_read_from_the_live_session() {
    let f = Fixture::new(true, |_| {}).await;
    until("the turn", || f.fake.active_turn(&f.thread).is_some()).await;
    let turn = f.fake.active_turn(&f.thread).unwrap();
    f.fake.set_subagent_detail("agent-1", detail("found it"));
    let workflow = json!({
        "taskId": "wf", "status": "running",
        "agents": [{"index": 0, "label": "Reviewer", "state": "running", "agentId": "agent-1"}]
    });
    assert!(f.fake.emit(
        &f.thread,
        EngineEvent::SubagentUpdate {
            turn_id: Some(turn),
            subagent_id: "wf".into(),
            status: TurnItemStatus::Running,
            title: Some("review".into()),
            progress: None,
            detail: Some(Box::new(goat2_engine_api::SubagentUpdateDetail {
                workflow: Some(serde_json::from_value(workflow).unwrap()),
                ..Default::default()
            })),
        },
    ));
    until("the live workflow", || {
        f.host.live_work(&f.thread).is_some()
    })
    .await;

    let value = f.item("agent", "agent-1", None).await.unwrap();
    assert!(value.subagent_activity.is_some());
    let item = value.turn_item.unwrap();
    assert_eq!(
        (item.id.as_str(), &item.status, item.title.as_deref()),
        ("agent-1", &TurnItemStatus::Running, Some("Reviewer"))
    );
    let TurnItemBody::Subagent {
        subagent_id,
        result,
        model,
        duration_ms,
        ..
    } = &item.body
    else {
        panic!("not a subagent: {item:?}");
    };
    assert_eq!(subagent_id, "agent-1");
    assert_eq!(result.as_deref(), Some("found it"));
    assert_eq!(model.as_deref(), Some("agent-model"));
    assert_eq!(*duration_ms, Some(1200));

    let run = item.run_id.expect("the run of its workflow");
    let own = f.item("own run", "agent-1", Some(run.as_str())).await;
    assert!(own.unwrap().turn_item.is_some());
    let other = f.item("other run", "agent-1", Some("run_other")).await;
    assert_eq!(other.unwrap_err(), "item not found");

    // Nobody knows this one.
    let unknown = f.item("unknown", "agent-2", None).await;
    assert_eq!(unknown.unwrap_err(), "item not found");
    f.host.shutdown().await;
}

/// Asking for an item in a run it does not belong to stays "not found", also when the session could
/// describe that item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_of_another_run_is_not_read_from_the_session() {
    let f = Fixture::idle(true).await;
    let stored = f.events().into_iter().find_map(|event| match event {
        LogEvent::ItemCompleted(done) => Some(done.item.id),
        _ => None,
    });
    let stored = stored.expect("the turn's answer");
    f.fake
        .set_subagent_detail(stored.as_str(), detail("other run"));
    let other = f.item("other", stored.as_str(), Some("run_other")).await;
    assert_eq!(other.unwrap_err(), "item not found");
    f.host.shutdown().await;
}
