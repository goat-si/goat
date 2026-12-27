//! Workflow runs against the driver's own state: liveness, the wake lease, what the host is told, who
//! owns a command or a request, and live option changes.

use super::flag_settings::flag_settings_change;
use super::tool_redaction_tests::test_inner_with_events;
use super::workflows::{REPORT_GRACE, WAKE_LEASE, parse_launch};
use super::*;

pub(super) const RUN: &str = "wf-task";
pub(super) const CALL: &str = "toolu_wf";

pub(super) const SESSION: &str = "11111111-2222-4333-8444-555555555555";

pub(super) struct Fixture {
    pub(super) inner: Arc<Inner>,
    events: mpsc::UnboundedReceiver<EngineEvent>,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let (inner, events) = test_inner_with_events("goat-session-tok-123", &["topsecret-9"]);
        Self {
            inner: Arc::new(inner),
            events,
        }
    }

    /// A session whose Claude home is `home`.
    pub(super) fn at_home(home: &std::path::Path) -> Self {
        let (mut inner, events) = test_inner_with_events("goat-session-tok-123", &["topsecret-9"]);
        let home = home.to_str().unwrap().to_owned();
        inner.launch.env.push(("CLAUDE_CONFIG_DIR".into(), home));
        inner.state.get_mut().unwrap().session_id = SESSION.into();
        Self {
            inner: Arc::new(inner),
            events,
        }
    }

    pub(super) fn send(&self, frame: Value) {
        let mut state = self.inner.state.lock().unwrap();
        self.inner.on_message(&mut state, &frame);
    }

    pub(super) fn system(&self, subtype: &str, more: Value) {
        let mut frame = json!({"type": "system", "subtype": subtype});
        let fields = frame.as_object_mut().unwrap();
        fields.extend(more.as_object().cloned().unwrap());
        self.send(frame);
    }

    pub(super) fn begin_turn(&self, id: &str) {
        let mut state = self.inner.state.lock().unwrap();
        state.turn = Some(Turn::new(id.into(), None, None, None));
    }

    pub(super) fn end_turn(&self) {
        self.send(
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "ok"}),
        );
    }

    /// A run launched by a `Workflow` call of turn `turn-1`.
    pub(super) fn launch(&self, transcript_dir: &str) {
        self.begin_turn("turn-1");
        self.send(
            json!({"type": "assistant", "message": {"id": "m1", "content": [
            {"type": "tool_use", "id": CALL, "name": "Workflow",
             "input": {"name": "review", "description": "Review the crate"}}]}}),
        );
        self.start_run();
        self.send(json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": CALL, "content": "Workflow launched."}]},
            "tool_use_result": {"status": "async_launched", "taskId": RUN, "taskType": "local_workflow",
                "workflowName": "review", "runId": "wf_run_1", "transcriptDir": transcript_dir,
                "scriptPath": "/scripts/review.js"}}));
    }

    pub(super) fn start_run(&self) {
        self.system(
            "task_started",
            json!({"task_id": RUN, "tool_use_id": CALL,
            "task_type": "local_workflow", "workflow_name": "review", "description": "Review"}),
        );
    }

    pub(super) fn progress(&self, agents: Value) {
        self.system(
            "task_progress",
            json!({"task_id": RUN, "tool_use_id": CALL,
            "description": "Review", "workflow_progress": agents}),
        );
    }

    pub(super) fn notify(&self, status: &str) {
        self.system(
            "task_notification",
            json!({"task_id": RUN, "tool_use_id": CALL,
            "status": status, "summary": "Closing words", "output_file": ""}),
        );
    }

    pub(super) fn busy(&self) -> bool {
        self.inner.has_pending_background_work()
    }

    pub(super) fn drain(&mut self) -> Vec<EngineEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    pub(super) fn session(&self) -> ClaudeSession {
        ClaudeSession {
            inner: Arc::clone(&self.inner),
        }
    }
}

pub(super) fn member(index: u64, id: &str, state: &str) -> Value {
    let mut entry = json!({"type": "workflow_agent", "index": index, "label": format!("review:{index}"),
        "state": state, "phaseIndex": 1, "phaseTitle": "Review"});
    if !id.is_empty() {
        entry["agentId"] = json!(id);
    }
    if state == "start" {
        entry["startedAt"] = json!(1000);
    }
    entry
}

/// (id, status) of every subagent update, in order.
fn updates(events: &[EngineEvent]) -> Vec<(String, TurnItemStatus)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                ..
            } => Some((subagent_id.clone(), status.clone())),
            _ => None,
        })
        .collect()
}

