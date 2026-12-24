//! #7241: a payload too large for one log line never stops a thread, and a log write that really
//! failed stops only that thread, only until its log can be written again. No host restart.

use super::*;
use goat2_contracts::{TurnItemBody, TurnItemStatus};

fn huge(tag: &str) -> String {
    format!(
        "{tag}-START {} {tag}-END",
        "line of a heredoc\n".repeat(6_000)
    )
}

fn emit_item(t: &T, id: &ThreadId, item_id: &str, body: TurnItemBody) {
    let mut item = late_text(id, item_id, "");
    item.status = TurnItemStatus::Completed;
    item.body = body;
    t.fake.emit(
        id,
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: t.fake.active_turn(id).unwrap(),
            item: Box::new(item),
            locator: None,
        },
    );
}

fn logged(t: &T, id: &ThreadId, item_id: &str) -> bool {
    events(t, id)
        .iter()
        .any(|e| matches!(e, LogEvent::ItemCompleted(c) if c.item.id.as_str() == item_id))
}

/// The reported case and its siblings: a heredoc command, tool arguments and a diff over 100 KB.
#[tokio::test]
async fn oversized_engine_items_leave_the_thread_running_and_sendable() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "big-items", Some("go")).await;
    eventually("the turn started", || t.fake.active_turn(&id).is_some()).await;
    let bodies = [
        (
            "big-command",
            serde_json::json!({"type":"command_execution","input":huge("cmd"),"output":"ok","exitCode":0}),
        ),
        (
            "big-args",
            serde_json::json!({"type":"dynamic_tool","toolName":"write","input":{"content":huge("args")},"output":{"ok":true}}),
        ),
        (
            "big-diff",
            serde_json::json!({"type":"file_change","fileName":"a.rs","diffStr":huge("diff"),"patch":"--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b"}),
        ),
    ];
    for (item_id, body) in bodies {
        emit_item(&t, &id, item_id, serde_json::from_value(body).unwrap());
        eventually(item_id, || logged(&t, &id, item_id)).await;
        assert!(running(&t, &id), "{item_id} stopped the run");
    }
    assert!(!shut_down(&t, &id));
    // The full text is read back through the item detail a client asks for.
    let detail = t
        .host
        .command(ClientFrame::GetTurnItem {
            machine: None,
            req_id: "r-detail".into(),
            client_request_id: "big-detail".into(),
            thread_id: id.clone(),
            item_id: "big-command".into(),
            run_id: None,
        })
        .await
        .unwrap();
    let detail = serde_json::to_string(&detail).unwrap();
    assert!(detail.contains(&serde_json::to_string(&huge("cmd")).unwrap()));
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("finished", || count(&t, &id, "run.finished") == 1).await;
    send(&t, &id, "big-next", "still here?", InputMode::Followup).await;
    eventually("the next run", || turns_of(&t, &id) == 2).await;
}

/// A run whose last lines the log refuses (an item whose id alone is over the limit) does not stay
/// open in the log: the thread's own recovery ends it, and the next message runs.
#[tokio::test]
async fn a_run_whose_last_lines_are_refused_is_still_ended() {
    let (t, _store) = real_store_setup().await;
    let id = start_user_thread(&t, "big-finish", Some("go")).await;
    eventually("the turn started", || {
        t.fake.active_turn(&id).is_some() && first_input_delivered(&t, &id)
    })
    .await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::TextDelta {
            turn_id: t.fake.active_turn(&id).unwrap(),
            item_id: huge("id").as_str().into(),
            text: "cut off".into(),
        },
    );
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("the run is ended in the log", || {
        count(&t, &id, "run.finished") == 1
    })
    .await;
    eventually("the thread is back", || {
        let card = t.host.store().card(&id).unwrap();
        t.host.with_fence(card).fenced.is_none()
    })
    .await;
    send(
        &t,
        &id,
        "big-finish-next",
        "still here?",
        InputMode::Followup,
    )
    .await;
    eventually("the next run", || turns_of(&t, &id) == 2).await;
}

