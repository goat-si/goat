// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::*;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn frame_type(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    kind: &str,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == kind {
                return frame;
            }
        }
    }
}

fn completed(thread: &ThreadId, id: &str, text: &str) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: RunId::new("run"),
        item: TurnItem {
            id: ItemId::new(id),
            thread_id: thread.clone(),
            run_id: Some(RunId::new("run")),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            body: TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                delivery: None,
                message_id: MessageId::new(id),
                text: text.into(),
                attachments: None,
                streaming: false,
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

#[tokio::test]
async fn fork_subscription_includes_source_through_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("test-token".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let fake = FakeEngine::new(FakeScript::default());
    let restart_config = cfg.clone();
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let store = running.host.store();
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let source = ThreadId::new("history-source");
    let child = ThreadId::new("history-child");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "source".into(),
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
        engine: card.engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    store.create(&source, created.clone()).unwrap();
    store
        .append(
            &source,
            vec![completed(&source, "first", "selected-marker")],
        )
        .unwrap();
    let boundary = store.last_seq(&source).unwrap();
    store
        .append(&source, vec![completed(&source, "later", "later-marker")])
        .unwrap();
    let mut fork = created;
    fork.forked_from = Some(ForkedFrom {
        thread_id: source.clone(),
        epoch: store.thread_epoch(&source),
        seq: boundary,
        run_id: Some(RunId::new("run")),
    });
    store.create(&child, fork).unwrap();

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=test-token", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(json!({"type":"subscribe_thread", "subId":"fork", "threadId":child, "includeInherited":true}).to_string())).await.unwrap();
    let caught = frame_type(&mut ws, "thread_caught_up").await;
    let history = caught["inheritedHistory"].to_string();
    assert!(
        history.contains("selected-marker"),
        "inherited history missing selected source item: {caught}"
    );
    assert!(
        !history.contains("later-marker"),
        "history passed fork boundary: {caught}"
    );
    let child_lines = store.read_after(&child, 0).unwrap();
    assert_eq!(child_lines.len(), 1);
    assert!(matches!(child_lines[0].event, LogEvent::ThreadCreated(_)));
    ws.send(Message::text(
        json!({"type":"subscribe_thread", "subId":"old", "threadId":child}).to_string(),
    ))
    .await
    .unwrap();
    let old = frame_type(&mut ws, "thread_caught_up").await;
    assert!(old.get("inheritedHistory").is_none());
    ws.send(Message::text(
        json!({"type":"read_page", "reqId":"old-page", "threadId":child, "before":1, "limit":1})
            .to_string(),
    ))
    .await
    .unwrap();
    let old_page = frame_type(&mut ws, "page").await;
    assert_eq!(old_page["hasMore"], false);
    assert!(old_page.get("inheritedHistory").is_none());
    ws.send(Message::text(json!({"type":"read_page", "reqId":"new-page", "threadId":child, "before":1, "limit":1, "includeInherited":true}).to_string())).await.unwrap();
    let page = frame_type(&mut ws, "page").await;
    assert!(
        page["inheritedHistory"]
            .to_string()
            .contains("selected-marker")
    );
    let valid_cursor = page["inheritedHistory"]["nextCursor"].clone();
    ws.send(Message::text(json!({"type":"read_page", "reqId":"retry-a", "threadId":child, "before":1, "limit":1, "includeInherited":true, "inheritedCursor":valid_cursor}).to_string())).await.unwrap();
    let retry_a = frame_type(&mut ws, "page").await;
    ws.send(Message::text(json!({"type":"read_page", "reqId":"retry-b", "threadId":child, "before":1, "limit":1, "includeInherited":true, "inheritedCursor":valid_cursor}).to_string())).await.unwrap();
    let retry_b = frame_type(&mut ws, "page").await;
    assert_eq!(retry_a["inheritedHistory"], retry_b["inheritedHistory"]);
    let mut forged = valid_cursor.clone();
    assert!(forged.is_object(), "{page}");
    forged["through"] = json!(boundary + 1);
    ws.send(Message::text(json!({"type":"read_page", "reqId":"forged", "threadId":child, "before":1, "limit":1, "includeInherited":true, "inheritedCursor":forged}).to_string())).await.unwrap();
    let error = frame_type(&mut ws, "error").await;
    assert_eq!(error["reqId"], "forged");
    drop(ws);
    running.shutdown().await;
    let running =
        goat2_host::server::start_with_engine(restart_config, Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let store = running.host.store();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=test-token", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(json!({"type":"subscribe_thread", "subId":"restart", "threadId":child, "includeInherited":true}).to_string())).await.unwrap();
    let restarted = frame_type(&mut ws, "thread_caught_up").await;
    assert!(
        restarted["inheritedHistory"]
            .to_string()
            .contains("selected-marker")
    );
    assert!(
        !restarted["inheritedHistory"]
            .to_string()
            .contains("later-marker")
    );
    ws.send(Message::text(json!({"type":"read_page", "reqId":"after-restart-page", "threadId":child, "before":1, "limit":1, "includeInherited":true, "inheritedCursor":valid_cursor}).to_string())).await.unwrap();
    let resumed_page = frame_type(&mut ws, "page").await;
    assert_eq!(resumed_page["inheritedHistory"]["status"], "resolved");
    assert!(resumed_page["inheritedHistory"].get("nextCursor").is_none());
    store.delete(&source).unwrap();
    ws.send(Message::text(json!({"type":"subscribe_thread", "subId":"deleted", "threadId":child, "includeInherited":true}).to_string())).await.unwrap();
    let deleted = frame_type(&mut ws, "thread_caught_up").await;
    assert_eq!(
        deleted["inheritedHistory"]["status"], "incomplete",
        "{deleted}"
    );
    assert!(fake.calls().is_empty());
    let child_cursor = deleted["cursor"]["seq"].as_u64().unwrap();
    ws.send(Message::text(json!({"type":"send_input", "reqId":"live-input", "clientRequestId":"live-input", "threadId":child, "text":"new child input", "mode":"followup"}).to_string())).await.unwrap();
    let live = loop {
        let frame = frame_type(&mut ws, "thread_event").await;
        if frame["subId"] == "deleted" {
            break frame;
        }
    };
    assert_eq!(live["threadId"], child.to_string());
    assert!(live["line"]["seq"].as_u64().unwrap() > child_cursor);
    assert!(!live["line"].to_string().contains("selected-marker"));
    running.shutdown().await;
}

#[tokio::test]
async fn inherited_and_child_page_share_the_encoded_budget() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("test-token".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let store = running.host.store();
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let source = ThreadId::new("budget-source");
    let child = ThreadId::new("budget-child");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "source".into(),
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
        engine: card.engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    store.create(&source, created.clone()).unwrap();
    store
        .append(
            &source,
            vec![completed(
                &source,
                "selected",
                &format!("selected-marker{}", "s".repeat(32 * 1024)),
            )],
        )
        .unwrap();
    let mut fork = created;
    fork.forked_from = Some(ForkedFrom {
        thread_id: source.clone(),
        epoch: store.thread_epoch(&source),
        seq: store.last_seq(&source).unwrap(),
        run_id: Some(RunId::new("run")),
    });
    store.create(&child, fork).unwrap();
    let events = (0..31)
        .map(|i| completed(&child, &format!("child-{i}"), &"c".repeat(32 * 1024)))
        .collect();
    store.append(&child, events).unwrap();
    let mut before = store.last_seq(&child).unwrap() + 1;
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=test-token", running.ready.ws_url))
            .await
            .unwrap();
    let mut found = false;
    for i in 0..4 {
        ws.send(Message::text(json!({"type":"read_page", "reqId":format!("budget-{i}"), "threadId":child, "before":before, "limit":500, "includeInherited":true}).to_string())).await.unwrap();
        let page = frame_type(&mut ws, "page").await;
        assert!(
            page.to_string().len() <= goat2_contracts::limits::REPLAY_MAX_BYTES,
            "page exceeded budget"
        );
        if page["inheritedHistory"]
            .to_string()
            .contains("selected-marker")
        {
            found = true;
            break;
        }
        assert_eq!(
            page["inheritedHistory"]["status"], "pending",
            "{}",
            page["inheritedHistory"]
        );
        assert_eq!(page["hasMore"], true);
        before = page["lines"][0]["seq"].as_u64().unwrap();
    }
    assert!(found, "paging never reached inherited history");
    running.shutdown().await;
}