pub(super) fn completed_items(events: &[EngineEvent]) -> Vec<TurnItem> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => Some((**item).clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_running_workflow_keeps_the_process_and_refuses_a_reopen() {
    // Each frame that can be the first to show a run is enough.
    for shown_by in ["task_started", "launch", "roster", "progress"] {
        let f = Fixture::new();
        assert!(!f.busy());
        match shown_by {
            "task_started" => f.start_run(),
            "launch" => {
                f.begin_turn("turn-1");
                f.send(
                    json!({"type": "assistant", "message": {"id": "m", "content": [
                    {"type": "tool_use", "id": CALL, "name": "Workflow", "input": {}}]}}),
                );
                f.send(json!({"type": "user", "message": {"content": [
                    {"type": "tool_result", "tool_use_id": CALL, "content": "ok"}]},
                    "tool_use_result": {"status": "remote_launched", "taskId": RUN,
                        "taskType": "remote_agent"}}));
                f.end_turn();
            }
            "roster" => f.system(
                "background_tasks_changed",
                json!({"tasks": [
                {"task_id": RUN, "task_type": "local_workflow", "description": "Review"}]}),
            ),
            _ => f.progress(json!([member(1, "a1", "start")])),
        }
        assert!(f.busy(), "{shown_by}");
        assert!(
            f.inner.bump_generation_unless_background().is_none(),
            "{shown_by}"
        );
        assert_eq!(f.inner.reopen_refusal(), WORKFLOW_BLOCKS_REOPEN);
        assert!(
            f.session()
                .should_defer_idle_cleanup(MAX_IDLE_PIN * 2, MAX_IDLE_PIN)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_wake_lease_ends_with_claudes_own_turn_or_runs_out() {
    let f = Fixture::new();
    f.launch("/t");
    f.end_turn();
    f.notify("completed");
    assert!(f.busy(), "kept for the summary turn");
    assert!(f.inner.bump_generation_unless_background().is_none());
    // Claude's own turn begins: the held wake keeps the process now, not the lease.
    f.system("init", json!({}));
    {
        let mut state = f.inner.state.lock().unwrap();
        assert!(state.wake_lease.is_none() && state.wake.is_some());
        state.wake = None;
    }
    assert!(!f.busy());

    let quiet = Fixture::new();
    quiet.launch("/t");
    quiet.end_turn();
    quiet.notify("failed");
    tokio::time::advance(WAKE_LEASE - Duration::from_millis(1)).await;
    assert!(quiet.busy());
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(
        !quiet.busy(),
        "no turn came, and the session is not stuck working"
    );
    assert!(quiet.inner.bump_generation_unless_background().is_some());
}

#[test]
fn a_run_the_user_stopped_leaves_no_lease() {
    for reported in ["stopped", "failed"] {
        let mut f = Fixture::new();
        f.launch("/t");
        f.end_turn();
        f.progress(json!([member(1, "a1", "error"), member(2, "a2", "start")]));
        assert_eq!(
            f.inner.note_user_stop(CALL).unwrap(),
            RUN,
            "by the id the host shows"
        );
        f.drain();
        f.notify(reported);
        assert!(!f.busy(), "{reported}");
        let told = updates(&f.drain());
        assert!(
            told.contains(&("a2".into(), TurnItemStatus::Cancelled)),
            "{told:?}"
        );
        assert!(
            told.contains(&(CALL.into(), TurnItemStatus::Cancelled)),
            "{told:?}"
        );
        let run = &f.session().workflows()[0];
        assert!(run.stopped_by_user);
        assert_eq!((run.phases[0].failed, run.phases[0].stopped), (1, 1));
        assert!(matches!(
            f.inner.note_user_stop(CALL),
            Err(EngineError::Unavailable(_))
        ));
    }
    // It finished before the stop reached it: Claude still answers it.
    let f = Fixture::new();
    f.launch("/t");
    f.end_turn();
    f.inner.note_user_stop(RUN).unwrap();
    f.notify("completed");
    assert!(f.busy());
    assert!(!f.session().workflows()[0].stopped_by_user);
}

#[test]
fn the_launch_row_stays_open_until_the_run_ends() {
    let mut f = Fixture::new();
    f.launch("/t");
    let events = f.drain();
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemStarted { item, .. } => Some(item),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].status, TurnItemStatus::Running);
    assert!(
        matches!(&started[0].body, TurnItemBody::Subagent { subagent_id, .. } if subagent_id == CALL)
    );
    assert!(
        completed_items(&events).is_empty(),
        "the launch answer closes nothing"
    );
    let (ordinal, at) = (started[0].ordinal, started[0].started_at.clone());

    f.end_turn();
    f.drain();
    f.begin_turn("turn-2");
    f.system(
        "task_updated",
        json!({"task_id": RUN, "patch": {"status": "completed"}}),
    );
    let ended = f.drain();
    assert!(
        completed_items(&ended).is_empty(),
        "the closing words are still to come"
    );
    assert_eq!(
        updates(&ended),
        vec![(CALL.into(), TurnItemStatus::Completed)]
    );
    f.notify("completed");
    let events = f.drain();
    let items = completed_items(&events);
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].ordinal, &items[0].started_at), (ordinal, &at));
    assert_eq!(
        items[0].provider_turn_id.as_deref(),
        Some("turn-1"),
        "the turn that launched it"
    );
    assert!(
        matches!(&items[0].body, TurnItemBody::Subagent { result: Some(text), .. } if text == "Closing words")
    );
    f.notify("completed");
    assert!(completed_items(&f.drain()).is_empty(), "once");
}

#[test]
fn a_subagent_shows_as_running_when_it_is_launched() {
    let mut f = Fixture::new();
    f.begin_turn("turn-1");
    f.send(
        json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Agent",
         "input": {"description": "Look", "prompt": "Look with topsecret-9"}}]}}),
    );
    let events = f.drain();
    let Some(EngineEvent::ItemStarted { item, .. }) = events.first() else {
        panic!("{events:?}");
    };
    let TurnItemBody::Subagent { prompt, .. } = &item.body else {
        panic!("{:?}", item.body);
    };
    assert!(!prompt.contains("topsecret-9"), "{prompt}");
    f.send(json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_a", "content": "Found it"}]}}));
    let done = completed_items(&f.drain());
    assert_eq!(done[0].ordinal, item.ordinal);
    assert!(
        matches!(&done[0].body, TurnItemBody::Subagent { result: Some(text), .. } if text == "Found it")
    );
}

#[test]
fn each_agent_is_told_under_its_own_id() {
    let mut f = Fixture::new();
    f.launch("/t");
    f.drain();
    f.progress(json!([
        {"type": "workflow_phase", "index": 1, "title": "Review"},
        member(1, "a1", "start"), member(2, "a2", "start"), member(3, "", "queued"),
    ]));
    let events = f.drain();
    assert_eq!(
        updates(&events),
        vec![
            ("a1".into(), TurnItemStatus::Running),
            ("a2".into(), TurnItemStatus::Running),
            (CALL.into(), TurnItemStatus::Running),
        ],
        "a waiting member without an agent is only counted"
    );
    assert!(
        matches!(events.last(), Some(EngineEvent::SubagentUpdate { progress: Some(p), turn_id: Some(t), .. })
        if p == "Review 0/3 · 2 running · 1 queued" && t == "turn-1")
    );
    f.progress(json!([member(1, "a1", "start"), member(2, "a2", "start")]));
    assert!(f.drain().is_empty(), "nothing changed, nothing said");
    // The second member is retried by another agent, which waits before it runs.
    let mut retry = member(2, "", "start");
    retry["attempt"] = json!(2);
    retry.as_object_mut().unwrap().remove("startedAt");
    f.progress(json!([retry]));
    assert!(updates(&f.drain()).contains(&("a2".into(), TurnItemStatus::Failed)));
    let mut runs = member(2, "a2b", "start");
    runs["attempt"] = json!(2);
    f.progress(json!([runs]));
    assert!(updates(&f.drain()).contains(&("a2b".into(), TurnItemStatus::Running)));
    f.end_turn();
    f.drain();
    f.notify("completed");
    let told = updates(&f.drain());
    for id in ["a1", "a2b", CALL] {
        assert!(
            told.contains(&(id.into(), TurnItemStatus::Completed)),
            "{id}: {told:?}"
        );
    }
}