/// A log that could not be synced stops its thread, and only until the disk is back: the thread
/// then takes sends again in the same host process, while another thread never stopped.
#[tokio::test]
async fn a_thread_fenced_by_an_io_error_recovers_without_a_host_restart() {
    let (t, store) = real_store_setup().await;
    let other = start_user_thread(&t, "io-other", Some("go")).await;
    let id = start_user_thread(&t, "io-fence", Some("go")).await;
    eventually("both turns started", || {
        t.fake.active_turn(&id).is_some() && t.fake.active_turn(&other).is_some()
    })
    .await;
    eventually("the first inputs are delivered", || {
        first_input_delivered(&t, &id) && first_input_delivered(&t, &other)
    })
    .await;

    fail_syncs(&store, true);
    emit_item(&t, &id, "lost", reasoning());
    eventually("engine stopped", || shut_down(&t, &id)).await;
    let refused = t
        .host
        .command(send_frame(&id, "io-refused", InputMode::Followup))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "restart_required", "{refused:?}");
    fail_syncs(&store, false);

    let fenced = || {
        let card = t.host.store().cards().into_iter().find(|c| c.id == id);
        t.host.with_fence(card.unwrap()).fenced.is_some()
    };
    eventually("the fence lifts", || !fenced()).await;
    assert_eq!(count(&t, &id, "run.finished"), 1, "the cut run is settled");
    // Lines are consecutive: nothing published before is lost or repeated.
    let seqs: Vec<u64> = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .iter()
        .map(|l| l.seq)
        .collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    // The refused message is sent again under its own id, as a client's Retry does: it runs once.
    let before = turns_of(&t, &id);
    t.host
        .command(send_frame(&id, "io-refused", InputMode::Followup))
        .await
        .unwrap();
    eventually("a new run", || turns_of(&t, &id) == before + 1).await;
    assert_eq!(count(&t, &id, "input.accepted"), 2);
    assert!(running(&t, &other), "the other thread never stopped");
    assert!(!shut_down(&t, &other));
}

async fn real_store_setup() -> (T, Arc<LaneAStore>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    let store = Arc::new(LaneAStore::open(&path).unwrap().0);
    let host = Host::open(
        opts(&path, 4),
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        _dir: Some(dir),
    };
    (t, store)
}

fn fail_syncs(store: &LaneAStore, fail_log_syncs: bool) {
    goat2_thread_store::testing::set_faults(
        store.raw_store(),
        goat2_thread_store::Faults {
            fail_log_syncs,
            ..Default::default()
        },
    );
}

fn reasoning() -> TurnItemBody {
    serde_json::from_value(serde_json::json!({"type":"reasoning","text":"x","streaming":false}))
        .unwrap()
}

/// A child's result that reaches its parent while the parent's log is out of use is not lost: the
/// parent hears of it once, after it is back. The same holds when the child was stopped too.
#[tokio::test]
async fn a_child_result_sent_to_a_fenced_parent_is_reported_once_it_is_back() {
    for child_stops_too in [false, true] {
        let (t, store) = real_store_setup().await;
        let parent = start_user_thread(&t, "io-parent", Some("go")).await;
        eventually("the parent runs", || t.fake.active_turn(&parent).is_some()).await;
        let me = caller(&t, &parent).await;
        let child = child_id(
            &t.host
                .mcp()
                .thread_start(
                    &me,
                    ThreadStartMcpInput {
                        capabilities: None,
                        interaction_mode: None,
                        task: "child work".into(),
                        ..thread_start_input("")
                    },
                )
                .await,
        );
        eventually("the child runs", || {
            t.fake.active_turn(&child).is_some() && first_input_delivered(&t, &child)
        })
        .await;
        fail_syncs(&store, true);
        emit_item(&t, &parent, "lost", reasoning());
        eventually("the parent stopped", || shut_down(&t, &parent)).await;
        if child_stops_too {
            emit_item(&t, &child, "lost-too", reasoning());
            eventually("the child stopped", || shut_down(&t, &child)).await;
        }
        fail_syncs(&store, false);
        if !child_stops_too {
            assert!(t.fake.finish_turn(&child, "the child's answer"));
        }
        eventually("the parent hears of its child", || {
            t.host.store().card(&parent).is_some() && count(&t, &parent, "child.reported") == 1
        })
        .await;
        // Long enough for a second report from the child's own recovery.
        // discipline-allow: test-fixed-sleep shows that nothing more comes; a late one only makes the test weaker
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        assert_eq!(count(&t, &parent, "child.reported"), 1);
        let wakes = events(&t, &parent)
            .iter()
            .filter(|e| matches!(e, LogEvent::InputAccepted(a) if matches!(a.from, InputSource::Child { .. })))
            .count();
        assert_eq!(wakes, 1, "the parent is woken once");
    }
}
