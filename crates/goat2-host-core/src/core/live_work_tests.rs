//! Native subagents and workflows that outlive their turn: shown live, sent again to a late
//! subscriber, stored once, and gone with their end or their session.

use std::time::Duration;

use goat2_contracts::{
    ContinuationTrigger, ItemId, LiveWorkKind, LogEvent, RunId, ThreadKind, TurnItemStatus,
    WorkflowAgentSnapshot, WorkflowAgentState, WorkflowPhaseSnapshot, WorkflowRunSnapshot,
    WorkflowRunStatus,
};
use goat2_engine_api::{
    EngineError, EngineInput, EngineSession, RequestAnswer, SteerResult, SubagentUpdateDetail,
    TurnSettings, TurnStartResult,
};
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;

use super::*;
use crate::api::WsHost;
use crate::core::test_hosts::{make_host_with, selection};
use crate::engine::EngineEvent;
use crate::engine::fake::{FakeEngine, FakeScript};
use goat2_engine_api::native_work::LIVE_WORK_EVERY;

pub(in crate::core) struct Fixture {
    pub host: Host,
    pub fake: FakeEngine,
    pub thread: ThreadId,
    /// The turn that ran first, and its run.
    pub turn: String,
    pub run: RunId,
    _dir: tempfile::TempDir,
}

pub(in crate::core) async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            // discipline-allow: test-fixed-sleep bounded poll for the thread's actor
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), wait).await;
    ended.unwrap_or_else(|_| panic!("never happened: {what}"));
}

async fn send(host: &Host, thread: &ThreadId, key: &str) {
    let input = serde_json::json!({"type": "send_input", "reqId": key, "clientRequestId": key,
        "threadId": thread, "text": "go", "mode": "followup"});
    host.command(serde_json::from_value(input).unwrap())
        .await
        .unwrap();
}

impl Fixture {
    /// A thread whose first turn runs.
    pub async fn running() -> Self {
        let script = FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        };
        let options = |opts: &mut crate::core::HostOptions| {
            opts.live_idle_budget_bytes = 0;
            opts.stop_agents_wait = Duration::from_secs(5);
        };
        let (host, dir, fake) = make_host_with(options, script).await;
        let new = crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "work".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: selection(),
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        };
        let thread = crate::core::commands::create_thread(&host, None, new)
            .unwrap()
            .id;
        send(&host, &thread, "1").await;
        let active = || host.store().fold(&thread).and_then(|f| f.active_run_id);
        until("the first turn", || {
            fake.active_turn(&thread).is_some() && active().is_some()
        })
        .await;
        Self {
            turn: fake.active_turn(&thread).unwrap(),
            run: active().unwrap(),
            thread,
            fake,
            host,
            _dir: dir,
        }
    }

    /// Starts another turn and returns its run.
    pub async fn next_run(&self, key: &str) -> RunId {
        send(&self.host, &self.thread, key).await;
        let active = || {
            let fold = self.host.store().fold(&self.thread)?;
            self.fake.active_turn(&self.thread)?;
            fold.active_run_id
        };
        until("the next turn", || active().is_some()).await;
        active().unwrap()
    }

    /// A thread whose first turn ended.
    pub async fn idle() -> Self {
        let f = Self::running().await;
        f.finish().await;
        f
    }

    pub async fn finish(&self) {
        assert!(self.fake.finish_turn(&self.thread, "done"));
        until("the run's end", || {
            self.host
                .runtime_of(&self.thread)
                .is_some_and(|rt| !rt.busy && rt.active_run.is_none())
        })
        .await;
    }

    pub fn emit(&self, event: EngineEvent) {
        assert!(self.fake.emit(&self.thread, event));
    }

    pub fn update(&self, id: &str, status: TurnItemStatus, detail: Option<SubagentUpdateDetail>) {
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: Some(self.turn.clone()),
            subagent_id: id.into(),
            status,
            title: Some(format!("title of {id}")),
            progress: None,
            detail: detail.map(Box::new),
        });
    }

    pub fn item(&self, id: &str, status: TurnItemStatus) -> Box<TurnItem> {
        let at = crate::util::now_rfc3339();
        Box::new(TurnItem {
            id: ItemId::new(format!("item-{id}")),
            thread_id: self.thread.clone(),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status,
            title: None,
            started_at: Some(at.clone()),
            completed_at: None,
            updated_at: at,
            body: TurnItemBody::Subagent {
                subagent_id: id.into(),
                origin: goat2_contracts::SubagentOrigin::ProviderNative,
                driver: "codex".into(),
                provider_instance_id: "codex".into(),
                child_thread_id: None,
                child_session_id: None,
                model: None,
                duration_ms: None,
                prompt: "\nlook around\nand report".into(),
                progress: None,
                result: None,
                workflow: None,
            },
        })
    }

    pub fn start(&self, item: Box<TurnItem>) {
        self.emit(EngineEvent::ItemStarted {
            turn_id: self.turn.clone(),
            item,
        });
    }

    fn complete(&self, item: Box<TurnItem>) {
        self.emit(EngineEvent::ItemCompleted {
            turn_id: self.turn.clone(),
            item,
            locator: None,
        });
    }

    fn stored(&self, item: &str) -> Option<TurnItem> {
        let lines = self.host.inner.store.read_after(&self.thread, 0).unwrap();
        lines.into_iter().rev().find_map(|line| match line.event {
            LogEvent::ItemCompleted(done) if done.item.id.as_str() == item => Some(done.item),
            _ => None,
        })
    }

    fn shown(&self) -> Vec<String> {
        self.host
            .live_work(&self.thread)
            .map_or(Vec::new(), |work| {
                work.items.iter().map(|i| i.task_id.clone()).collect()
            })
    }
}