#[test]
fn frames_of_an_agent_inside_a_run_never_count_as_the_chats_subagents() {
    let mut f = Fixture::new();
    f.launch("/t");
    f.drain();
    f.system(
        "task_started",
        json!({"task_id": "child", "parent_task_id": RUN,
        "task_type": "local_agent", "description": "audit"}),
    );
    // Another one that names only the shared call.
    f.system(
        "task_started",
        json!({"task_id": "child-2", "tool_use_id": CALL,
        "task_type": "local_agent", "description": "audit 2"}),
    );
    f.system(
        "task_progress",
        json!({"task_id": "child", "description": "audit",
        "last_tool_name": "Grep", "usage": {"total_tokens": 5, "tool_uses": 1, "duration_ms": 2}}),
    );
    let events = f.drain();
    let told = updates(&events);
    assert!(told.contains(&("child".into(), TurnItemStatus::Running)));
    assert!(told.contains(&("child-2".into(), TurnItemStatus::Running)));
    assert!(events.iter().any(
        |event| matches!(event, EngineEvent::SubagentUpdate { subagent_id, progress: Some(p), .. }
        if subagent_id == "child" && p.starts_with("Grep: audit"))
    ));
    assert!(f.inner.state.lock().unwrap().live_subagent_tasks.is_empty());
    f.end_turn();
    f.notify("completed");
    f.drain();
    // A straggler of the ended run changes nothing.
    f.system(
        "task_progress",
        json!({"task_id": "child", "description": "audit"}),
    );
    assert!(f.drain().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_run_missing_from_the_roster_ends_only_after_a_grace() {
    let roster = |f: &Fixture, listed: bool| {
        let tasks = if listed {
            json!([{"task_id": RUN, "task_type": "local_workflow", "description": "Review"}])
        } else {
            json!([])
        };
        f.system("background_tasks_changed", json!({"tasks": tasks}));
    };
    let settle = |f: &Fixture| {
        let mut state = f.inner.state.lock().unwrap();
        f.inner.settle_overdue_workflows(&mut state);
    };
    let running = || {
        let mut f = Fixture::new();
        f.launch("/t");
        f.end_turn();
        // A roster from before the run was listed says nothing about it.
        roster(&f, false);
        assert!(f.session().workflows()[0].end_reason.is_none());
        roster(&f, true);
        f.drain();
        f
    };
    // The empty list can come before the closing notification, which still decides.
    let mut f = running();
    roster(&f, false);
    settle(&f);
    assert!(f.busy() && f.drain().is_empty());
    f.notify("completed");
    assert_eq!(
        completed_items(&f.drain())[0].status,
        TurnItemStatus::Completed
    );
    assert!(f.busy(), "and the wake lease is armed");

    // The same between a terminal update and its closing words.
    let mut f = running();
    f.system(
        "task_updated",
        json!({"task_id": RUN, "patch": {"status": "completed"}}),
    );
    roster(&f, false);
    settle(&f);
    assert!(completed_items(&f.drain()).is_empty());
    tokio::time::advance(REPORT_GRACE).await;
    settle(&f);
    assert_eq!(
        completed_items(&f.drain())[0].status,
        TurnItemStatus::Completed
    );

    // Listed again, or heard of again: it runs.
    let f = running();
    roster(&f, false);
    roster(&f, true);
    tokio::time::advance(REPORT_GRACE).await;
    assert!(f.busy());
    roster(&f, false);
    f.progress(json!([member(1, "a1", "start")]));
    tokio::time::advance(REPORT_GRACE).await;
    assert!(f.busy());

    // Nothing more comes: it is over, also for a reopen that asks first.
    let mut f = running();
    roster(&f, false);
    tokio::time::advance(REPORT_GRACE - Duration::from_millis(1)).await;
    assert!(f.busy() && f.inner.bump_generation_unless_background().is_none());
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(!f.busy());
    assert!(f.inner.bump_generation_unless_background().is_some());
    assert_eq!(
        completed_items(&f.drain())[0].status,
        TurnItemStatus::Interrupted
    );
    f.start_run();
    assert!(!f.busy(), "a late start does not revive it");
}

/// The replaced process can no longer send the closing words, and its exit settles nothing.
#[test]
fn a_replaced_process_closes_the_row_of_an_ended_run() {
    for forced in [false, true] {
        let mut f = Fixture::new();
        f.launch("/t");
        f.end_turn();
        f.drain();
        f.system(
            "task_updated",
            json!({"task_id": RUN, "patch": {"status": "cancelled"}}),
        );
        assert!(completed_items(&f.drain()).is_empty());
        if forced {
            f.inner.bump_generation();
        } else {
            assert!(f.inner.bump_generation_unless_background().is_some());
        }
        let ended = completed_items(&f.drain());
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].status, TurnItemStatus::Cancelled);
    }
}

#[tokio::test(start_paused = true)]
async fn an_overdue_report_is_noticed_without_another_frame() {
    let mut f = Fixture::new();
    f.launch("/t");
    f.end_turn();
    f.drain();
    let listed = json!([{"task_id": RUN, "task_type": "local_workflow"}]);
    for tasks in [listed, json!([])] {
        let line = json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks});
        f.inner.on_line(0, &line.to_string());
    }
    // discipline-allow: test-fixed-sleep the clock is paused, so this advances it past the grace at once
    tokio::time::sleep(REPORT_GRACE + Duration::from_millis(10)).await;
    assert_eq!(
        completed_items(&f.drain())[0].status,
        TurnItemStatus::Interrupted
    );
    assert!(f.inner.state.lock().unwrap().report_watch.is_none());
}

#[test]
fn a_resumed_task_is_followed_again() {
    let f = Fixture::new();
    let start = |run: &str| {
        f.system(
            "task_started",
            json!({"task_id": RUN, "run_id": run, "task_type": "local_workflow"}),
        )
    };
    start("run-1");
    f.system(
        "task_notification",
        json!({"task_id": RUN, "run_id": "run-1", "status": "stopped"}),
    );
    assert!(!f.busy());
    start("run-1");
    assert!(!f.busy());
    start("run-2");
    assert!(f.busy());
    f.system(
        "task_notification",
        json!({"task_id": RUN, "run_id": "run-1", "status": "stopped"}),
    );
    assert!(f.busy(), "the older run's end is late");
}

#[test]
fn commands_inside_a_workflow_are_the_workflows() {
    let bash = |id: &str, more: Value| {
        let mut task = json!({"task_id": id, "task_type": "local_bash", "is_backgrounded": true});
        task.as_object_mut()
            .unwrap()
            .extend(more.as_object().cloned().unwrap());
        task
    };
    let commands = |f: &Fixture| f.inner.state.lock().unwrap().background_commands.clone();
    let mut f = Fixture::new();
    f.launch("/t");
    f.drain();
    f.system(
        "task_started",
        json!({"task_id": "sub", "tool_use_id": "toolu_sub", "task_type": "local_agent"}),
    );
    f.system(
        "task_started",
        bash("inside", json!({"owned_by_subagent": true})),
    );
    f.system(
        "task_started",
        bash(
            "of-run",
            json!({"owned_by_subagent": true, "parent_task_id": RUN}),
        ),
    );
    f.system(
        "task_started",
        bash(
            "unknown-parent",
            json!({"owned_by_subagent": true, "parent_task_id": "gone"}),
        ),
    );
    f.system("task_started", bash("mine", json!({})));
    f.system(
        "task_started",
        bash(
            "of-subagent",
            json!({"owned_by_subagent": true, "parent_task_id": "sub"}),
        ),
    );
    let own: BTreeSet<String> = ["mine".to_owned(), "of-subagent".to_owned()].into();
    assert_eq!(commands(&f), own);
    assert!(f.drain().is_empty(), "no row in the chat");
    // A roster replaces both sets and may leave the owner out.
    f.system(
        "background_tasks_changed",
        json!({"tasks": [
            {"task_id": RUN, "task_type": "local_workflow"},
            bash("inside", json!({})), bash("unknown-parent", json!({})), bash("mine", json!({})),
            bash("new-inside", json!({"owned_by_subagent": true})),
        ]}),
    );
    assert_eq!(commands(&f), ["mine".to_owned()].into());
    f.system(
        "task_notification",
        json!({"task_id": "inside", "status": "completed"}),
    );
    f.system(
        "task_updated",
        json!({"task_id": "unknown-parent", "patch": {"status": "killed"}}),
    );
    // A second run may own them too: the first one's end releases nothing.
    f.system(
        "task_started",
        json!({"task_id": "wf-2", "task_type": "local_workflow"}),
    );
    f.system(
        "task_started",
        bash("either", json!({"owned_by_subagent": true})),
    );
    f.notify("stopped");
    assert_eq!(
        commands(&f),
        ["mine".to_owned(), "new-inside".to_owned()].into()
    );
    f.system(
        "task_notification",
        json!({"task_id": "wf-2", "status": "stopped"}),
    );
    assert_eq!(
        commands(&f),
        [
            "either".to_owned(),
            "mine".to_owned(),
            "new-inside".to_owned()
        ]
        .into(),
        "what still runs is the chat's again"
    );
    f.system(
        "task_started",
        bash("after", json!({"owned_by_subagent": true})),
    );
    assert!(commands(&f).contains("after"), "no workflow, no claim");
}

