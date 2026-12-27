//! Command-level coverage for reading completed turn items from the thread log.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, EngineItemLocator, ItemCompleted, LogEvent, ModelSelection, ThreadId, ThreadKind,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct Fixture {
    host: Host,
    fake: FakeEngine,
    thread: ThreadId,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_script(FakeScript::default()).await
    }

    async fn with_script(script: FakeScript) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, report) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(script);
        assert!(report.settled.is_empty());
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let thread = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "start".into(),
                client_request_id: "start".into(),
                kind: ThreadKind::User,
                title: Some("detail test".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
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

    fn item(&self, id: &str, body: TurnItemBody) -> TurnItem {
        self.item_in("run-1", id, body)
    }

    fn item_in(&self, run: &str, id: &str, body: TurnItemBody) -> TurnItem {
        TurnItem {
            id: id.into(),
            thread_id: self.thread.clone(),
            run_id: Some(run.into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 7,
            status: TurnItemStatus::Completed,
            title: Some("kept title".into()),
            started_at: None,
            completed_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            body,
        }
    }

    fn append(&self, item: TurnItem, locator: Option<EngineItemLocator>) {
        self.append_in("run-1", item, locator);
    }

    fn append_in(&self, run: &str, item: TurnItem, locator: Option<EngineItemLocator>) {
        self.host
            .store()
            .append(
                &self.thread,
                vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: run.into(),
                    item,
                    engine_locator: locator,
                    blob: None,
                    full_item: None,
                }))],
            )
            .unwrap();
    }

    async fn get(
        &self,
        id: &str,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.get_keyed(id, &format!("get-{id}")).await
    }

    async fn get_keyed(
        &self,
        id: &str,
        key: &str,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.get_in(id, None, key).await
    }

    async fn get_in(
        &self,
        id: &str,
        run: Option<&str>,
        key: &str,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::GetTurnItem {
                machine: None,
                req_id: format!("get-{key}"),
                client_request_id: key.into(),
                thread_id: self.thread.clone(),
                item_id: id.into(),
                run_id: run.map(Into::into),
            })
            .await
    }
}

#[tokio::test]
async fn returns_the_latest_kept_item() {
    let f = Fixture::new().await;
    let body = |text: &str| TurnItemBody::Reasoning {
        text: text.into(),
        streaming: false,
    };
    f.append(f.item("item", body("old")), None);
    let expected = f.item("item", body("new"));
    f.append(expected.clone(), None);
    assert_eq!(
        f.get("item").await.unwrap().turn_item,
        Some(Box::new(expected))
    );
}

#[tokio::test]
async fn restores_the_full_body_from_a_blob() {
    let f = Fixture::new().await;
    let text = "full detail 🐐".repeat(8000);
    let expected = f.item(
        "blob",
        TurnItemBody::Reasoning {
            text,
            streaming: false,
        },
    );
    f.append(expected.clone(), None);
    let lines = f.host.store().read_after(&f.thread, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
        LogEvent::ItemCompleted(item) if item.item.id.as_str() == "blob" && item.blob.is_some())));
    assert_eq!(
        f.get("blob").await.unwrap().turn_item,
        Some(Box::new(expected))
    );
}

/// A line written before tool output was kept (no blob) can only be re-read from a live session.
#[tokio::test]
async fn omitted_output_without_a_session_is_not_available() {
    let f = Fixture::new().await;
    let body: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("omitted", body),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-1".into(),
        }),
    );
    let lines = f.host.store().read_after(&f.thread, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
        LogEvent::ItemCompleted(item) if matches!(&item.item.body,
            TurnItemBody::CommandExecution { output: None, output_omitted: Some(true), .. }))));
    assert_eq!(f.get("omitted").await.unwrap_err().reason, "not_available");
}