/// The next live work `rx` gets, up to one that `done` accepts.
async fn next_work(
    rx: &mut Receiver<ThreadLive>,
    mut done: impl FnMut(&ThreadLiveWork) -> bool,
) -> Arc<ThreadLiveWork> {
    let wait = async {
        loop {
            if let ThreadLive::LiveWork(work) = rx.recv().await.unwrap()
                && done(&work)
            {
                return work;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("live work")
}

/// 90 agents in two phases, one of them failed.
fn workflow() -> WorkflowRunSnapshot {
    let mut run = WorkflowRunSnapshot::new("wf", WorkflowRunStatus::Running);
    run.workflow_name = Some("review".into());
    run.phases = ["Find", "Fix"]
        .into_iter()
        .zip(0..)
        .map(|(title, index)| WorkflowPhaseSnapshot {
            index,
            title: title.into(),
            detail: None,
            counts: Default::default(),
        })
        .collect();
    run.agents = (0..90)
        .map(|index| WorkflowAgentSnapshot {
            index,
            label: format!("agent {index}"),
            state: match index {
                89 => WorkflowAgentState::Failed,
                60.. => WorkflowAgentState::Running,
                _ => WorkflowAgentState::Completed,
            },
            agent_id: None,
            phase_index: Some(u32::from(index >= 60)),
            model: None,
            error: None,
            last_tool_name: None,
            last_tool_summary: None,
            tokens: None,
            tool_calls: None,
            duration_ms: None,
        })
        .collect();
    run
}

fn with_workflow() -> Option<SubagentUpdateDetail> {
    Some(SubagentUpdateDetail {
        workflow: Some(workflow()),
        tokens: Some(7),
        ..Default::default()
    })
}

#[tokio::test]
async fn work_started_after_the_turn_ended_is_shown_and_sent_to_a_late_subscriber() {
    let f = Fixture::idle().await;
    let (mut rx, _) = f.host.watch(&f.thread);

    // A workflow heard of only through an update.
    f.update("wf", TurnItemStatus::Running, with_workflow());
    let work = next_work(&mut rx, |_| true).await;
    let item = &work.items[0];
    assert_eq!(
        (item.task_id.as_str(), &item.kind),
        ("wf", &LiveWorkKind::Workflow)
    );
    assert_eq!(
        item.run_id.as_ref(),
        Some(&f.run),
        "the run that started it, which ended"
    );
    assert_eq!(
        (item.title.as_deref(), item.tokens),
        (Some("title of wf"), Some(7))
    );
    let run = item.workflow.as_ref().unwrap();
    assert_eq!((run.agents.len(), run.counts().total), (64, 90));
    assert_eq!(run.agents[0].state, WorkflowAgentState::Failed);
    assert_eq!(
        (run.phases[0].counts.completed, run.phases[1].counts.running),
        (60, 29)
    );

    // A subagent heard of only through its item: the row is live too.
    f.start(f.item("sub", TurnItemStatus::Running));
    let work = next_work(&mut rx, |work| work.total == 2).await;
    assert_eq!(work.items[1].title.as_deref(), Some("look around"));
    assert_eq!(work.items[1].item_id, Some(ItemId::new("item-sub")));
    let rows = f.host.running_items(&f.thread);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run_id.as_ref(), Some(&f.run));

    // Nobody watches any more: the list stays, and whoever comes back gets it whole.
    drop(rx);
    f.host.sweep_live();
    assert_eq!(WsHost::live_work(&f.host, &f.thread), Some(work));
    f.host.shutdown().await;
}

#[tokio::test]
async fn an_item_of_an_ended_turn_is_shown_only_for_running_native_work() {
    let f = Fixture::idle().await;
    let command = |id: &str, parent: Option<&str>| {
        let mut item = f.item(id, TurnItemStatus::Running);
        item.parent_item_id = parent.map(ItemId::new);
        item.body = TurnItemBody::DynamicTool {
            tool_name: Some("shell".into()),
            input: serde_json::json!({}),
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        };
        item
    };
    f.start(command("stray", None));
    f.start(f.item("ended", TurnItemStatus::Completed));
    f.start(f.item("sub", TurnItemStatus::Running));
    f.start(command("child", Some("item-sub")));
    until("the child's row", || {
        f.host.running_items(&f.thread).len() == 2
    })
    .await;
    let mut rows: Vec<_> = f
        .host
        .running_items(&f.thread)
        .iter()
        .map(|item| item.id.as_str().to_owned())
        .collect();
    rows.sort();
    assert_eq!(rows, ["item-child", "item-sub"]);
    assert_eq!(f.shown(), ["sub"]);
    f.host.shutdown().await;
}

#[tokio::test]
async fn work_known_only_from_its_item_outlives_a_completed_turn() {
    let f = Fixture::running().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    until("the work", || f.shown() == ["sub"]).await;
    let held = || {
        let runtime = f.host.runtime_of(&f.thread);
        runtime.map_or(0, |rt| rt.live_subagents)
    };
    f.finish().await;
    assert_eq!(f.shown(), ["sub"]);
    until("the hold on the engine", || held() == 1).await;
    f.complete(f.item("sub", TurnItemStatus::Completed));
    until("the end of the work", || f.shown().is_empty()).await;
    until("the end of the hold", || held() == 0).await;
    f.host.shutdown().await;
}

#[tokio::test]
async fn work_kept_past_its_turn_is_stored_when_the_session_ends() {
    let f = Fixture::running().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    f.start(f.item("reported", TurnItemStatus::Running));
    until("the work", || f.shown().len() == 2).await;
    f.finish().await;
    f.update("reported", TurnItemStatus::Completed, None);
    until("the reported end", || f.shown() == ["sub"]).await;
    assert!(f.stored("item-sub").is_none());
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the cut row", || f.stored("item-sub").is_some()).await;
    let cut = f.stored("item-sub").unwrap();
    assert_eq!(
        (&cut.status, &cut.run_id),
        (&TurnItemStatus::Interrupted, &Some(f.run.clone()))
    );
    // Work the engine called finished is stored as that, not as interrupted.
    let reported = f.stored("item-reported").map(|item| item.status);
    assert_eq!(reported, Some(TurnItemStatus::Completed));
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_row_whose_end_was_reported_keeps_that_end() {
    let f = Fixture::idle().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    until("the work", || f.shown() == ["sub"]).await;
    f.update("sub", TurnItemStatus::Completed, None);
    until("the reported end", || f.shown().is_empty()).await;
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the stored row", || f.stored("item-sub").is_some()).await;
    assert_eq!(
        f.stored("item-sub").unwrap().status,
        TurnItemStatus::Completed
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_subagent_ends_only_the_open_rows_of_its_own_run() {
    let f = Fixture::idle().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    let child = |id: &str| {
        let mut item = f.item(id, TurnItemStatus::Running);
        item.parent_item_id = Some(ItemId::new("item-sub"));
        item.body = TurnItemBody::Reasoning {
            text: "thinking".into(),
            streaming: true,
        };
        item
    };
    f.start(child("first"));
    until("the row", || f.host.running_items(&f.thread).len() == 2).await;
    f.next_run("2").await;
    let turn = f.fake.active_turn(&f.thread).unwrap();
    f.finish().await;
    f.emit(EngineEvent::ItemStarted {
        turn_id: turn,
        item: child("later"),
    });
    until("the later row", || {
        f.host.running_items(&f.thread).len() == 3
    })
    .await;
    f.complete(f.item("sub", TurnItemStatus::Completed));
    // A row that was still streaming can be stored too.
    until("the stored child", || f.stored("item-first").is_some()).await;
    until("the stored subagent", || f.stored("item-sub").is_some()).await;
    assert!(f.stored("item-later").is_none());
    // Any other row that ended this way is not stored a second time.
    let mut late = child("first");
    late.status = TurnItemStatus::Completed;
    if let TurnItemBody::Reasoning { streaming, .. } = &mut late.body {
        *streaming = false;
    }
    f.complete(late);
    f.complete(f.item("next", TurnItemStatus::Completed));
    until("the next item", || f.stored("item-next").is_some()).await;
    assert_eq!(
        f.stored("item-first").unwrap().status,
        TurnItemStatus::Interrupted
    );
    let left = f.host.running_items(&f.thread);
    assert_eq!((left.len(), left[0].id.as_str()), (1, "item-later"));
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_finished_workflow_takes_the_children_it_left_open_along() {
    let f = Fixture::running().await;
    f.start(f.item("wf", TurnItemStatus::Running));
    let mut child = f.item("child", TurnItemStatus::Running);
    child.parent_item_id = Some(ItemId::new("item-wf"));
    f.start(child);
    f.update("wf", TurnItemStatus::Running, with_workflow());
    f.update("child", TurnItemStatus::Running, None);
    f.update("other", TurnItemStatus::Running, None);
    until("the work", || f.shown().len() == 3).await;
    // Its last revision no longer names the child, so nothing else reports that end.
    f.complete(f.item("wf", TurnItemStatus::Completed));
    until("the end of both", || f.shown() == ["other"]).await;
    until("the child's end", || f.stored("item-child").is_some()).await;
    assert_eq!(
        f.stored("item-child").unwrap().status,
        TurnItemStatus::Interrupted
    );
    f.finish().await;
    let held = || f.host.runtime_of(&f.thread).map(|rt| rt.live_subagents);
    until("only the other one's hold", || held() == Some(1)).await;
    f.host.shutdown().await;
}

#[tokio::test]
async fn no_part_of_a_later_value_is_left_where_a_text_is_cut() {
    let f = Fixture::idle().await;
    let secret = "zq-later-registered-value-0123456789";
    let title = format!("{}{secret}", "x".repeat(190));
    f.emit(EngineEvent::SubagentUpdate {
        turn_id: Some(f.turn.clone()),
        subagent_id: "sub".into(),
        status: TurnItemStatus::Running,
        title: Some(title),
        progress: None,
        detail: None,
    });
    let shown = || f.host.live_work(&f.thread)?.items[0].title.clone();
    until("the title", || shown().is_some()).await;
    // It is cut inside the value, which nobody knows to be one yet.
    assert!(shown().unwrap().contains("zq-later") && !shown().unwrap().contains(secret));
    let approvals = f.host.inner.secrets.approval_values();
    let _registration = approvals.register(secret).unwrap();
    assert!(!shown().unwrap().contains("zq-"));
    f.host.shutdown().await;
}

#[tokio::test]
async fn the_end_of_a_later_run_leaves_the_rows_of_work_still_running() {
    let f = Fixture::idle().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    let mut child = f.item("child", TurnItemStatus::Running);
    child.parent_item_id = Some(ItemId::new("item-sub"));
    f.start(child);
    let rows = || {
        let mut rows: Vec<_> = f
            .host
            .running_items(&f.thread)
            .iter()
            .map(|item| item.id.as_str().to_owned())
            .collect();
        rows.sort();
        rows
    };
    until("the rows", || rows() == ["item-child", "item-sub"]).await;
    f.next_run("2").await;
    let turn = f.fake.active_turn(&f.thread).unwrap();
    let mut own = f.item("own", TurnItemStatus::Running);
    own.body = TurnItemBody::Reasoning {
        text: "thinking".into(),
        streaming: true,
    };
    f.emit(EngineEvent::ItemStarted {
        turn_id: turn,
        item: own,
    });
    until("the later run's own row", || rows().len() == 3).await;
    f.finish().await;
    assert_eq!(rows(), ["item-child", "item-sub"]);
    // The end of the subagent ends the subagent it left open, whose own result still replaces that.
    f.complete(f.item("sub", TurnItemStatus::Completed));
    until("the end of the rows", || rows().is_empty()).await;
    let status = |id: &str| f.stored(id).map(|item| item.status);
    assert_eq!(status("item-child"), Some(TurnItemStatus::Interrupted));
    f.complete(f.item("child", TurnItemStatus::Completed));
    until("the late result", || {
        status("item-child") == Some(TurnItemStatus::Completed)
    })
    .await;
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_subagent_of_a_completed_turn_stays_a_row_until_its_own_end() {
    let f = Fixture::running().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    until("the row", || f.host.running_items(&f.thread).len() == 1).await;
    f.finish().await;
    // Neither its own run's end nor a later one takes it.
    f.next_run("2").await;
    f.finish().await;
    let rows = f.host.running_items(&f.thread);
    assert_eq!((rows.len(), rows[0].id.as_str()), (1, "item-sub"));
    assert_eq!(rows[0].run_id.as_ref(), Some(&f.run));
    // The engine reports the end and never sends the item: the row ends as reported all the same.
    f.update("sub", TurnItemStatus::Completed, None);
    until("the reported end", || f.shown().is_empty()).await;
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the stored row", || f.stored("item-sub").is_some()).await;
    let stored = f.stored("item-sub").unwrap();
    assert_eq!(stored.status, TurnItemStatus::Completed);
    until("no row", || f.host.running_items(&f.thread).is_empty()).await;
    f.host.shutdown().await;
}

#[tokio::test]
async fn an_end_reported_in_its_turn_is_stored_with_its_workflow_when_no_item_comes() {
    let f = Fixture::running().await;
    f.start(f.item("wf", TurnItemStatus::Running));
    f.update("wf", TurnItemStatus::Running, with_workflow());
    until("the workflow", || {
        let work = f.host.live_work(&f.thread);
        work.is_some_and(|work| work.items[0].workflow.is_some())
    })
    .await;
    f.update("wf", TurnItemStatus::Failed, None);
    until("the reported end", || f.shown().is_empty()).await;
    f.finish().await;
    assert!(f.host.running_items(&f.thread).is_empty(), "it ended");
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the stored row", || f.stored("item-wf").is_some()).await;
    let stored = f.stored("item-wf").unwrap();
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = stored.body
    else {
        panic!("no workflow stored");
    };
    assert_eq!(
        (&stored.status, &run.status, run.counts().total),
        (&TurnItemStatus::Failed, &WorkflowRunStatus::Failed, 90)
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_session_lost_in_its_turn_ends_the_subagents_of_that_turn() {
    let f = Fixture::running().await;
    f.start(f.item("open", TurnItemStatus::Running));
    f.start(f.item("reported", TurnItemStatus::Running));
    f.update("reported", TurnItemStatus::Completed, None);
    until("the reported end", || f.shown() == ["open"]).await;
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the stored rows", || f.stored("item-open").is_some()).await;
    let status = |id: &str| f.stored(id).map(|item| (item.status, item.run_id));
    let run = Some(f.run.clone());
    assert_eq!(
        status("item-open"),
        Some((TurnItemStatus::Interrupted, run.clone()))
    );
    assert_eq!(
        status("item-reported"),
        Some((TurnItemStatus::Completed, run))
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_subagent_finished_under_another_item_id_leaves_no_running_row() {
    let f = Fixture::idle().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    let mut child = f.item("child", TurnItemStatus::Running);
    child.parent_item_id = Some(ItemId::new("item-sub"));
    f.start(child);
    until("the rows", || f.host.running_items(&f.thread).len() == 2).await;
    let mut done = f.item("sub", TurnItemStatus::Completed);
    done.id = ItemId::new("item-other");
    f.complete(done);
    // What it started under the first id ends with it and holds the engine no longer.
    until("no row", || f.host.running_items(&f.thread).is_empty()).await;
    let held = || f.host.runtime_of(&f.thread).map(|rt| rt.live_subagents);
    until("no hold", || held() == Some(0)).await;
    let child = f.stored("item-child").map(|item| item.status);
    assert_eq!(child, Some(TurnItemStatus::Interrupted));
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    until("the session's end", || {
        let runtime = f.host.runtime_of(&f.thread);
        runtime.is_some_and(|rt| !rt.session_alive)
    })
    .await;
    for id in ["item-sub", "item-other"] {
        let status = f.stored(id).map(|item| item.status);
        assert_eq!(status, Some(TurnItemStatus::Completed), "{id}");
    }
    f.host.shutdown().await;
}

#[tokio::test]
async fn an_item_left_open_by_a_stopped_turn_holds_nothing() {
    let f = Fixture::running().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    until("the work", || f.shown() == ["sub"]).await;
    let stop = serde_json::json!({"type": "stop_thread", "reqId": "stop",
        "clientRequestId": "stop", "threadId": f.thread});
    f.host
        .command(serde_json::from_value(stop).unwrap())
        .await
        .unwrap();
    until("the run's end", || {
        let runtime = f.host.runtime_of(&f.thread);
        runtime.is_some_and(|rt| !rt.busy && rt.active_run.is_none())
    })
    .await;
    // The session outlives the stop, so it was the turn's end that let the work go.
    let alive = f.host.runtime_of(&f.thread).map(|rt| rt.session_alive);
    assert_eq!(alive, Some(true));
    assert!(f.shown().is_empty());
    let held = f.host.runtime_of(&f.thread).map(|rt| rt.live_subagents);
    assert_eq!(held, Some(0));
    f.host.shutdown().await;
}

#[tokio::test]
async fn finished_work_leaves_the_list_and_is_stored_with_its_workflow() {
    let f = Fixture::running().await;
    let (mut rx, _) = f.host.watch(&f.thread);
    f.update("wf", TurnItemStatus::Running, with_workflow());
    f.update("sub", TurnItemStatus::Running, None);
    next_work(&mut rx, |work| work.total == 2).await;
    f.finish().await;
    assert_eq!(f.shown(), ["wf", "sub"]);

    // An update without details keeps what is known.
    f.update("wf", TurnItemStatus::Waiting, None);
    let work = next_work(&mut rx, |w| w.items[0].status == TurnItemStatus::Waiting).await;
    assert!(work.items[0].workflow.is_some());

    let mut done = f.item("wf", TurnItemStatus::Completed);
    if let TurnItemBody::Subagent { workflow: slot, .. } = &mut done.body {
        *slot = Some(Box::new(workflow()));
    }
    f.complete(done);
    f.update("sub", TurnItemStatus::Cancelled, None);
    next_work(&mut rx, |work| work.items.is_empty()).await;
    assert_eq!(f.host.live_work(&f.thread), None);
    // A start that comes after the end starts nothing.
    f.start(f.item("sub", TurnItemStatus::Running));
    until("the stored item", || f.stored("item-wf").is_some()).await;
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = f.stored("item-wf").unwrap().body
    else {
        panic!("no workflow stored");
    };
    assert_eq!((run.agents.len(), run.counts().total), (64, 90));
    assert_eq!(f.shown(), [""; 0]);
    f.host.shutdown().await;
}

#[tokio::test]
async fn the_end_of_the_session_ends_its_work() {
    let f = Fixture::idle().await;
    f.start(f.item("sub", TurnItemStatus::Running));
    f.start(f.item("done", TurnItemStatus::Running));
    f.complete(f.item("done", TurnItemStatus::Completed));
    f.update("sub", TurnItemStatus::Running, with_workflow());
    let known = || {
        let work = f.host.live_work(&f.thread)?;
        (work.total == 1 && work.items[0].workflow.is_some()).then_some(())
    };
    until("the subagent", || known().is_some()).await;
    let (mut rx, _) = f.host.watch(&f.thread);
    f.emit(EngineEvent::Exited {
        reason: "gone".into(),
    });
    next_work(&mut rx, |work| work.items.is_empty() && work.total == 0).await;
    assert_eq!(f.host.live_work(&f.thread), None);
    // The row a client got outside the turn ends too, once and with what was last known.
    until("the cut row", || f.stored("item-sub").is_some()).await;
    let cut = f.stored("item-sub").unwrap();
    assert_eq!(
        (&cut.status, &cut.run_id),
        (&TurnItemStatus::Interrupted, &Some(f.run.clone()))
    );
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = cut.body
    else {
        panic!("no workflow stored");
    };
    assert_eq!(
        (&run.status, run.counts().total),
        (&WorkflowRunStatus::Interrupted, 90)
    );
    assert_eq!(
        f.stored("item-done").unwrap().status,
        TurnItemStatus::Completed
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn quick_changes_are_sent_together_and_secrets_never() {
    let f = Fixture::idle().await;
    let (mut rx, _) = f.host.watch(&f.thread);
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let started = Instant::now();
    for n in 0..200 {
        let detail = SubagentUpdateDetail {
            tokens: Some(n),
            last_tool_summary: Some(format!("export TOKEN={secret}")),
            ..Default::default()
        };
        f.update("sub", TurnItemStatus::Running, Some(detail));
    }
    let mut sent = 0;
    let last = next_work(&mut rx, |work| {
        sent += 1;
        work.items[0].tokens == Some(199)
    })
    .await;
    let windows = started.elapsed().as_millis() / LIVE_WORK_EVERY.as_millis();
    assert!(sent <= windows + 2, "{sent} sends in {windows} windows");
    let wire = serde_json::to_string(&*last).unwrap();
    assert!(wire.contains("export") && !wire.contains(&secret), "{wire}");
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_continuation_keeps_what_triggered_it() {
    let f = Fixture::idle().await;
    let trigger = ContinuationTrigger {
        task_id: "wf".into(),
        workflow_name: Some("review".into()),
        status: WorkflowRunStatus::Completed,
        completed_agents: Some(4),
        failed_agents: Some(1),
        duration_ms: Some(9000),
    };
    f.emit(EngineEvent::ContinuationRequested {
        key: "wake".into(),
        text: "The agent continued.".into(),
        trigger: Some(Box::new(trigger.clone())),
    });
    let accepted = || {
        let lines = f.host.inner.store.read_after(&f.thread, 0).unwrap();
        lines.into_iter().find_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id == "continuation:wake" => {
                Some(input)
            }
            _ => None,
        })
    };
    until("the continuation", || accepted().is_some()).await;
    assert_eq!(accepted().unwrap().trigger.as_deref(), Some(&trigger));
    f.host.shutdown().await;
}

/// An engine session that answers only for one native task.
pub(in crate::core) struct TaskSession {
    pub fake: FakeEngine,
    pub thread: ThreadId,
    /// Tasks it was asked to stop.
    pub stops: std::sync::Mutex<Vec<String>>,
    /// Ends the task when asked to stop it.
    pub ends: bool,
}

impl TaskSession {
    /// Takes the place of `f`'s engine session.
    pub fn install(f: &Fixture, ends: bool) -> Arc<Self> {
        let session = Arc::new(Self {
            fake: f.fake.clone(),
            thread: f.thread.clone(),
            stops: Default::default(),
            ends,
        });
        let mut sessions = f.host.inner.sessions.lock().unwrap();
        sessions.get_mut(&f.thread).unwrap().1 = session.clone();
        session
    }
}

#[async_trait::async_trait]
impl EngineSession for TaskSession {
    async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
        TurnStartResult::Declined {
            reason: "tasks only".into(),
        }
    }
    async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
        SteerResult::Declined {
            reason: "tasks only".into(),
        }
    }
    async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
        Ok(())
    }
    async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
        Ok(())
    }
    async fn shutdown(&self) {}
    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        self.stops.lock().unwrap().push(target_id.to_owned());
        match target_id {
            "broken" => return Err(EngineError::Transport("no answer".into())),
            "gone" => return Err(EngineError::Unavailable("it already ended".into())),
            _ => {}
        }
        if self.ends {
            self.fake.emit(
                &self.thread,
                EngineEvent::SubagentUpdate {
                    turn_id: None,
                    subagent_id: target_id.to_owned(),
                    status: TurnItemStatus::Cancelled,
                    title: None,
                    progress: None,
                    detail: None,
                },
            );
        }
        Ok(())
    }
    async fn read_task_output(&self, task_id: &str) -> Result<Option<String>, EngineError> {
        Ok((task_id == "wf").then(|| "the report".to_owned()))
    }
}

#[tokio::test]
async fn an_item_without_a_result_shows_the_output_the_engine_kept() {
    let f = Fixture::idle().await;
    f.complete(f.item("wf", TurnItemStatus::Completed));
    f.complete(f.item("other", TurnItemStatus::Completed));
    until("the stored items", || f.stored("item-other").is_some()).await;
    TaskSession::install(&f, false);
    for (item, output) in [("item-wf", Some("the report")), ("item-other", None)] {
        let read = serde_json::json!({"type": "get_turn_item", "reqId": item, "clientRequestId": item,
            "threadId": f.thread, "itemId": item});
        let value = f
            .host
            .command(serde_json::from_value(read).unwrap())
            .await
            .unwrap();
        let TurnItemBody::Subagent { result, .. } = value.turn_item.unwrap().body else {
            panic!("not a subagent");
        };
        assert_eq!(result.as_deref(), output, "{item}");
    }
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_value_registered_later_never_leaves_with_an_older_list() {
    let f = Fixture::idle().await;
    let value = "late-approval-value-0001";
    let note = |tokens| SubagentUpdateDetail {
        tokens: Some(tokens),
        last_tool_summary: Some(format!("uses {value}")),
        ..Default::default()
    };
    f.update("sub", TurnItemStatus::Running, Some(note(1)));
    until("the first list", || f.shown() == ["sub"]).await;
    let (mut rx, _) = f.host.watch(&f.thread);
    // Waits for the timer when the value becomes a secret.
    f.update("sub", TurnItemStatus::Running, Some(note(2)));
    let newest = || f.host.live_work(&f.thread).unwrap().items[0].tokens;
    until("the second list", || newest() == Some(2)).await;
    let approvals = f.host.inner.secrets.approval_values();
    let _secret = approvals.register(value).unwrap();
    let late = f.host.live_work(&f.thread).unwrap();
    assert!(!serde_json::to_string(&*late).unwrap().contains(value));
    f.update("sub", TurnItemStatus::Waiting, None);
    let sent = next_work(&mut rx, |w| w.items[0].status == TurnItemStatus::Waiting).await;
    assert!(!serde_json::to_string(&*sent).unwrap().contains(value));
    f.host.shutdown().await;
}

#[tokio::test]
async fn work_after_an_empty_list_still_waits_its_turn() {
    let f = Fixture::idle().await;
    let id = &f.thread;
    f.update("sub", TurnItemStatus::Running, None);
    until("the subagent", || f.shown() == ["sub"]).await;
    let item = f.host.live_work(id).unwrap().items[0].clone();
    let (mut rx, _) = f.host.watch(id);
    // A list waits for the timer, an empty one overtakes it, and a new one must not use that timer.
    f.host.publish_live_work(id, vec![item.clone()], Vec::new());
    f.host.publish_live_work(id, Vec::new(), Vec::new());
    f.host.publish_live_work(id, vec![item], Vec::new());
    next_work(&mut rx, |work| work.items.is_empty()).await;
    let emptied = Instant::now();
    next_work(&mut rx, |work| !work.items.is_empty()).await;
    let gap = emptied.elapsed();
    assert!(
        gap + Duration::from_millis(20) >= LIVE_WORK_EVERY,
        "{gap:?}"
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn work_with_an_id_no_stop_can_name_is_not_shown() {
    let f = Fixture::idle().await;
    f.update(&"x".repeat(257), TurnItemStatus::Running, None);
    f.update("", TurnItemStatus::Running, None);
    f.update("sub", TurnItemStatus::Running, None);
    until("the subagent", || !f.shown().is_empty()).await;
    assert_eq!(f.shown(), ["sub"]);
    f.host.shutdown().await;
}