#[test]
fn a_crash_ends_runs_as_interrupted_and_keeps_the_resume_handles() {
    let mut f = Fixture::new();
    f.launch("/t");
    f.progress(json!([member(1, "a1", "start"), member(2, "a2", "done")]));
    f.end_turn();
    f.drain();
    f.inner
        .settle_exit(None, "Claude exited: bad token topsecret-9");
    let events = f.drain();
    assert_eq!(
        updates(&events),
        vec![
            ("a1".into(), TurnItemStatus::Interrupted),
            (CALL.into(), TurnItemStatus::Interrupted),
        ]
    );
    let items = completed_items(&events);
    assert_eq!(items[0].status, TurnItemStatus::Interrupted);
    let TurnItemBody::Subagent {
        result: Some(result),
        ..
    } = &items[0].body
    else {
        panic!("{:?}", items[0].body);
    };
    assert!(
        result.contains("session_restarted") && result.contains("wf_run_1"),
        "{result}"
    );
    assert!(!format!("{events:?}").contains("topsecret-9"));
    assert!(!f.busy());
    let run = &f.session().workflows()[0];
    assert_eq!(run.run_id.as_deref(), Some("wf_run_1"));
    assert_eq!(run.script_path.as_deref(), Some("/scripts/review.js"));
    assert!(
        run.end_reason
            .as_deref()
            .unwrap()
            .starts_with("session_restarted: ")
    );
}

#[test]
fn a_failed_launch_opens_no_run() {
    let mut f = Fixture::new();
    f.begin_turn("turn-1");
    f.send(
        json!({"type": "assistant", "message": {"id": "m", "content": [
        {"type": "tool_use", "id": CALL, "name": "Workflow", "input": {"script": "bad("}}]}}),
    );
    f.send(json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": CALL, "content": "SyntaxError"}]},
        "tool_use_result": {"status": "async_launched", "taskId": "", "error": "SyntaxError"}}));
    assert!(!f.busy());
    assert_eq!(completed_items(&f.drain()).len(), 1);
    // Another tool's result cannot open one by looking like a launch.
    let spoof = json!({"status": "async_launched", "taskId": "t", "runId": "r"});
    assert!(parse_launch("mcp__x__y", Some(&spoof)).is_none());
    assert!(parse_launch("Agent", Some(&spoof)).is_none());
}

#[tokio::test]
async fn details_come_from_transcripts_and_previews() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path().join("projects/p/subagents/workflows/wf_run_1");
    std::fs::create_dir_all(&runs).unwrap();
    let line = json!({"type": "assistant", "uuid": "u", "timestamp": "2026-12-27T00:00:00Z",
        "message": {"model": "claude-opus-5", "content": [{"type": "text", "text": "Read topsecret-9"}]}});
    std::fs::write(runs.join("workflow-agent-a1.jsonl"), format!("{line}\n")).unwrap();
    let tasks = dir.path().join(SESSION).join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let output = tasks.join(format!("{RUN}.output"));
    std::fs::write(
        &output,
        json!({"workflowProgress": [member(2, "a2", "error")]}).to_string(),
    )
    .unwrap();
    let f = Fixture::at_home(dir.path());
    f.launch(runs.to_str().unwrap());
    let mut second = member(2, "a2", "start");
    second["promptPreview"] = json!("Second prompt");
    f.progress(json!([member(1, "a1", "start"), second]));
    let session = f.session();
    let first = session.read_subagent_detail("a1").await.unwrap().unwrap();
    assert_eq!(first.activity.steps.len(), 1);
    let answer = first.result.unwrap();
    assert!(
        answer.starts_with("Read ") && !answer.contains("topsecret-9"),
        "{answer}"
    );
    let previews = session.read_subagent_detail("a2").await.unwrap().unwrap();
    assert_eq!(
        previews.activity.steps[0].text.as_deref(),
        Some("Second prompt")
    );
    f.system(
        "task_notification",
        json!({"task_id": RUN, "status": "completed",
        "summary": "Closing words", "output_file": output.to_str().unwrap()}),
    );
    let run = session.read_subagent_detail(CALL).await.unwrap().unwrap();
    assert_eq!(run.result.as_deref(), Some("Closing words"));
    let listed: Vec<_> = run
        .activity
        .steps
        .iter()
        .filter_map(|s| s.text.as_deref())
        .collect();
    assert_eq!(
        listed[0], "Review / review:2: failed",
        "the output file knows how it ended"
    );
    assert!(
        session
            .read_subagent_detail("nobody")
            .await
            .unwrap()
            .is_none()
    );
}