/// Owner 2026-12-01: the kept output comes from the item's blob, also while a session runs that
/// could answer otherwise: the engine is not asked.
#[tokio::test]
async fn kept_output_is_read_from_its_blob_and_not_from_the_engine() {
    let f = Fixture::new().await;
    let locator = |id: &str| EngineItemLocator {
        turn_id: "turn-1".into(),
        item_id: id.into(),
    };
    let command: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "output": "kept output"
    }))
    .unwrap();
    f.append(f.item("kept", command), Some(locator("native-kept")));
    let big = "\"q\" ".repeat(100_000);
    let dynamic: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "t", "input": {"a": 1}, "output": {"text": big}
    }))
    .unwrap();
    f.append(f.item("dyn", dynamic), Some(locator("native-dyn")));
    // Without a session (the fake cannot re-read items anyway).
    let got = f.get("kept").await.unwrap().turn_item.unwrap();
    assert!(matches!(&got.body,
        TurnItemBody::CommandExecution { output: Some(o), output_omitted: None, .. } if o == "kept output"));
    let got = f.get("dyn").await.unwrap().turn_item.unwrap();
    let TurnItemBody::DynamicTool {
        output: Some(serde_json::Value::String(cut)),
        output_omitted: None,
        input,
        ..
    } = &got.body
    else {
        panic!("{:?}", got.body)
    };
    // Cut as its JSON text, the start kept, within the detail budget.
    assert!(cut.starts_with("{\"text\":\"\\\"q\\\" "), "{}", &cut[..20]);
    assert!(cut.ends_with(goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER));
    assert!(cut.len() <= 256 * 1024);
    assert!(!input.is_null());
    // With a live session whose engine would answer otherwise, the blob still wins.
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    f.fake.set_read_item(
        "turn-1",
        "native-kept",
        f.item(
            "kept",
            serde_json::from_value(serde_json::json!({
                "type": "command_execution", "input": "engine", "output": "engine output"
            }))
            .unwrap(),
        ),
    );
    for n in 0..20 {
        let got = f.get_keyed("kept", &format!("live{n}")).await.unwrap();
        assert!(matches!(&got.turn_item.unwrap().body,
            TurnItemBody::CommandExecution { output: Some(o), .. } if o == "kept output"));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn unknown_item_is_reported() {
    let f = Fixture::new().await;
    assert_eq!(
        f.get("missing").await.unwrap_err().reason,
        "request_not_found"
    );
}

/// A read keeps no reply: a repeat with the same key reads again (lane E review: the dedupe cache
/// would otherwise hold whole items and replay a stale refusal).
#[tokio::test]
async fn a_repeated_read_reads_again() {
    let f = Fixture::new().await;
    assert_eq!(
        f.get_keyed("later", "same-key").await.unwrap_err().reason,
        "request_not_found"
    );
    let item = f.item(
        "later",
        TurnItemBody::Reasoning {
            text: "now here".into(),
            streaming: false,
        },
    );
    f.append(item.clone(), None);
    let again = f.get_keyed("later", "same-key").await.unwrap();
    assert_eq!(again.turn_item, Some(Box::new(item)));
    assert_ne!(again.deduped, Some(true));
}

/// Text restored from a blob is bounded like output (v1 WireProjection detail limit).
#[tokio::test]
async fn blob_text_is_bounded() {
    let f = Fixture::new().await;
    let item = f.item(
        "huge",
        TurnItemBody::Reasoning {
            text: "x".repeat(600 * 1024),
            streaming: false,
        },
    );
    f.append(item, None);
    let Some(TurnItemBody::Reasoning { text, .. }) =
        f.get("huge").await.unwrap().turn_item.map(|i| i.body)
    else {
        panic!("reasoning item")
    };
    assert!(text.len() <= 256 * 1024, "{}", text.len());
    assert!(text.ends_with("output truncated for transport"));
}

/// An old line (no blob) with a live session: only the omitted output comes from the engine; the
/// item's identity, status and title stay the log's. An engine that lost the item answers
/// not_available.
#[tokio::test]
async fn omitted_output_is_read_from_the_live_session() {
    let f = Fixture::new().await;
    // A message starts the thread's engine session.
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("live", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-live".into(),
        }),
    );
    let mut engine_item = f.item(
        "other-id",
        serde_json::from_value(serde_json::json!({
            "type": "command_execution", "input": "engine input", "output": "the whole output"
        }))
        .unwrap(),
    );
    engine_item.title = Some("engine title".into());
    engine_item.status = TurnItemStatus::Failed;
    f.fake.set_read_item("turn-1", "native-live", engine_item);
    let mut got = None;
    for _ in 0..100 {
        match f.get_keyed("live", &format!("k{}", got.is_none())).await {
            Ok(v) => {
                got = v.turn_item;
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    let got = got.expect("read through the live session");
    assert_eq!(got.id.as_str(), "live");
    assert_eq!(got.title.as_deref(), Some("kept title"));
    assert_eq!(got.status, TurnItemStatus::Completed);
    assert!(matches!(got.body,
        TurnItemBody::CommandExecution { input, output: Some(output), output_omitted: None, .. }
            if input == "echo detail" && output == "the whole output"));
}

/// A goat_call is logged with only its target ({path}); expanding it shows the engine's full
/// arguments (lane B 13b; v1's detail view returned the whole input).
#[tokio::test]
async fn the_engines_full_input_replaces_the_logged_target() {
    let f = Fixture::new().await;
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": {"path": "html.render"}, "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("call", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-call".into(),
        }),
    );
    let full_input =
        serde_json::json!({"path": "html.render", "args": {"title": "Report", "height": 240}});
    f.fake.set_read_item(
        "turn-1",
        "native-call",
        f.item(
            "call",
            serde_json::from_value(serde_json::json!({
                "type": "dynamic_tool", "toolName": "goat.goat_call", "input": full_input, "output": {"status": "ok"}
            }))
            .unwrap(),
        ),
    );
    let mut got = None;
    for n in 0..100 {
        match f.get_keyed("call", &format!("k{n}")).await {
            Ok(v) => {
                got = v.turn_item;
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    let Some(TurnItemBody::DynamicTool { input, output, .. }) = got.map(|i| i.body) else {
        panic!("dynamic tool read through the live session")
    };
    assert_eq!(input, full_input);
    assert_eq!(output, Some(serde_json::json!({"status": "ok"})));
}

/// Shared setup for the goat_call read cases: a live session and a call logged with its target.
async fn goat_call_read(engine_body: serde_json::Value) -> TurnItemBody {
    let f = Fixture::new().await;
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": {"path": "html.render"}, "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("call", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-call".into(),
        }),
    );
    f.fake.set_read_item(
        "turn-1",
        "native-call",
        f.item("call", serde_json::from_value(engine_body).unwrap()),
    );
    for n in 0..100 {
        if let Ok(v) = f.get_keyed("call", &format!("k{n}")).await {
            return v.turn_item.unwrap().body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no live session read")
}

/// An engine read without arguments keeps the logged target.
#[tokio::test]
async fn an_engine_read_without_input_keeps_the_logged_target() {
    let body = goat_call_read(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": null, "output": {"status": "ok"}
    }))
    .await;
    let TurnItemBody::DynamicTool { input, .. } = body else {
        panic!("dynamic tool")
    };
    assert_eq!(input, serde_json::json!({"path": "html.render"}));
}

/// Arguments and output share one 256 KiB budget (lane E): both large still fit in it.
#[tokio::test]
async fn arguments_and_output_share_the_detail_budget() {
    let big = "a".repeat(200 * 1024);
    let body = goat_call_read(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call",
        "input": {"path": "html.render", "args": {"html": big}}, "output": big
    }))
    .await;
    let TurnItemBody::DynamicTool { input, output, .. } = body else {
        panic!("dynamic tool")
    };
    let size = |v: &serde_json::Value| v.as_str().map_or_else(|| v.to_string().len(), str::len);
    let total = size(&input) + size(&output.unwrap());
    assert!(total <= 256 * 1024, "{total}");
    assert!(
        input
            .as_str()
            .is_some_and(|s| s.ends_with("output truncated for transport"))
    );
}

