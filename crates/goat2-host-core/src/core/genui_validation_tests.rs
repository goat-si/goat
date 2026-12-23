use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_contracts::{
    ContentStreamKind, EngineConfig, FollowUpMode, ItemCompleted, ItemId, LogEvent, ModelSelection,
    ProviderInstanceId, ThreadCreated, ThreadId, ThreadKind, TurnItemBody,
};

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn new_thread() -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "genui security".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            cwd: "/tmp".into(),
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            interaction_mode: None,
        },
        follow_up_mode: FollowUpMode::Followup,
        google_workspace_connectors: None,
    }
}

fn valid_genui_json() -> &'static str {
    r#"{"version":1,"cardId":"deploy-check","title":"Deploy Check","root":{"type":"text","id":"t1","text":"Ready to deploy"}}"#
}

fn malicious_script_genui_json() -> &'static str {
    r#"{"version":1,"cardId":"evil-xss","title":"<script>alert(1)</script>","root":{"type":"text","id":"t1","text":"hi"}}"#
}

fn malicious_path_traversal_genui_json() -> &'static str {
    r#"{"version":1,"cardId":"evil-path","intents":{"open":{"kind":"open_file","relativePath":"../../etc/passwd"}},"root":{"type":"button","id":"b1","label":"Open","intentId":"open"}}"#
}

fn assistant_event(thread: &ThreadId, item_id: &str, text: &str) -> LogEvent {
    let item = crate::engine::fake::assistant_item(thread, &ItemId::new(item_id), "turn-1", text);
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: "run-1".into(),
        item,
        engine_locator: None,
        blob: None,
    }))
}

#[test]
fn host_append_sanitizes_invalid_genui_and_interactive_card_before_persistence_and_preserves_valid()
{
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("thr-genui-persist");
    host.create(&thread, new_thread()).unwrap();

    let valid_block = format!("Before\n```genui\n{}\n```\nAfter", valid_genui_json());
    let evil_script_block = format!(
        "Intro\n```genui\n{}\n```\nOutro",
        malicious_script_genui_json()
    );
    let evil_interactive_block = format!(
        "Start\n~~~interactive-card title=\"Leak\"\n{}\n~~~\nEnd",
        malicious_path_traversal_genui_json()
    );
    let obfuscated_block = format!(
        "Quote\n> ```genui\n> {}\n> ```\nEntity\n```&#103;enui\n{}\n```\nTail",
        malicious_script_genui_json(),
        valid_genui_json()
    );

    host.append(
        &thread,
        vec![
            assistant_event(&thread, "m-valid", &valid_block),
            assistant_event(&thread, "m-script", &evil_script_block),
            assistant_event(&thread, "m-path", &evil_interactive_block),
            assistant_event(&thread, "m-obf", &obfuscated_block),
        ],
    )
    .unwrap();

    let lines = host.store().read_after(&thread, 0).unwrap();
    let texts: std::collections::HashMap<String, String> = lines
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    Some((done.item.id.as_str().to_owned(), text))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();

    // Valid card passes through completely unchanged.
    assert_eq!(texts["m-valid"], valid_block);

    // Malicious script block is neutralized before persistence.
    assert!(
        !texts["m-script"].contains("```genui"),
        "invalid genui fence persisted: {}",
        texts["m-script"]
    );
    assert!(
        !texts["m-script"].contains("<script>"),
        "malicious script payload persisted: {}",
        texts["m-script"]
    );
    assert!(texts["m-script"].contains("Intro"));
    assert!(texts["m-script"].contains("Outro"));

    // Malicious interactive-card block with path traversal is neutralized before persistence.
    assert!(
        !texts["m-path"].contains("interactive-card"),
        "invalid interactive-card fence persisted: {}",
        texts["m-path"]
    );
    assert!(
        !texts["m-path"].contains("../../etc/passwd"),
        "path traversal payload persisted: {}",
        texts["m-path"]
    );
    assert!(texts["m-path"].contains("Start"));
    assert!(texts["m-path"].contains("End"));

    // Container-prefixed and HTML-entity-obfuscated genui fences fail closed.
    assert!(
        !texts["m-obf"].contains("```genui"),
        "blockquoted genui fence persisted: {}",
        texts["m-obf"]
    );
    assert!(
        !texts["m-obf"].contains("&#103;enui"),
        "entity-obfuscated genui fence persisted: {}",
        texts["m-obf"]
    );
    assert!(
        !texts["m-obf"].contains("<script>"),
        "blockquoted script payload persisted: {}",
        texts["m-obf"]
    );
}