/// Claude names the output file, but only the run's own one is read.
#[tokio::test]
async fn a_run_never_shows_another_file_as_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join(SESSION).join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::create_dir_all(dir.path().join("other-session/tasks")).unwrap();
    std::fs::create_dir(dir.path().join("private")).unwrap();
    let mut other = member(2, "a2", "error");
    other["label"] = json!("private");
    let text = json!({"workflowProgress": [other]}).to_string();
    let own = format!("{RUN}.output");
    let named = vec![
        dir.path().join("out.json"),
        tasks.join("other.output"),
        dir.path().join("other-session/tasks").join(&own),
        dir.path().join(&own),
        dir.path().join("private").join(&own),
    ];
    for file in &named {
        std::fs::write(file, &text).unwrap();
    }
    #[cfg(unix)]
    let named = {
        use std::os::unix::fs::symlink;
        let mut named = named;
        symlink(&named[0], tasks.join(&own)).unwrap();
        named.push(tasks.join(&own));
        std::fs::create_dir_all(dir.path().join("linked").join(SESSION)).unwrap();
        symlink(
            dir.path().join("private"),
            dir.path().join("linked").join(SESSION).join("tasks"),
        )
        .unwrap();
        named.push(
            dir.path()
                .join("linked")
                .join(SESSION)
                .join("tasks")
                .join(&own),
        );
        named
    };
    for file in named {
        let f = Fixture::at_home(dir.path());
        f.launch("/t");
        f.progress(json!([member(1, "a1", "start")]));
        f.system(
            "task_notification",
            json!({"task_id": RUN, "status": "completed", "summary": "Closing words",
            "output_file": file.to_str().unwrap()}),
        );
        let run = f
            .session()
            .read_subagent_detail(CALL)
            .await
            .unwrap()
            .unwrap();
        let shown = format!("{:?}", run.activity.steps);
        assert!(
            shown.contains("review:1") && !shown.contains("private"),
            "{shown}"
        );
    }
}

/// A transcript folder counts only in Claude's own `projects`, as in GOAT 1.
#[tokio::test]
async fn transcripts_are_read_only_from_claudes_projects() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("projects")).unwrap();
    let line =
        json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "private"}]}});
    let beside = home.path().join("projects-old");
    std::fs::create_dir(&beside).unwrap();
    for dir in [elsewhere.path(), &beside, home.path()] {
        std::fs::write(dir.join("agent-a1.jsonl"), format!("{line}\n")).unwrap();
        let f = Fixture::at_home(home.path());
        f.launch(dir.to_str().unwrap());
        f.progress(json!([member(1, "a1", "start")]));
        let shown = f
            .session()
            .read_subagent_detail("a1")
            .await
            .unwrap()
            .unwrap();
        assert_ne!(shown.result.as_deref(), Some("private"), "{dir:?}");
    }
}

/// The commands of a run that is given up are the chat's from the same moment.
#[tokio::test(start_paused = true)]
async fn an_overdue_run_hands_over_its_commands_without_a_gap() {
    let ask_first: [fn(&Fixture) -> bool; 2] = [
        |f| f.busy(),
        |f| f.inner.bump_generation_unless_background().is_none(),
    ];
    for holds in ask_first {
        let f = Fixture::new();
        f.launch("/t");
        f.end_turn();
        f.system(
            "task_started",
            json!({"task_id": "bash_1", "task_type": "local_bash", "owned_by_subagent": true}),
        );
        let bash =
            json!({"task_id": "bash_1", "task_type": "local_bash", "owned_by_subagent": true});
        let run = json!({"task_id": RUN, "task_type": "local_workflow"});
        for tasks in [json!([run, bash.clone()]), json!([bash])] {
            f.system("background_tasks_changed", json!({"tasks": tasks}));
        }
        // The session's own timer has not come round yet.
        tokio::time::advance(REPORT_GRACE).await;
        assert!(holds(&f));
        assert!(
            f.inner
                .state
                .lock()
                .unwrap()
                .background_commands
                .contains("bash_1")
        );
    }
}

/// An answer for the replaced process would go to one that never asked.
#[test]
fn a_replaced_process_takes_its_open_requests_along() {
    for forced in [false, true] {
        let mut f = Fixture::new();
        f.launch("/t");
        f.end_turn();
        ask(&f, "left", json!({"agent_id": "a1"}));
        f.notify("stopped");
        f.drain();
        if forced {
            f.inner.bump_generation();
        } else {
            assert!(f.inner.bump_generation_unless_background().is_some());
        }
        let closed = |event: &EngineEvent| matches!(event, EngineEvent::RequestClosed { key } if key == "left");
        assert!(f.drain().iter().any(closed), "forced {forced}");
        let state = f.inner.state.lock().unwrap();
        assert!(state.pending.is_empty() && state.session_requests.is_empty());
    }
}

/// A gate that is never passed.
struct ClosedGate;

#[async_trait::async_trait]
impl SendGate for ClosedGate {
    async fn acquire(&self) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
        std::future::pending().await
    }
}

/// Only a request Claude was sent is withdrawn.
#[tokio::test(start_paused = true)]
async fn a_request_that_was_never_sent_is_not_withdrawn() {
    let f = Fixture::new();
    let (writer, mut written) = mpsc::unbounded_channel();
    *f.inner.writer.lock().unwrap() = Some(writer);
    let request = json!({"subtype": "initialize"});
    let gate = Some(Arc::new(ClosedGate) as Arc<dyn SendGate>);
    let waiting = f
        .inner
        .control_gated(request, Duration::from_secs(60), gate);
    let gave_up = tokio::time::timeout(Duration::from_secs(1), waiting).await;
    assert!(gave_up.is_err());
    assert!(f.inner.controls.lock().unwrap().is_empty());
    let mut frames = 0;
    while written.try_recv().is_ok() {
        frames += 1;
    }
    assert_eq!(frames, 1, "the gated request waits in the writer's queue");
}

/// Every id told as open is told as ended, whatever id a member went by meanwhile.
#[test]
fn no_agent_id_is_left_open() {
    let unnamed = |state: &str| {
        let mut entry = member(1, "", state);
        entry["startedAt"] = json!(1000);
        entry
    };
    let child = json!({"task_id": "a1", "parent_task_id": RUN, "task_type": "local_agent",
        "description": "audit"});
    let mut second = member(1, "a1b", "start");
    second["attempt"] = json!(2);
    let sequences: Vec<Vec<(&str, Value)>> = vec![
        // First without its agent, then the agent's own task, then both in one.
        vec![
            ("progress", json!([unnamed("start")])),
            ("task_started", child.clone()),
            ("progress", json!([member(1, "a1", "start")])),
        ],
        vec![
            ("task_started", child),
            ("progress", json!([member(1, "a1", "start")])),
            ("progress", json!([second])),
        ],
        vec![(
            "progress",
            json!([unnamed("start"), member(2, "a2", "start")]),
        )],
        // The same attempt goes to another agent.
        vec![
            ("progress", json!([member(1, "a1", "start")])),
            ("progress", json!([member(1, "a9", "start")])),
        ],
    ];
    for (case, frames) in sequences.into_iter().enumerate() {
        for end in ["completed", "failed", "stopped", "crash"] {
            let mut f = Fixture::new();
            f.launch("/t");
            for (kind, value) in frames.clone() {
                match kind {
                    "progress" => f.progress(value),
                    subtype => f.system(subtype, value),
                }
            }
            if end == "crash" {
                f.inner.settle_exit(None, "Claude exited");
            } else {
                f.notify(end);
            }
            let mut last = BTreeMap::new();
            for (id, status) in updates(&f.drain()) {
                last.insert(id, status);
            }
            assert!(last.contains_key(CALL));
            for (id, status) in last {
                assert!(
                    !matches!(status, TurnItemStatus::Running | TurnItemStatus::Pending),
                    "case {case}, {end}: {id} is left {status:?}"
                );
            }
        }
    }
    let mut f = Fixture::new();
    f.launch("/t");
    f.progress(json!([unnamed("start")]));
    f.progress(json!([member(1, "a1", "start")]));
    let told = updates(&f.drain());
    assert!(told.contains(&("wf-task:agent:1:1".into(), TurnItemStatus::Cancelled)));
    assert!(
        told.contains(&("a1".into(), TurnItemStatus::Running)),
        "its own id from then on"
    );
}

