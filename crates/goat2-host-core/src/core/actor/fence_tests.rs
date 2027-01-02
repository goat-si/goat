//! A fenced thread's way back (#7241) where the order of messages matters.
use super::*;
use crate::core::commands::ask;
use crate::store::{LaneAStore, StoreFaults};
use std::time::Duration;

async fn host_on(dir: &std::path::Path) -> (Host, Arc<LaneAStore>) {
    let store = Arc::new(LaneAStore::open(dir).unwrap().0);
    let host = Host::open(
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string()),
        store.clone(),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    (host, store)
}

fn result_of(host: &Host, child: &ThreadId) -> ChildOutcome {
    let epoch = host.store().card(child).unwrap().epoch;
    ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor { epoch, seq: 1 },
    }
}

fn create(host: &Host, id: &str, kind: &str, parent: Option<&str>) -> ThreadId {
    let model = serde_json::json!({"instanceId":"codex","model":"m"});
    let created = serde_json::from_value(serde_json::json!({
        "kind": kind, "title": id, "projectId": null, "botId": null, "followUpMode": "steer",
        "parent": parent.map(|p| serde_json::json!({"threadId": p, "byItemId": "tool-1"})),
        "engine": {"providerInstanceId":"codex","modelSelection":model,"runtimeMode":"full-access","cwd":"/tmp"},
    }))
    .unwrap();
    let id = ThreadId::new(id);
    host.create(&id, created).unwrap();
    id
}

/// The retry's message is refused while a bot thread's writes are frozen: the thread waits again
/// and comes back by itself once they are not.
#[tokio::test]
async fn a_fenced_bot_thread_comes_back_after_its_writes_were_frozen() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = host_on(dir.path()).await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let fenced = || host.runtime_of(&bot).is_some_and(|rt| rt.fenced.is_some());
    store.set_faults(StoreFaults {
        fail_log_syncs: true,
        ..Default::default()
    });
    let input = wake_input(&result_of(&host, &bot), "a result");
    assert!(ask(&host, &bot, |tx| Msg::Wake(input, tx)).await.is_err());
    assert!(fenced());
    store.set_faults(StoreFaults::default());
    host.bot_admission().freeze(dir.path()).unwrap();
    // Past the first retry, which is refused.
    // discipline-allow: test-fixed-sleep a refused retry leaves nothing to poll; a late one only makes the test weaker
    tokio::time::sleep(Duration::from_millis(2_600)).await;
    assert!(fenced(), "nothing is recovered while writes are frozen");
    host.bot_admission().thaw(dir.path()).unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while fenced() {
            // discipline-allow: test-fixed-sleep poll interval of a wait bounded by the timeout around it
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the thread comes back without another message");
    host.shutdown().await;
}

/// The write that stops a bot thread can fail while its message is being refused: no retry was set
/// yet, so one is set then, and a retry still to come is kept.
#[tokio::test]
async fn a_thread_stopped_by_a_refused_message_waits_to_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _store) = host_on(dir.path()).await;
    let id = create(&host, "stopped", "user", None);
    let (tx, _rx) = mpsc::unbounded_channel();
    let card = host.store().card(&id).unwrap();
    let (mut actor, _) = super::spawn::new_actor(host.clone(), card, tx);
    actor.keep_fence_retry();
    assert!(actor.fence_retry_at.is_none(), "not stopped");
    actor.trip_fence();
    actor.keep_fence_retry();
    let first = actor.fence_retry_at;
    assert!(first.is_some());
    actor.keep_fence_retry();
    assert_eq!(actor.fence_retry_at, first);
    host.shutdown().await;
}

/// Parent and child recover together and both find the child's result missing: the parent records
/// the first one and drops the second, whatever the order they were looked up in.
#[tokio::test]
async fn a_result_found_twice_is_recorded_and_wakes_once() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _store) = host_on(dir.path()).await;
    let parent = create(&host, "parent", "user", None);
    let child = create(&host, "child", "worker", Some("parent"));
    host.append(
        &parent,
        vec![LogEvent::ChildStarted(goat2_contracts::ChildStarted {
            child_thread_id: child.clone(),
            task: "work".into(),
            by_item_id: goat2_contracts::ItemId::new("tool-1"),
        })],
    )
    .unwrap();
    for _ in 0..2 {
        assert!(host.send(
            &parent,
            Msg::ChildResult {
                outcome: result_of(&host, &child),
                only_if_running: true,
            },
        ));
    }
    ask(&host, &parent, |tx| Msg::CancelWatchWakes(vec![], tx))
        .await
        .unwrap();
    let count = |tag: &str| {
        let lines = host.store().read_after(&parent, 0).unwrap();
        lines.iter().filter(|l| l.event.type_tag() == tag).count()
    };
    assert_eq!(count("child.reported"), 1);
    assert_eq!(count("input.accepted"), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn cancel_watch_wakes_skips_log_scan_when_no_system_input_is_pending() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _store) = host_on(dir.path()).await;
    let thread = create(&host, "idle", "user", None);
    // Corrupt the on-disk log after the thread is created so any unnecessary full-log read_after(0)
    // fails deterministically instead of silently succeeding.
    let log_path = dir
        .path()
        .join("threads")
        .join(thread.as_str())
        .join("goat.jsonl");
    assert!(
        log_path.exists(),
        "expected thread log at {}",
        log_path.display()
    );
    std::fs::write(&log_path, "{not-valid-json\n").unwrap();

    // No pending System inputs -> must short-circuit without scanning log.jsonl.
    ask(&host, &thread, |tx| {
        Msg::CancelWatchWakes(vec!["pr-watch:missing".into()], tx)
    })
    .await
    .expect("cancel_watch_wakes must short-circuit when no System inputs are pending");
    host.shutdown().await;
}
