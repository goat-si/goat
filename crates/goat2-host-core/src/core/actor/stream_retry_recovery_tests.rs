//! Actor-level deterministic integration tests for in-turn stream retry partial-response recovery.

use super::*;
use crate::api::ThreadLive;
use crate::core::HostOptions;
use crate::core::commands::ask;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{MessageId, ProviderFailure, ProviderFailureClass, ProviderRetry};
use std::sync::Arc;
use std::time::Duration;

pub(super) fn retry_fixture(name: &str) -> (tempfile::TempDir, Host, FakeEngine, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new(format!("retry-recovery-{name}"));
    let fixture: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut engine = fixture.engine;
    engine.provider_instance_id = "codex".into();
    engine.model_selection.instance_id = "codex".into();
    engine.cwd = "/tmp".into();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: name.into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    (dir, host, fake, id)
}

pub(super) async fn start_turn_and_get_turn_id(
    host: &Host,
    fake: &FakeEngine,
    id: &ThreadId,
    text: &str,
) -> String {
    let input = NewInput {
        caller_run: None,
        from: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: text.into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: format!("req-{text}"),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(host, id, |tx| Msg::Input(input, tx))
        .await
        .expect("input admitted");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(turn_id) = fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Turn {
                    thread_id, turn_id, ..
                } if thread_id == *id => Some(turn_id),
                _ => None,
            }) && host
                .runtime_of(id)
                .is_some_and(|rt| rt.active_run.is_some())
            {
                return turn_id;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("turn started")
}

pub(super) async fn wait_run_finished(host: &Host, id: &ThreadId) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let finished = host
                .inner
                .store
                .read_after(id, 0)
                .ok()
                .is_some_and(|lines| {
                    lines
                        .iter()
                        .any(|line| matches!(line.event, LogEvent::RunFinished(_)))
                });
            if finished && host.runtime_of(id).is_none_or(|rt| rt.active_run.is_none()) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("run finished");
}

fn transient_retry(turn_id: &str, attempt: u32) -> EngineEvent {
    EngineEvent::ProviderRetry {
        turn_id: turn_id.to_owned(),
        failure: ProviderFailure {
            class: ProviderFailureClass::TransportError,
            message: "transient stream reset".into(),
            code: Some("stream_reset".into()),
            retryable: Some(true),
            reset_at: None,
            log: None,
        },
        retry: ProviderRetry {
            attempt,
            max_attempts: Some(3),
            retry_delay_ms: Some(100),
        },
    }
}

pub(super) fn assistant_completed_item(
    thread_id: &ThreadId,
    turn_id: &str,
    item_id: &str,
    text: &str,
) -> Box<TurnItem> {
    let now = crate::util::now_rfc3339();
    Box::new(TurnItem {
        id: ItemId::from(item_id),
        thread_id: thread_id.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: Some(turn_id.to_owned()),
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 1,
        status: TurnItemStatus::Completed,
        title: None,
        started_at: Some(now.clone()),
        completed_at: Some(now.clone()),
        updated_at: now,
        body: TurnItemBody::AssistantMessage {
            phase: Some(AssistantMessagePhase::FinalAnswer),
            delivery: None,
            message_id: MessageId::new(item_id),
            text: text.to_owned(),
            attachments: None,
            streaming: false,
        },
    })
}