#[test]
fn an_end_that_comes_before_the_start_still_ends_the_run() {
    let end = |f: &Fixture| f.notify("completed");
    // Its start frame, its launch answer or the roster opens it afterwards.
    let f = Fixture::new();
    end(&f);
    assert!(!f.busy());
    f.start_run();
    assert!(f.inner.state.lock().unwrap().active_workflows.is_empty());
    assert!(f.inner.state.lock().unwrap().wake_lease.is_some());

    let mut f = Fixture::new();
    f.begin_turn("turn-1");
    f.send(
        json!({"type": "assistant", "message": {"id": "m", "content": [
        {"type": "tool_use", "id": CALL, "name": "Workflow", "input": {}}]}}),
    );
    end(&f);
    f.drain();
    f.send(json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": CALL, "content": "ok"}]},
        "tool_use_result": {"status": "async_launched", "taskId": RUN, "taskType": "local_workflow"}}));
    assert!(f.inner.state.lock().unwrap().active_workflows.is_empty());
    let items = completed_items(&f.drain());
    assert_eq!(items.len(), 1);
    assert!(
        matches!(&items[0].body, TurnItemBody::Subagent { result: Some(text), .. } if text == "Closing words")
    );

    let f = Fixture::new();
    end(&f);
    f.system(
        "background_tasks_changed",
        json!({"tasks": [{"task_id": RUN, "task_type": "local_workflow"}]}),
    );
    assert!(f.inner.state.lock().unwrap().active_workflows.is_empty());

    // An older run's end says nothing about a newer run.
    let f = Fixture::new();
    f.system(
        "task_notification",
        json!({"task_id": RUN, "run_id": "run-1", "status": "stopped"}),
    );
    f.system(
        "task_started",
        json!({"task_id": RUN, "run_id": "run-2", "task_type": "local_workflow"}),
    );
    assert!(f.busy());
}

#[test]
fn texts_are_redacted_before_they_are_cut() {
    let mut f = Fixture::new();
    f.launch("/t");
    // Each cap (200 for a name, 2,000 for a preview) falls in the middle of the secret.
    let around = |cap: usize| format!("{}topsecret-9 tail", "x".repeat(cap - 5));
    let mut entry = member(1, "a1", "start");
    for field in [
        "label",
        "phaseTitle",
        "lastToolSummary",
        "lastToolName",
        "model",
    ] {
        entry[field] = json!(around(200));
    }
    for field in ["promptPreview", "resultPreview"] {
        entry[field] = json!(around(2_000));
    }
    f.progress(json!([{"type": "workflow_phase", "index": 1, "title": around(200)}, entry]));
    let seen = format!("{:?} {:?}", f.drain(), f.session().workflows());
    assert!(!seen.contains("topse"), "{seen}");
    let run = &f.session().workflows()[0];
    assert_eq!(
        run.run_id.as_deref(),
        Some("wf_run_1"),
        "ids stay as they are"
    );
    assert_eq!(run.agents[0].agent_id.as_deref(), Some("a1"));
}

/// Ending a process over an unconfirmed setting and seeing a workflow in it exclude each other.
#[tokio::test]
async fn an_unconfirmed_setting_ends_only_a_process_without_a_workflow() {
    let writer = |f: &Fixture| {
        let (writer, written) = mpsc::unbounded_channel();
        *f.inner.writer.lock().unwrap() = Some(writer);
        written
    };
    let f = Fixture::new();
    let _written = writer(&f);
    f.start_run();
    f.inner.leave_unconfirmed().await;
    assert!(
        f.inner.writer.lock().unwrap().is_some(),
        "the process stays"
    );
    assert!(f.inner.state.lock().unwrap().controls_unconfirmed);

    // While a frame is being applied the decision waits for it.
    let f = Fixture::new();
    let _written = writer(&f);
    let inner = Arc::clone(&f.inner);
    let gate = f.inner.frame_gate.lock().unwrap();
    let ending = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(inner.leave_unconfirmed());
    });
    f.start_run();
    drop(gate);
    ending.join().unwrap();
    assert!(
        f.inner.writer.lock().unwrap().is_some(),
        "it saw the workflow"
    );

    let f = Fixture::new();
    let _written = writer(&f);
    f.inner.leave_unconfirmed().await;
    let state = f.inner.state.lock().unwrap();
    assert!(state.exit_hint.is_some() && f.inner.writer.lock().unwrap().is_none());
}

/// Any work that would die with the process keeps it, as for a reopen.
#[tokio::test]
async fn an_unconfirmed_setting_ends_no_background_work() {
    for work in ["command", "agent", "workflow, then command"] {
        let f = Fixture::new();
        let (writer, _written) = mpsc::unbounded_channel();
        *f.inner.writer.lock().unwrap() = Some(writer);
        if work == "agent" {
            launch_agent(&f, json!({}), json!({"is_backgrounded": true}));
            answer_launch(&f);
            f.end_turn();
        } else {
            f.system(
                "task_started",
                json!({"task_id": "bash_1", "task_type": "local_bash", "is_backgrounded": true}),
            );
        }
        if work.starts_with("workflow") {
            f.start_run();
            f.inner.leave_unconfirmed().await;
            f.notify("stopped");
        }
        f.inner.leave_unconfirmed().await;
        assert!(f.inner.writer.lock().unwrap().is_some(), "{work}");
        let state = f.inner.state.lock().unwrap();
        assert!(
            state.exit_hint.is_none() && state.controls_unconfirmed,
            "{work}"
        );
    }
}

/// A stop shares its lock with the settings stated again, and does not wait for Claude's answer.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_wait_for_restated_settings() {
    let f = Fixture::new();
    let (writer, mut written) = mpsc::unbounded_channel();
    *f.inner.writer.lock().unwrap() = Some(writer);
    f.start_run();
    f.inner.leave_unconfirmed().await;
    assert!(written.recv().await.is_some(), "stated again at once");
    assert_eq!(f.inner.controls.lock().unwrap().len(), 1);
    let asked = tokio::time::Instant::now();
    f.session().interrupt("another-turn").await.unwrap();
    assert!(asked.elapsed() < Duration::from_secs(1));
    // Claude is told that nobody waits for that answer.
    assert!(written.recv().await.is_some());
    assert!(f.inner.controls.lock().unwrap().is_empty());
    // It is not given up: Claude has not confirmed anything yet.
    assert!(written.recv().await.is_some());
    assert_eq!(f.inner.controls.lock().unwrap().len(), 1);
    assert!(f.inner.state.lock().unwrap().controls_unconfirmed);
}