#[test]
fn host_append_sanitizes_tool_output_and_child_reported_genui_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("thr-genui-tools");
    host.create(&thread, new_thread()).unwrap();

    let evil = format!("```genui\n{}\n```", malicious_script_genui_json());
    let mut tool_item =
        crate::engine::fake::assistant_item(&thread, &ItemId::new("tool-1"), "turn-1", "");
    tool_item.body = TurnItemBody::DynamicTool {
        tool_name: Some("fetch".into()),
        input: serde_json::json!({}),
        output: Some(serde_json::json!({ "body": evil })),
        output_omitted: None,
        tool_summary: Some(evil.clone()),
        output_meta: None,
    };

    host.append(
        &thread,
        vec![
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: "run-1".into(),
                item: tool_item,
                engine_locator: None,
                blob: None,
            })),
            LogEvent::ChildReported(goat2_contracts::ChildReported {
                child_thread_id: ThreadId::new("child-1"),
                child_run_id: None,
                status: goat2_contracts::ChildResultStatus::Completed,
                summary: evil.clone(),
                child_cursor: goat2_contracts::ThreadCursor {
                    epoch: goat2_contracts::Epoch::new("e1"),
                    seq: 1,
                },
            }),
        ],
    )
    .unwrap();

    let lines = host.store().read_after(&thread, 0).unwrap();
    for line in lines {
        match line.event {
            LogEvent::ItemCompleted(done) => {
                if let Some(blob) = &done.blob {
                    let raw =
                        String::from_utf8(host.store().read_blob(&thread, blob).unwrap()).unwrap();
                    assert!(
                        !raw.contains("<script>") && !raw.contains("```genui"),
                        "malicious genui block persisted in tool blob: {raw}"
                    );
                }
                if let TurnItemBody::DynamicTool { tool_summary, .. } = &done.item.body {
                    let s = tool_summary.as_deref().unwrap_or_default();
                    assert!(
                        !s.contains("<script>") && !s.contains("```genui"),
                        "malicious genui block persisted in tool_summary: {s}"
                    );
                }
            }
            LogEvent::ChildReported(rep) => {
                assert!(
                    !rep.summary.contains("<script>") && !rep.summary.contains("```genui"),
                    "malicious genui block persisted in child.reported summary: {}",
                    rep.summary
                );
            }
            _ => {}
        }
    }
}

#[test]
fn host_stream_text_holds_and_sanitizes_invalid_genui_blocks_before_broadcast_and_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("thr-genui-stream");
    host.create(&thread, new_thread()).unwrap();

    let (mut rx, _) = host.watch(&thread);
    let item_id = ItemId::new("stream-1");

    // Stream normal prefix + invalid genui card split across chunks.
    host.stream_text(&thread, &item_id, ContentStreamKind::AssistantText, "Hi!\n");
    host.stream_text(
        &thread,
        &item_id,
        ContentStreamKind::AssistantText,
        "```gen",
    );
    host.stream_text(
        &thread,
        &item_id,
        ContentStreamKind::AssistantText,
        &format!("ui\n{}", malicious_script_genui_json()),
    );

    // Snapshot while the invalid fence is still open MUST NOT leak the unvalidated genui payload.
    let (_rx2, snapshot) = host.watch(&thread);
    let snap_text = snapshot
        .iter()
        .find(|s| s.item_id == item_id)
        .map(|s| s.text.as_str())
        .unwrap_or("");
    assert!(
        !snap_text.contains("```genui") && !snap_text.contains("<script>"),
        "unvalidated genui leaked into live snapshot: {snap_text}"
    );

    // Close fence and finish stream.
    host.stream_text(
        &thread,
        &item_id,
        ContentStreamKind::AssistantText,
        "\n```\nBye!",
    );
    host.stream_done(&thread, &item_id);

    let mut streamed = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let ThreadLive::Text { text, .. } = ev {
            streamed.push_str(&text);
        }
    }
    assert!(streamed.contains("Hi!"));
    assert!(streamed.contains("Bye!"));
    assert!(
        !streamed.contains("```genui"),
        "invalid genui fence streamed on ThreadLive::Text: {streamed}"
    );
    assert!(
        !streamed.contains("<script>"),
        "malicious script payload streamed on ThreadLive::Text: {streamed}"
    );

    // Valid card streamed in chunks passes through unchanged.
    let valid_id = ItemId::new("stream-valid");
    let valid_card = format!("Ok\n```genui\n{}\n```\nDone", valid_genui_json());
    for chunk in valid_card.as_bytes().chunks(13) {
        let s = std::str::from_utf8(chunk).unwrap();
        host.stream_text(&thread, &valid_id, ContentStreamKind::AssistantText, s);
    }
    host.stream_done(&thread, &valid_id);

    let mut valid_streamed = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let ThreadLive::Text {
            item_id: id, text, ..
        } = ev
            && id == valid_id
        {
            valid_streamed.push_str(&text);
        }
    }
    assert_eq!(valid_streamed, valid_card);
}