fn assistant_items_in_log(host: &Host, id: &ThreadId) -> Vec<(ItemId, TurnItemStatus, String)> {
    let lines = host.inner.store.read_after(id, 0).unwrap();
    lines
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    Some((done.item.id, done.item.status, text))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn same_item_mid_turn_retry_deduplicates_overlapping_prefix_live_and_in_log() {
    let (_dir, host, fake, id) = retry_fixture("same-item-dedup");
    host.start(&[]).await.unwrap();
    let (mut live_rx, _) = host.watch(&id);
    let turn_id = start_turn_and_get_turn_id(&host, &fake, &id, "explain").await;

    let item_id = ItemId::from("msg-1");
    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: item_id.clone(),
            text: "First paragraph.\n\nSecond ".into(),
        },
    ));
    assert!(fake.emit(&id, transient_retry(&turn_id, 1)));
    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: item_id.clone(),
            text: "First ".into(),
        },
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: item_id.clone(),
            text: "paragraph.\n\n".into(),
        },
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: item_id.clone(),
            text: "Second paragraph completed.".into(),
        },
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: assistant_completed_item(
                &id,
                &turn_id,
                "msg-1",
                "First paragraph.\n\nSecond paragraph completed.",
            ),
            locator: None,
        },
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn_id.clone(),
            outcome: TurnOutcome::Done,
        },
    ));
    wait_run_finished(&host, &id).await;

    let mut streamed = String::new();
    while let Ok(ev) = live_rx.try_recv() {
        if let ThreadLive::Text { text, .. } = ev {
            streamed.push_str(&text);
        }
    }
    assert_eq!(streamed, "First paragraph.\n\nSecond paragraph completed.");

    let items = assistant_items_in_log(&host, &id);
    assert_eq!(
        items,
        vec![(
            ItemId::from("msg-1"),
            TurnItemStatus::Completed,
            "First paragraph.\n\nSecond paragraph completed.".to_owned(),
        )]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn new_item_retry_supersedes_prefix_replay_and_preserves_non_overlapping_partial() {
    // Case A: new item supersedes prior with overlapping replay -> zero duplicate cut-off item.
    let (_dir_a, host_a, fake_a, id_a) = retry_fixture("new-item-supersede");
    host_a.start(&[]).await.unwrap();
    let turn_a = start_turn_and_get_turn_id(&host_a, &fake_a, &id_a, "supersede").await;
    assert!(fake_a.emit(
        &id_a,
        EngineEvent::TextDelta {
            turn_id: turn_a.clone(),
            item_id: ItemId::from("attempt-1"),
            text: "Alpha\n\nBeta ".into(),
        },
    ));
    assert!(fake_a.emit(&id_a, transient_retry(&turn_a, 1)));
    assert!(fake_a.emit(
        &id_a,
        EngineEvent::TextDelta {
            turn_id: turn_a.clone(),
            item_id: ItemId::from("attempt-2"),
            text: "Alpha\n\n".into(),
        },
    ));
    assert!(fake_a.emit(
        &id_a,
        EngineEvent::TextDelta {
            turn_id: turn_a.clone(),
            item_id: ItemId::from("attempt-2"),
            text: "Beta gamma.".into(),
        },
    ));
    assert!(fake_a.emit(
        &id_a,
        EngineEvent::ItemCompleted {
            turn_id: turn_a.clone(),
            item: assistant_completed_item(&id_a, &turn_a, "attempt-2", "Alpha\n\nBeta gamma."),
            locator: None,
        },
    ));
    assert!(fake_a.emit(
        &id_a,
        EngineEvent::TurnFinished {
            turn_id: turn_a.clone(),
            outcome: TurnOutcome::Done,
        },
    ));
    wait_run_finished(&host_a, &id_a).await;
    assert_eq!(
        assistant_items_in_log(&host_a, &id_a),
        vec![(
            ItemId::from("attempt-2"),
            TurnItemStatus::Completed,
            "Alpha\n\nBeta gamma.".to_owned(),
        )]
    );
    host_a.shutdown().await;

    // Case B: new item does NOT overlap prior -> prior is flushed chronologically before new item.
    let (_dir_b, host_b, fake_b, id_b) = retry_fixture("new-item-preserve");
    host_b.start(&[]).await.unwrap();
    let turn_b = start_turn_and_get_turn_id(&host_b, &fake_b, &id_b, "preserve").await;
    assert!(fake_b.emit(
        &id_b,
        EngineEvent::TextDelta {
            turn_id: turn_b.clone(),
            item_id: ItemId::from("part-1"),
            text: "Part 1 progress.".into(),
        },
    ));
    assert!(fake_b.emit(&id_b, transient_retry(&turn_b, 1)));
    assert!(fake_b.emit(
        &id_b,
        EngineEvent::TextDelta {
            turn_id: turn_b.clone(),
            item_id: ItemId::from("part-2"),
            text: "Part 2 completion.".into(),
        },
    ));
    assert!(fake_b.emit(
        &id_b,
        EngineEvent::ItemCompleted {
            turn_id: turn_b.clone(),
            item: assistant_completed_item(&id_b, &turn_b, "part-2", "Part 2 completion."),
            locator: None,
        },
    ));
    assert!(fake_b.emit(
        &id_b,
        EngineEvent::TurnFinished {
            turn_id: turn_b.clone(),
            outcome: TurnOutcome::Done,
        },
    ));
    wait_run_finished(&host_b, &id_b).await;
    assert_eq!(
        assistant_items_in_log(&host_b, &id_b),
        vec![
            (
                ItemId::from("part-1"),
                TurnItemStatus::Interrupted,
                "Part 1 progress.".to_owned(),
            ),
            (
                ItemId::from("part-2"),
                TurnItemStatus::Completed,
                "Part 2 completion.".to_owned(),
            ),
        ]
    );
    host_b.shutdown().await;
}

#[tokio::test]
async fn retry_exhaustion_preserves_richest_partial_without_duplicate_items() {
    let (_dir, host, fake, id) = retry_fixture("exhaustion");
    host.start(&[]).await.unwrap();
    let turn_id = start_turn_and_get_turn_id(&host, &fake, &id, "exhaust").await;

    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: ItemId::from("msg-rich"),
            text: "Partial analysis before outage.".into(),
        },
    ));
    assert!(fake.emit(&id, transient_retry(&turn_id, 1)));
    // Second attempt starts replaying a shorter prefix, then retries exhaust.
    assert!(fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn_id.clone(),
            item_id: ItemId::from("msg-short"),
            text: "Partial ".into(),
        },
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn_id.clone(),
            outcome: TurnOutcome::Failed {
                reason: "retries exhausted".into(),
            },
        },
    ));
    wait_run_finished(&host, &id).await;

    assert_eq!(
        assistant_items_in_log(&host, &id),
        vec![(
            ItemId::from("msg-rich"),
            TurnItemStatus::Interrupted,
            "Partial analysis before outage.".to_owned(),
        )]
    );
    let finished_outcomes: Vec<(RunOutcome, Option<String>)> = host
        .inner
        .store
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RunFinished(done) => Some((done.outcome, done.reason)),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished_outcomes,
        vec![(RunOutcome::Failed, Some("retries exhausted".to_owned()))]
    );
    host.shutdown().await;
}