fn ask(f: &Fixture, key: &str, more: Value) {
    let mut request = json!({"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": format!("use-{key}"),
        "input": {"command": "cargo test"}});
    request
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().cloned().unwrap());
    f.inner.on_control_request(key, &request);
}

#[test]
fn background_requests_reach_the_person_between_turns() {
    let mut f = Fixture::new();
    let (writer, mut written) = mpsc::unbounded_channel();
    *f.inner.writer.lock().unwrap() = Some(writer);
    ask(&f, "idle", json!({}));
    assert!(
        written.try_recv().is_ok(),
        "with nothing running it is denied"
    );
    assert!(f.drain().is_empty());

    f.launch("/t");
    f.end_turn();
    f.drain();
    ask(&f, "bash", json!({"agent_id": "a1"}));
    ask(
        &f,
        "question",
        json!({"tool_name": "AskUserQuestion",
        "input": {"questions": [{"question": "Which one?", "header": "Pick", "options": []}]}}),
    );
    f.inner.on_control_request(
        "form",
        &json!({"subtype": "elicitation", "mode": "form",
        "message": "Name?", "requested_schema": {"properties": {"name": {"type": "string"}}}}),
    );
    f.inner.on_control_request(
        "confirm",
        &json!({"subtype": "elicitation", "mode": "url",
        "message": "Open?", "url": "https://example.com"}),
    );
    let opened: Vec<_> = f
        .drain()
        .into_iter()
        .map(|event| match event {
            EngineEvent::SessionRequestOpened {
                key,
                kind,
                item: Some(item),
                ..
            } => {
                assert_eq!(
                    (item.status, item.provider_turn_id),
                    (TurnItemStatus::Waiting, None)
                );
                (key, kind)
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        opened,
        vec![
            ("bash".into(), RequestKind::Approval),
            ("question".into(), RequestKind::Question),
            ("form".into(), RequestKind::Question),
            ("confirm".into(), RequestKind::Approval),
        ]
    );
    assert!(written.try_recv().is_err(), "nothing was denied");
    // A turn that starts and ends meanwhile leaves them open.
    f.begin_turn("turn-2");
    f.send(
        json!({"type": "assistant", "message": {"id": "m9", "content": [
        {"type": "tool_use", "id": "use-own", "name": "Bash", "input": {"command": "ls"}}]}}),
    );
    ask(&f, "own", json!({}));
    f.end_turn();
    let closed: Vec<_> = f
        .drain()
        .into_iter()
        .filter_map(|event| match event {
            EngineEvent::RequestClosed { key } => Some(key),
            _ => None,
        })
        .collect();
    assert_eq!(closed, vec!["own".to_owned()]);
    assert_eq!(f.inner.state.lock().unwrap().pending.len(), 4);
}

#[test]
fn a_background_agents_request_does_not_belong_to_the_running_turn() {
    let mut f = Fixture::new();
    f.launch("/t");
    f.system(
        "task_started",
        json!({"task_id": "front", "tool_use_id": "toolu_front", "task_type": "local_agent"}),
    );
    f.send(
        json!({"type": "assistant", "message": {"id": "m2", "content": [
        {"type": "tool_use", "id": "toolu_front", "name": "Agent", "input": {}}]}}),
    );
    f.system(
        "task_progress",
        json!({"task_id": "front", "tool_use_id": "toolu_front"}),
    );
    f.drain();
    ask(&f, "of-workflow", json!({"agent_id": "a1"}));
    ask(&f, "of-front", json!({"agent_id": "front"}));
    let opened: Vec<_> = f.drain();
    assert!(
        matches!(&opened[0], EngineEvent::SessionRequestOpened { key, .. } if key == "of-workflow")
    );
    assert!(
        matches!(&opened[1], EngineEvent::RequestOpened { key, turn_id, .. } if key == "of-front" && turn_id == "turn-1")
    );
}

/// An elicitation never names who raised it, and a tool request may not. Beside background agents only
/// a call the turn made itself ties a request to the turn.
#[test]
fn a_request_nobody_is_named_for_outlives_an_unrelated_turn() {
    let form = json!({"subtype": "elicitation", "mode": "form", "message": "Name?",
        "requested_schema": {"properties": {"name": {"type": "string"}}}});
    let own_call = json!({"type": "assistant", "message": {"id": "m9", "content": [
        {"type": "tool_use", "id": "toolu_own", "name": "Bash", "input": {"command": "ls"}}]}});
    let closed = |f: &mut Fixture| -> Vec<String> {
        let closed = f.drain().into_iter().filter_map(|event| match event {
            EngineEvent::RequestClosed { key } => Some(key),
            _ => None,
        });
        closed.collect()
    };
    let mut f = Fixture::new();
    f.launch("/t");
    f.end_turn();
    f.begin_turn("turn-2");
    f.send(own_call.clone());
    f.drain();
    f.inner.on_control_request("form", &form);
    ask(&f, "unnamed", json!({"tool_use_id": "toolu_elsewhere"}));
    ask(&f, "own", json!({"tool_use_id": "toolu_own"}));
    let opened: Vec<_> = f
        .drain()
        .into_iter()
        .filter_map(|event| match event {
            EngineEvent::SessionRequestOpened { key, .. } => Some((key, None)),
            EngineEvent::RequestOpened { key, turn_id, .. } => Some((key, Some(turn_id))),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        vec![
            ("form".into(), None),
            ("unnamed".into(), None),
            ("own".into(), Some("turn-2".into())),
        ]
    );
    f.end_turn();
    assert_eq!(closed(&mut f), vec!["own".to_owned()]);
    let waiting: Vec<_> = {
        let state = f.inner.state.lock().unwrap();
        let mut keys: Vec<_> = state.pending.keys().cloned().collect();
        keys.sort();
        keys
    };
    assert_eq!(waiting, ["form", "unnamed"]);
    // Claude withdraws one it no longer waits for.
    let withdrawn = json!({"type": "control_cancel_request", "request_id": "form"});
    f.inner.on_line(0, &withdrawn.to_string());
    assert_eq!(closed(&mut f), vec!["form".to_owned()]);

    // Without background agents every request is the turn's.
    let mut f = Fixture::new();
    f.begin_turn("turn-1");
    f.inner.on_control_request("form", &form);
    ask(&f, "unnamed", json!({"tool_use_id": "toolu_elsewhere"}));
    f.end_turn();
    let mut ended = closed(&mut f);
    ended.sort();
    assert_eq!(ended, ["form", "unnamed"]);
}

/// A subagent of turn `turn-1` whose launch Claude has not answered yet.
fn launch_agent(f: &Fixture, input: Value, started: Value) {
    f.begin_turn("turn-1");
    f.send(
        json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_agent", "name": "Agent", "input": input}]}}),
    );
    let mut frame = json!({"task_id": "agent-1", "tool_use_id": "toolu_agent",
        "task_type": "local_agent", "description": "Research"});
    let fields = frame.as_object_mut().unwrap();
    fields.extend(started.as_object().cloned().unwrap());
    f.system("task_started", frame);
}

fn answer_launch(f: &Fixture) {
    f.send(
        json!({"type": "user", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "toolu_agent", "content": [{"type": "text",
         "text": "Async agent launched successfully.\nagentId: agent-1"}]}]}}),
    );
}

