//! Background work after a run: a still working subagent stays visible, and it keeps the machine
//! awake.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, ItemId, LogEvent, SubagentOrigin, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};

use super::super::{Host, HostOptions};
use crate::api::WsHost;
use crate::engine::EngineEvent;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

struct T {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn open() -> T {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let opts = HostOptions {
        idle_stop: Duration::from_secs(600),
        idle_stop_unfocused: Duration::from_secs(600),
        memory_sample: Duration::from_secs(3600),
        auto_settle_after: None,
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        fake,
        _dir: dir,
    }
}

async fn running_thread(t: &T) -> (ThreadId, String) {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "r-1", "clientRequestId": "k-1", "kind": "user",
        "title": "background", "modelSelection": {"instanceId": "codex", "model": "m"},
        "cwd": "/tmp", "text": "look at the parser"
    }))
    .unwrap();
    let id = t.host.command(frame).await.unwrap().thread_id.unwrap();
    until("the turn runs", || t.fake.active_turn(&id).is_some()).await;
    let turn = t.fake.active_turn(&id).unwrap();
    (id, turn)
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let polled = tokio::time::timeout(Duration::from_secs(15), async {
        while !f() {
            // discipline-allow: test-fixed-sleep polls a condition; the 15 s timeout is only a hang guard
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(polled.is_ok(), "timed out waiting for: {what}");
}

fn item(thread: &ThreadId, id: &str, status: TurnItemStatus, body: TurnItemBody) -> Box<TurnItem> {
    let now = crate::util::now_rfc3339();
    Box::new(TurnItem {
        id: ItemId::new(id),
        thread_id: thread.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 1,
        status,
        title: None,
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body,
    })
}

fn subagent(thread: &ThreadId, id: &str, status: TurnItemStatus) -> Box<TurnItem> {
    let body = TurnItemBody::Subagent {
        subagent_id: id.into(),
        origin: SubagentOrigin::ProviderNative,
        driver: "codex".into(),
        provider_instance_id: "codex".into(),
        child_thread_id: None,
        child_session_id: None,
        model: None,
        duration_ms: None,
        prompt: "inspect".into(),
        progress: None,
        result: None,
        workflow: None,
    };
    item(thread, id, status, body)
}

fn tool(thread: &ThreadId, id: &str) -> Box<TurnItem> {
    let body = TurnItemBody::DynamicTool {
        tool_name: Some("shell".into()),
        input: serde_json::json!({}),
        output: None,
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    };
    item(thread, id, TurnItemStatus::Running, body)
}

fn running(t: &T, id: &ThreadId) -> Vec<String> {
    let mut ids: Vec<String> = WsHost::running_items(&t.host, id)
        .iter()
        .map(|item| item.id.to_string())
        .collect();
    ids.sort();
    ids
}

fn runs_finished(t: &T, id: &ThreadId) -> usize {
    let lines = t.host.inner.store.read_after(id, 0).unwrap();
    lines
        .iter()
        .filter(|l| matches!(l.event, LogEvent::RunFinished(_)))
        .count()
}

fn update(turn: &str, id: &str, status: TurnItemStatus) -> EngineEvent {
    EngineEvent::SubagentUpdate {
        turn_id: Some(turn.to_owned()),
        subagent_id: id.to_owned(),
        status,
        title: None,
        progress: None,
        detail: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_working_subagent_stays_visible_and_keeps_the_machine_awake_after_its_run() {
    let t = open().await;
    let (id, turn) = running_thread(&t).await;
    let mut active = t.host.watch_active_runs();
    for event in [
        EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: subagent(&id, "sub-1", TurnItemStatus::Running),
        },
        EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: tool(&id, "tool-1"),
        },
        update(&turn, "sub-1", TurnItemStatus::Running),
    ] {
        assert!(t.fake.emit(&id, event));
    }
    until("both items run", || running(&t, &id) == ["sub-1", "tool-1"]).await;
    t.fake.finish_turn(&id, "done");
    until("the run ended", || runs_finished(&t, &id) == 1).await;
    until("only the subagent is left", || {
        running(&t, &id) == ["sub-1"]
    })
    .await;
    until("the thread is idle", || {
        !t.host.runtime_of(&id).unwrap().busy
    })
    .await;
    assert!(*t.host.watch_active_runs().borrow() > 0);
    // The receiver the keep-awake task holds never saw the work end.
    assert!(*active.borrow_and_update() > 0);

    for event in [
        update(&turn, "sub-1", TurnItemStatus::Completed),
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: subagent(&id, "sub-1", TurnItemStatus::Completed),
            locator: None,
        },
    ] {
        assert!(t.fake.emit(&id, event));
    }
    until("the finished subagent leaves", || {
        running(&t, &id).is_empty()
    })
    .await;
    tokio::time::timeout(Duration::from_secs(15), active.wait_for(|n| *n == 0))
        .await
        .expect("the held receiver sees the end")
        .unwrap();
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_with_background_work_keeps_the_machine_awake() {
    let t = open().await;
    let (id, _) = running_thread(&t).await;
    let mut active = t.host.watch_active_runs();
    t.fake.set_background_work(&id, true);
    t.fake.finish_turn(&id, "done");
    until("the run ended", || runs_finished(&t, &id) == 1).await;
    until("the thread is idle", || {
        !t.host.runtime_of(&id).unwrap().busy
    })
    .await;
    assert!(*t.host.watch_active_runs().borrow() > 0);
    assert!(*active.borrow_and_update() > 0);
    t.fake.set_background_work(&id, false);
    tokio::time::timeout(Duration::from_secs(15), active.wait_for(|n| *n == 0))
        .await
        .expect("the held receiver sees the end")
        .unwrap();
    t.host.shutdown().await;
}

#[tokio::test]
async fn an_ended_run_keeps_only_what_outlived_it_and_a_dropped_session_nothing() {
    let t = open().await;
    let id = ThreadId::from("live-items");
    t.host.item_started(&id, tool(&id, "tool-1"));
    t.host
        .item_started(&id, subagent(&id, "sub-1", TurnItemStatus::Running));
    t.host
        .item_started(&id, subagent(&id, "sub-2", TurnItemStatus::Completed));
    t.host.stream_end(&id, &[ItemId::new("sub-1")]);
    assert_eq!(running(&t, &id), ["sub-1"]);
    t.host.running_items_end(&id, &[ItemId::new("sub-1")]);
    assert_eq!(running(&t, &id), ["sub-1"]);
    t.host.stream_clear(&id);
    assert!(running(&t, &id).is_empty());
    t.host.shutdown().await;
}