/// C5-27, owner P1: ACP item ids repeat across runs (the agent relaunched on its resumed session
/// numbers its turns from 1 again; Jun's Dev thread had one id in 7 runs). With runId the read
/// returns that run's item, never another run's; without it the newest, as before.
#[tokio::test]
async fn a_run_addressed_read_returns_that_runs_item() {
    let f = Fixture::new().await;
    let body = |text: &str| TurnItemBody::Reasoning {
        text: text.into(),
        streaming: false,
    };
    let mut items = Vec::new();
    for (run, text) in [("run-1", "first"), ("run-2", "second"), ("run-3", "third")] {
        let item = f.item_in(run, "acp-turn-s-2:assistant:2", body(text));
        f.append_in(run, item.clone(), None);
        items.push(item);
    }
    // Another item after them, so the newest match is not simply the last line.
    f.append(f.item("other", body("other")), None);
    for (n, run) in ["run-1", "run-2", "run-3"].into_iter().enumerate() {
        let got = f
            .get_in("acp-turn-s-2:assistant:2", Some(run), &format!("k{n}"))
            .await;
        assert_eq!(got.unwrap().turn_item.as_deref(), Some(&items[n]), "{run}");
    }
    let newest = f.get_in("acp-turn-s-2:assistant:2", None, "k-none").await;
    assert_eq!(newest.unwrap().turn_item.as_deref(), Some(&items[2]));
    let missing = f
        .get_in("acp-turn-s-2:assistant:2", Some("run-other"), "k-other")
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "request_not_found");
    // An item the run does not have: not found, although other runs have it.
    let missing = f
        .get_in("other", Some("run-2"), "k-other-2")
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "request_not_found");
}