/// A background agent can ask before Claude answers its launch.
#[test]
fn a_background_agent_may_ask_before_its_launch_is_answered() {
    let form = json!({"subtype": "elicitation", "mode": "form", "message": "Name?",
        "requested_schema": {"properties": {"name": {"type": "string"}}}});
    for shown_by in ["start", "input", "update"] {
        let mut f = Fixture::new();
        let (input, started) = match shown_by {
            "start" => (json!({}), json!({"is_backgrounded": true})),
            "input" => (json!({"run_in_background": true}), json!({})),
            _ => (json!({}), json!({"is_backgrounded": false})),
        };
        launch_agent(&f, input, started);
        if shown_by == "update" {
            f.system(
                "task_updated",
                json!({"task_id": "agent-1", "patch": {"is_backgrounded": true}}),
            );
        }
        ask(&f, "tool", json!({"agent_id": "agent-1"}));
        f.inner.on_control_request("form", &form);
        answer_launch(&f);
        f.end_turn();
        let events = f.drain();
        let on_session =
            |event: &&EngineEvent| matches!(event, EngineEvent::SessionRequestOpened { .. });
        assert_eq!(events.iter().filter(on_session).count(), 2, "{shown_by}");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, EngineEvent::RequestClosed { .. })),
            "{shown_by}"
        );
        assert_eq!(f.inner.state.lock().unwrap().pending.len(), 2, "{shown_by}");
    }
}

/// One that turns out to run in the background only after it asked, or after the turn, is told that
/// nobody will answer.
#[test]
fn a_request_closed_with_its_turn_does_not_leave_a_background_agent_waiting() {
    for known in [true, false] {
        let mut f = Fixture::new();
        let (writer, mut written) = mpsc::unbounded_channel();
        *f.inner.writer.lock().unwrap() = Some(writer);
        if known {
            launch_agent(&f, json!({}), json!({}));
        } else {
            f.begin_turn("turn-1");
        }
        ask(&f, "tool", json!({"agent_id": "agent-1"}));
        f.inner.on_control_request(
            "confirm",
            &json!({"subtype": "elicitation", "mode": "url", "message": "Open?",
                "url": "https://example.com"}),
        );
        if known {
            answer_launch(&f);
        }
        f.end_turn();
        let events = f.drain();
        let closed = |event: &&EngineEvent| matches!(event, EngineEvent::RequestClosed { .. });
        assert_eq!(events.iter().filter(closed).count(), 2);
        let mut answers = 0;
        while written.try_recv().is_ok() {
            answers += 1;
        }
        assert_eq!(answers, 2, "known {known}");
    }
}

#[test]
fn init_says_what_the_cli_can_do() {
    let f = Fixture::new();
    f.system(
        "init",
        json!({"is_ultracode_active": false, "ultracode_unavailable": "org policy",
        "capabilities": ["interrupt_receipt_v1", "background_tasks_moves_bash_v1", "other"]}),
    );
    let facts = f.session().cli_facts();
    assert_eq!(facts.ultracode_active, Some(false));
    assert_eq!(facts.ultracode_unavailable.as_deref(), Some("org policy"));
    assert!(facts.interrupt_receipt && facts.background_tasks_moves_bash);
    f.system("init", json!({"is_ultracode_active": true}));
    let newest = f.session().cli_facts();
    assert_eq!(
        newest,
        ClaudeCliFacts {
            ultracode_active: Some(true),
            ..Default::default()
        }
    );
}

#[test]
fn only_live_options_change_without_a_new_process() {
    let model = |effort: Option<&str>, settings: &[(&str, bool)]| CompiledModel {
        effort: effort.map(str::to_owned),
        settings: settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect(),
        ..CompiledModel::compile(&goat2_contracts::ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-opus-5".into(),
            options: None,
        })
    };
    let change = |a: &CompiledModel, b: &CompiledModel| {
        flag_settings_change(a, b, &Map::new()).map(Value::Object)
    };
    let base = model(Some("high"), &[("fastMode", false), ("ultracode", true)]);
    assert_eq!(change(&base, &base), Some(json!({})));
    assert_eq!(
        change(
            &base,
            &model(Some("low"), &[("fastMode", false), ("ultracode", true)])
        ),
        Some(json!({"effortLevel": "low", "ultracode": true})),
        "a new effort alone would turn ultracode off"
    );
    assert_eq!(
        change(&base, &model(None, &[("fastMode", true)])),
        Some(json!({"effortLevel": null, "ultracode": null, "fastMode": true}))
    );
    let thinking = model(
        Some("high"),
        &[
            ("fastMode", false),
            ("ultracode", true),
            ("alwaysThinkingEnabled", false),
        ],
    );
    assert_eq!(change(&base, &thinking), None);
    let launch = json!({"fastMode": true}).as_object().cloned().unwrap();
    let back = flag_settings_change(&base, &model(Some("high"), &[("ultracode", true)]), &launch);
    assert_eq!(
        back.map(Value::Object),
        Some(json!({"fastMode": true})),
        "back to the launch arguments"
    );
}

/// A snapshot repeats every member. The ones the stop ended still vouch for a failure that is
/// reported after them, and a member that changes back and forth is read each time.
#[test]
fn repeated_members_change_nothing() {
    let mut f = Fixture::new();
    f.launch("/t");
    let ended = |index: u64, id: &str| {
        let mut entry = member(index, id, "error");
        entry["endedWithRun"] = json!("stopped");
        entry
    };
    f.progress(json!([member(1, "a1", "start"), member(2, "a2", "start")]));
    f.progress(json!([member(1, "a1", "start"), member(2, "a2", "start")]));
    f.inner.note_user_stop(RUN).unwrap();
    f.progress(json!([ended(1, "a1"), member(2, "a2", "start")]));
    f.drain();
    f.progress(json!([ended(1, "a1"), member(2, "a2", "error")]));
    assert_eq!(
        updates(&f.drain())[0],
        ("a2".into(), TurnItemStatus::Failed)
    );

    let f = Fixture::new();
    f.launch("/t");
    for tool in ["Read", "Grep", "Read"] {
        let mut entry = member(1, "a1", "start");
        entry["lastToolName"] = json!(tool);
        f.progress(json!([entry]));
        let run = &f.session().workflows()[0];
        assert_eq!(run.agents[0].last_tool_name.as_deref(), Some(tool));
    }
}