/// The engine is asked with the matched run's own locator: expanding an older run's row re-reads
/// that run's tool output, never a later run's under the same item id.
#[tokio::test]
async fn a_run_addressed_read_asks_the_engine_with_that_runs_locator() {
    let f = Fixture::new().await;
    // A message starts the thread's engine session.
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let omitted = |input: &str| -> TurnItemBody {
        serde_json::from_value(serde_json::json!({
            "type": "command_execution", "input": input, "outputOmitted": true
        }))
        .unwrap()
    };
    let full = |output: &str| -> TurnItemBody {
        serde_json::from_value(serde_json::json!({
            "type": "command_execution", "input": "engine", "output": output
        }))
        .unwrap()
    };
    let id = "acp-turn-s-1:tool:1";
    for (run, turn) in [("run-1", "turn-a"), ("run-2", "turn-b")] {
        let item = f.item_in(run, id, omitted(&format!("logged {run}")));
        f.append_in(
            run,
            item,
            Some(EngineItemLocator {
                turn_id: turn.into(),
                item_id: format!("native-{turn}"),
            }),
        );
        f.fake.set_read_item(
            turn,
            &format!("native-{turn}"),
            f.item_in(run, id, full(&format!("output of {run}"))),
        );
    }
    let output = |item: TurnItem| match item.body {
        TurnItemBody::CommandExecution {
            input,
            output: Some(output),
            ..
        } => (input, output),
        body => panic!("command output, got {body:?}"),
    };
    for (n, (run, expected)) in [
        (Some("run-1"), ("logged run-1", "output of run-1")),
        (Some("run-2"), ("logged run-2", "output of run-2")),
        (None, ("logged run-2", "output of run-2")),
    ]
    .into_iter()
    .enumerate()
    {
        // The session may still be starting: retry until it answers.
        let mut got = None;
        for attempt in 0..100 {
            match f.get_in(id, run, &format!("k{n}-{attempt}")).await {
                Ok(v) => {
                    got = v.turn_item.map(|item| *item);
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        }
        let (input, out) = output(got.expect("read through the live session"));
        assert_eq!((input.as_str(), out.as_str()), expected, "{run:?}");
    }
}

/// G25 2C (C5-40): a native subagent's run comes from its running session as reply-only
/// activity; the item keeps the log's identity, and missing result/model/duration are filled.
/// Without a session or a reader the reply is the log's item and carries no activity.
#[tokio::test]
async fn a_subagent_item_carries_its_runs_activity_from_the_live_session() {
    let f = Fixture::new().await;
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "subagent", "subagentId": "task-1", "origin": "provider_native", "driver": "antigravity",
        "providerInstanceId": "antigravity", "childThreadId": null, "childSessionId": "1bd56ad6-8454-440f-8cd8-e7a90e0bc654",
        "prompt": "find the failing test", "result": null
    }))
    .unwrap();
    f.append(f.item("turn-1:subagent:task-1", logged), None);
    // No session yet: the log's item, no activity.
    let before = f.get("turn-1:subagent:task-1").await.unwrap();
    assert!(before.subagent_activity.is_none());
    f.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let activity: goat2_contracts::SubagentActivity = serde_json::from_value(serde_json::json!({
        "steps": [{"kind": "input", "text": "find the failing test"},
                  {"kind": "model", "model": "gemini-4-neon-high", "text": "The failing test is a.", "tools": ["run_command"]}],
        "truncated": false
    }))
    .unwrap();
    f.fake.set_subagent_detail(
        "turn-1:subagent:task-1",
        goat2_engine_api::SubagentDetail {
            activity: activity.clone(),
            result: Some("The failing test is a.".into()),
            model: Some("gemini-4-neon-high".into()),
            duration_ms: Some(119_000),
        },
    );
    let mut got = None;
    for n in 0..100 {
        let value = f
            .get_keyed("turn-1:subagent:task-1", &format!("k{n}"))
            .await
            .unwrap();
        if value.subagent_activity.is_some() {
            got = Some(value);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let got = got.expect("activity read through the live session");
    assert_eq!(got.subagent_activity, Some(activity));
    let item = got.turn_item.unwrap();
    assert_eq!(item.id.as_str(), "turn-1:subagent:task-1");
    assert!(matches!(item.body,
        TurnItemBody::Subagent { result: Some(result), model: Some(model), duration_ms: Some(119_000), child_session_id: Some(_), .. }
            if result == "The failing test is a." && model == "gemini-4-neon-high"));
    // The read wrote nothing: no file under the host's data folder holds the activity.
    fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                files(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut all = Vec::new();
    files(f._dir.path(), &mut all);
    for path in all {
        let bytes = std::fs::read(&path).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("subagentActivity") && !text.contains("run_command"),
            "{} holds the reply-only activity",
            path.display()
        );
    }
}

impl Fixture {
    async fn start_manual_turn(&self, key: &str) -> (String, goat2_contracts::RunId) {
        self.host
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: format!("send-{key}"),
                client_request_id: key.into(),
                thread_id: self.thread.clone(),
                text: "go".into(),
                mode: goat2_contracts::InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
        let turn_id = {
            let mut found = None;
            for _ in 0..200 {
                if let Some(turn_id) = self.fake.active_turn(&self.thread) {
                    found = Some(turn_id);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            found.expect("manual turn did not start")
        };
        // Wait until the actor has appended RunStarted for this turn so active_run is live.
        let run_id = {
            let mut found = None;
            for _ in 0..200 {
                let lines = self.host.store().read_after(&self.thread, 0).unwrap();
                if let Some(run_id) = lines.iter().rev().find_map(|line| match &line.event {
                    LogEvent::RunStarted(started) => Some(started.run_id.clone()),
                    _ => None,
                }) {
                    found = Some(run_id);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            found.expect("run.started not logged")
        };
        (turn_id, run_id)
    }

    async fn wait_running_item(&self, id: &str, pred: impl Fn(&TurnItem) -> bool) -> Arc<TurnItem> {
        for _ in 0..200 {
            if let Some(item) = self
                .host
                .running_items(&self.thread)
                .into_iter()
                .find(|item| item.id.as_str() == id && pred(item))
            {
                return item;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("running item {id} did not reach expected state");
    }

    async fn wait_completed_item(&self, id: &str, run_id: &str) {
        for _ in 0..200 {
            let lines = self.host.store().read_after(&self.thread, 0).unwrap();
            if lines.iter().any(|line| matches!(&line.event,
                LogEvent::ItemCompleted(done) if done.item.id.as_str() == id && done.run_id.as_str() == run_id))
                && !self
                    .host
                    .running_items(&self.thread)
                    .iter()
                    .any(|item| item.id.as_str() == id)
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("completed item {id} for {run_id} did not land");
    }
}

/// Running native subagents live in `running_items` (live-only `ItemStarted`, never logged):
/// `get_turn_item` returns the live item AND reads its live `subagent_activity` from the session.
#[tokio::test]
async fn a_running_subagent_item_returns_live_item_and_subagent_activity() {
    let f = Fixture::with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    let (turn_id, run_id) = f.start_manual_turn("live-sub").await;
    let item_id = format!("{turn_id}:subagent:task-live");
    let mut live_item = f.item_in(
        run_id.as_str(),
        &item_id,
        serde_json::from_value(serde_json::json!({
            "type": "subagent",
            "subagentId": "task-live",
            "origin": "provider_native",
            "driver": "antigravity",
            "providerInstanceId": "antigravity",
            "childThreadId": null,
            "childSessionId": "1bd56ad6-8454-440f-8cd8-e7a90e0bc654",
            "prompt": "inspect running subagent",
            "progress": "running cargo test",
            "result": null
        }))
        .unwrap(),
    );
    live_item.status = TurnItemStatus::Running;
    live_item.title = Some("Test Runner".into());
    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: Box::new(live_item),
        },
    ));
    f.wait_running_item(&item_id, |i| i.status == TurnItemStatus::Running)
        .await;

    let activity: goat2_contracts::SubagentActivity = serde_json::from_value(serde_json::json!({
        "steps": [
            {"kind": "input", "text": "inspect running subagent"},
            {"kind": "model", "model": "gemini-4-neon-high", "text": "Running tests now.", "tools": ["run_command"]}
        ],
        "truncated": false
    }))
    .unwrap();
    f.fake.set_subagent_detail(
        &item_id,
        goat2_engine_api::SubagentDetail {
            activity: activity.clone(),
            result: Some("Running tests now.".into()),
            model: Some("gemini-4-neon-high".into()),
            duration_ms: Some(4_200),
        },
    );

    let got = f.get(&item_id).await.unwrap();
    assert_eq!(got.subagent_activity, Some(activity));
    let item = got.turn_item.unwrap();
    assert_eq!(item.id.as_str(), item_id);
    assert_eq!(item.run_id.as_ref(), Some(&run_id));
    assert_eq!(item.status, TurnItemStatus::Running);
    assert_eq!(item.title.as_deref(), Some("Test Runner"));
    assert!(matches!(
        &item.body,
        TurnItemBody::Subagent {
            progress: Some(progress),
            result: Some(result),
            model: Some(model),
            duration_ms: Some(4_200),
            ..
        } if progress == "running cargo test"
            && result == "Running tests now."
            && model == "gemini-4-neon-high"
    ));

    // Cleanly finish the turn and confirm unknown ids still return request_not_found.
    assert!(f.fake.finish_turn(&f.thread, "done"));
    assert_eq!(
        f.get_keyed("missing-during-or-after", "k-miss")
            .await
            .unwrap_err()
            .reason,
        "request_not_found"
    );
}

/// Repeated `ItemStarted` snapshots for a running subagent overwrite in order so `get_turn_item`
/// returns the latest live snapshot, then transitions seamlessly to the stored `ItemCompleted`.
#[tokio::test]
async fn a_running_subagent_returns_latest_live_update_then_completed_item() {
    let f = Fixture::with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    let (turn_id, run_id) = f.start_manual_turn("upd-sub").await;
    let item_id = format!("{turn_id}:subagent:task-upd");

    let make = |status: TurnItemStatus,
                progress: Option<&str>,
                model: Option<&str>,
                result: Option<&str>| {
        let mut item = f.item_in(
            run_id.as_str(),
            &item_id,
            TurnItemBody::Subagent {
                subagent_id: "task-upd".into(),
                origin: goat2_contracts::SubagentOrigin::ProviderNative,
                driver: "antigravity".into(),
                provider_instance_id: "antigravity".into(),
                child_thread_id: None,
                child_session_id: None,
                model: model.map(str::to_owned),
                duration_ms: None,
                prompt: "check updates".into(),
                progress: progress.map(str::to_owned),
                result: result.map(str::to_owned),
                workflow: None,
            },
        );
        item.status = status;
        item.title = Some("Researcher".into());
        item
    };

    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: Box::new(make(TurnItemStatus::Pending, None, None, None)),
        },
    ));
    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: Box::new(make(
                TurnItemStatus::Running,
                Some("searching files"),
                None,
                None,
            )),
        },
    ));
    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: Box::new(make(
                TurnItemStatus::Running,
                Some("reading commands.rs"),
                Some("gemini-4-neon-high"),
                None,
            )),
        },
    ));
    f.wait_running_item(&item_id, |i| {
        matches!(
            &i.body,
            TurnItemBody::Subagent {
                progress: Some(p),
                ..
            } if p == "reading commands.rs"
        )
    })
    .await;

    let live = f
        .get_keyed(&item_id, "k-live")
        .await
        .unwrap()
        .turn_item
        .unwrap();
    assert_eq!(live.status, TurnItemStatus::Running);
    assert!(matches!(
        &live.body,
        TurnItemBody::Subagent {
            progress: Some(progress),
            model: Some(model),
            result: None,
            ..
        } if progress == "reading commands.rs" && model == "gemini-4-neon-high"
    ));

    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(make(
                TurnItemStatus::Completed,
                None,
                Some("gemini-4-neon-high"),
                Some("all done"),
            )),
            locator: None,
        },
    ));
    f.wait_completed_item(&item_id, run_id.as_str()).await;

    let done = f
        .get_keyed(&item_id, "k-done")
        .await
        .unwrap()
        .turn_item
        .unwrap();
    assert_eq!(done.status, TurnItemStatus::Completed);
    assert!(matches!(
        &done.body,
        TurnItemBody::Subagent {
            result: Some(result),
            ..
        } if result == "all done"
    ));
    assert!(f.fake.finish_turn(&f.thread, "done"));
}

/// Repeated `item_id` across two runs where run 1 is completed in the log (even > 1 page behind)
/// and run 2 is currently running:
/// - `run: None` returns run 2's live item (never falls back to run 1's stale completed item)
/// - `run: Some(run2)` returns run 2's live item (with live `subagent_activity`)
/// - `run: Some(run1)` returns run 1's completed item (without misattributing run 2's live activity)
/// - `run: Some(other)` returns `request_not_found`.
#[tokio::test]
async fn repeated_item_id_prefers_live_run_and_respects_run_id_filter() {
    let f = Fixture::with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    let shared_id = "shared-subagent-id";
    let run1_item = f.item_in(
        "run-1",
        shared_id,
        serde_json::from_value(serde_json::json!({
            "type": "subagent",
            "subagentId": "task-1",
            "origin": "provider_native",
            "driver": "antigravity",
            "providerInstanceId": "antigravity",
            "childThreadId": null,
            "prompt": "run 1 prompt",
            "result": "run 1 result"
        }))
        .unwrap(),
    );
    f.append_in("run-1", run1_item.clone(), None);
    // Pad > 200 log events so reading run-1 exercises backward pagination across store pages.
    for n in 0..220 {
        f.append_in(
            "run-1",
            f.item_in(
                "run-1",
                &format!("pad-{n}"),
                TurnItemBody::Reasoning {
                    text: format!("pad {n}"),
                    streaming: false,
                },
            ),
            None,
        );
    }

    let (turn_id, run2_id) = f.start_manual_turn("run-2-start").await;
    assert_ne!(run2_id.as_str(), "run-1");

    let mut run2_item = f.item_in(
        run2_id.as_str(),
        shared_id,
        serde_json::from_value(serde_json::json!({
            "type": "subagent",
            "subagentId": "task-2",
            "origin": "provider_native",
            "driver": "antigravity",
            "providerInstanceId": "antigravity",
            "childThreadId": null,
            "prompt": "run 2 prompt",
            "progress": "run 2 working",
            "result": null
        }))
        .unwrap(),
    );
    run2_item.status = TurnItemStatus::Running;
    assert!(f.fake.emit(
        &f.thread,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: Box::new(run2_item),
        },
    ));
    f.wait_running_item(shared_id, |i| i.run_id.as_ref() == Some(&run2_id))
        .await;

    let run2_activity: goat2_contracts::SubagentActivity =
        serde_json::from_value(serde_json::json!({
            "steps": [{"kind": "input", "text": "run 2 prompt"}],
            "truncated": false
        }))
        .unwrap();
    f.fake.set_subagent_detail(
        shared_id,
        goat2_engine_api::SubagentDetail {
            activity: run2_activity.clone(),
            result: None,
            model: Some("gemini-4-neon-high".into()),
            duration_ms: Some(1_000),
        },
    );

    // run: None -> run 2's live item + live activity.
    let newest = f.get_in(shared_id, None, "k-none").await.unwrap();
    assert_eq!(newest.subagent_activity, Some(run2_activity.clone()));
    let newest_item = newest.turn_item.unwrap();
    assert_eq!(newest_item.run_id.as_ref(), Some(&run2_id));
    assert_eq!(newest_item.status, TurnItemStatus::Running);
    assert!(matches!(
        &newest_item.body,
        TurnItemBody::Subagent {
            prompt,
            progress: Some(progress),
            model: Some(model),
            ..
        } if prompt == "run 2 prompt"
            && progress == "run 2 working"
            && model == "gemini-4-neon-high"
    ));

    // run: Some(run2) -> run 2's live item + live activity.
    let explicit_run2 = f
        .get_in(shared_id, Some(run2_id.as_str()), "k-run2")
        .await
        .unwrap();
    assert_eq!(explicit_run2.subagent_activity, Some(run2_activity));
    assert_eq!(
        explicit_run2
            .turn_item
            .as_ref()
            .and_then(|i| i.run_id.as_ref()),
        Some(&run2_id)
    );
    assert_eq!(
        explicit_run2.turn_item.as_ref().map(|i| i.status.clone()),
        Some(TurnItemStatus::Running)
    );

    // run: Some(run1) -> run 1's completed item across page boundary, without run 2's live activity.
    let explicit_run1 = f.get_in(shared_id, Some("run-1"), "k-run1").await.unwrap();
    assert_eq!(explicit_run1.turn_item, Some(Box::new(run1_item)));
    assert!(explicit_run1.subagent_activity.is_none());

    // run: Some(run-missing) -> request_not_found.
    let missing = f
        .get_in(shared_id, Some("run-missing"), "k-missing")
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "request_not_found");

    assert!(f.fake.finish_turn(&f.thread, "done"));
}

#[tokio::test]
async fn file_change_patch_without_locator_restores_mid_turn_from_blob_and_legacy_diff_str_still_works()
 {
    let f = Fixture::new().await;
    let patch = concat!(
        "diff --git a/950_notes.md b/950_notes.md\n",
        "new file mode 100644\n",
        "--- /dev/null\n",
        "+++ b/950_notes.md\n",
        "@@ -0,0 +1,2 @@\n",
        "+# Title\n",
        "+Body line\n",
    );
    let fc = f.item(
        "fc-live",
        TurnItemBody::FileChange {
            file_name: "950_notes.md".into(),
            additions: Some(2),
            deletions: Some(0),
            diff_str: None,
            patch: Some(patch.into()),
            patch_omitted: None,
            changes: None,
        },
    );
    // ACP (Antigravity/Grok/FX), Claude, and SDK emit locator: None.
    f.append(fc, None);
    let got = f
        .get("fc-live")
        .await
        .expect("get_turn_item must restore FileChange.patch from blob even with locator: None")
        .turn_item
        .unwrap();
    assert!(
        matches!(
            &got.body,
            TurnItemBody::FileChange {
                patch: Some(restored),
                patch_omitted: None,
                diff_str: None,
                ..
            } if restored == patch
        ),
        "unexpected restored FileChange: {:?}",
        got.body
    );

    // Legacy oversized diff_str (> 64 KiB) with patch: None still restores into diff_str.
    let big_diff_str = format!("@@ -1,1 +1,2 @@\n-old\n+{}\n", "a".repeat(70_000));
    let legacy = f.item(
        "fc-legacy",
        TurnItemBody::FileChange {
            file_name: "legacy.ts".into(),
            additions: Some(1),
            deletions: Some(1),
            diff_str: Some(big_diff_str.clone()),
            patch: None,
            patch_omitted: None,
            changes: None,
        },
    );
    f.append(legacy, None);
    let got_legacy = f.get("fc-legacy").await.unwrap().turn_item.unwrap();
    assert!(
        matches!(
            &got_legacy.body,
            TurnItemBody::FileChange {
                diff_str: Some(restored),
                patch: None,
                patch_omitted: None,
                ..
            } if restored == &big_diff_str
        ),
        "legacy diff_str blob regressed: {:?}",
        got_legacy.body
    );
}
