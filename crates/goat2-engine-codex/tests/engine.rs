//! The driver (goat2-engine-api implementation) against goat2-fake-codex replaying recordings
//! made through the driver itself, plus synthetic variants built from them.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::sync::Arc;
use std::time::Duration;

#[cfg(unix)]
use goat2_contracts::ProviderInstanceId;
use goat2_contracts::{
    ApprovalDecision, ContentStreamKind, EngineDriver, EngineItemLocator, InputId,
    ProviderFailureClass, RequestKind, RequestOutcome, RuntimeMode, ThreadId, TurnItemBody,
    TurnItemStatus,
};
#[cfg(unix)]
use goat2_engine_api::SessionSpec;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, RequestAnswer, SteerResult, SteerStatus,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::transport::TransportConfig;
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{
    DEFAULT_MODEL as MODEL, accepted, basic_settings as settings, basic_spec as spec,
    default_target, emit, emit_after, entries_until, err, expect, expect_wild,
    fake_options as options, is_finished, load, method_of, next_event as next, ok, recorded_thread,
    recorded_turn, rpc, rpc_err, settings_for, synthetic, text_input as input, thread_idle,
    turn_completed, until_event as until, write_temp,
};

fn test_home() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .expect("HOME or USERPROFILE is set")
}

struct HeldGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    allow: bool,
}

#[async_trait::async_trait]
impl goat2_engine_api::SendGate for HeldGate {
    async fn acquire(&self) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
        self.entered.notify_one();
        self.release.notified().await;
        if self.allow {
            Ok(goat2_engine_api::SendPermit::new(()))
        } else {
            Err(goat2_engine_api::SendRefused)
        }
    }
}

#[tokio::test]
async fn gated_turn_waits_for_permission_before_writing_or_refusing() {
    let recording = load("codex-0.167.0/basic.json");
    for allow in [false, true] {
        let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = Arc::clone(&frames);
        let mut h = start(&recording, RuntimeMode::ApprovalRequired, None, |o| {
            o.tap = Some(Arc::new(move |direction, frame| {
                if direction == goat2_engine_codex::transport::Direction::Outbound {
                    observed.lock().unwrap().push(frame.clone());
                }
            }));
        })
        .await;
        let gate = Arc::new(HeldGate {
            entered: Default::default(),
            release: Default::default(),
            allow,
        });
        let settings = settings(RuntimeMode::ApprovalRequired);
        {
            let turn = h.session.start_turn_gated(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings,
                Some(gate.clone()),
            );
            tokio::pin!(turn);
            tokio::select! {
                result = &mut turn => panic!("turn completed without acquiring gate: {result:?}"),
                _ = gate.entered.notified() => {}
            }
            assert!(
                !frames
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|f| f["method"] == "turn/start")
            );
            gate.release.notify_one();
            if allow {
                accepted(turn.await);
            } else {
                assert_eq!(turn.await, refused());
            }
        }
        if allow {
            until(&mut h, is_finished).await;
        } else {
            assert!(
                !frames
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|f| f["method"] == "turn/start")
            );
        }
        finish(h).await;
    }
}

async fn start(
    transcript: &Transcript,
    mode: RuntimeMode,
    resume: Option<&str>,
    tune: impl FnOnce(&mut CodexEngineOptions),
) -> EngineHandle {
    let mut o = options(transcript);
    tune(&mut o);
    CodexEngineFactory::new(o)
        .start(spec(mode, resume))
        .await
        .expect("start against the fake codex")
}

async fn start_ok(transcript: &Transcript) -> EngineHandle {
    start(transcript, RuntimeMode::ApprovalRequired, None, |_| {}).await
}

async fn start_syn(name: &str, entries: Vec<Entry>) -> EngineHandle {
    start_ok(&synthetic(name, entries)).await
}

async fn start_resume(name: &str, entries: Vec<Entry>, thread: &str) -> EngineHandle {
    start(
        &synthetic(name, entries),
        RuntimeMode::ApprovalRequired,
        Some(thread),
        |_| {},
    )
    .await
}

fn basic_prefix(until_method: &str) -> (Vec<Entry>, String, String) {
    let t = load("codex-0.167.0/basic.json");
    let entries = entries_until(&t, |e| method_of(e) == Some(until_method));
    (entries, recorded_thread(&t), recorded_turn(&t))
}

fn resume_prefix() -> (Vec<Entry>, String) {
    let t = load("codex-0.167.0/resume.json");
    let entries = entries_until(
        &t,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    (entries, recorded_thread(&t))
}

async fn start_basic(h: &EngineHandle) -> String {
    accepted(start_msg(h, "goat-input-1", "Reply with exactly: GOAT2-OK").await)
}

async fn start_msg(h: &EngineHandle, id: &str, text: &str) -> TurnStartResult {
    h.session
        .start_turn(input(id, text), &settings(RuntimeMode::ApprovalRequired))
        .await
}

fn req_answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

async fn next_request(
    h: &mut EngineHandle,
) -> (
    String,
    String,
    RequestKind,
    String,
    Option<Box<goat2_contracts::TurnItem>>,
) {
    let opened = until(h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened {
        turn_id,
        key,
        kind,
        summary,
        item,
        ..
    }) = opened.last().cloned()
    else {
        unreachable!()
    };
    (turn_id, key, kind, summary, item)
}

async fn answer_req(h: &EngineHandle, key: &str, outcome: RequestOutcome) {
    h.session
        .answer_request(key, req_answer(outcome))
        .await
        .unwrap();
}

fn wildcard_turn_start(entries: &mut [Entry]) {
    for e in entries {
        if let Entry::ExpectOutbound {
            frame, wildcards, ..
        } = e
            && frame["method"] == "turn/start"
        {
            wildcards.extend(
                [
                    "/params/approvalPolicy",
                    "/params/sandboxPolicy",
                    "/params/approvalsReviewer",
                ]
                .map(String::from),
            );
        }
    }
}

fn goal_obj(thread: &str, status: &str) -> Value {
    json!({
        "threadId": thread, "objective": "keep going", "status": status,
        "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1
    })
}

fn goal_get(id: u64, thread: &str, goal: Value) -> [Entry; 2] {
    rpc(
        id,
        "thread/goal/get",
        json!({"threadId": thread}),
        json!({"goal": goal}),
    )
}

fn goal_clear(id: u64, thread: &str) -> [Entry; 2] {
    rpc(
        id,
        "thread/goal/clear",
        json!({"threadId": thread}),
        json!({"cleared": true}),
    )
}

fn shifted_basic_turn(shift: u64, prompt: Option<Value>, include_reply: bool) -> Vec<Entry> {
    let recording = load("codex-0.167.0/basic.json");
    let mut basic = entries_until(&recording, |e| {
        if include_reply {
            matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4)))
        } else {
            method_of(e) == Some("turn/start")
        }
    });
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        if let Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } = entry {
            frame["id"] = json!(frame["id"].as_u64().unwrap() + shift);
            if frame["method"] == "turn/start"
                && let Some(ref p) = prompt
            {
                if p.is_array() {
                    frame["params"]["input"] = p.clone();
                } else {
                    frame["params"]["input"][0]["text"] = p.clone();
                }
            }
        }
    }
    basic
}

async fn interrupt_on_marker(h: &mut EngineHandle, id: &str, text: &str) -> TurnStartResult {
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = h;
    let (result, ()) = tokio::join!(session.start_turn(input(id, text), &approval), async {
        loop {
            if matches!(
                tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("marker in time"),
                Some(EngineEvent::ProviderUsage { .. })
            ) {
                break;
            }
        }
        session.interrupt("any").await.unwrap();
    });
    result
}

/// Shut down and check the fake saw exactly the expected frames (a mismatch would have ended
/// the process with the fake's message before shutdown).
async fn finish(mut handle: EngineHandle) {
    handle.session.shutdown().await;
    match next(&mut handle).await {
        EngineEvent::Exited { reason } => assert_eq!(reason, "shut down by GOAT"),
        other => panic!("expected Exited after shutdown, got {other:?}"),
    }
}

fn compact_prefix() -> (Vec<Entry>, String) {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.push(expect(
        json!({"id": 3, "method": "thread/compact/start", "params": {"threadId": thread}}),
    ));
    (entries, thread)
}

fn compact_started(thread: &str) -> Entry {
    emit(
        json!({"method":"turn/started","params":{"threadId":thread,"turn":{"id":"compact-turn","items":[],"status":"inProgress","error":null}}}),
    )
}

#[tokio::test]
async fn compact_uses_native_request_and_owns_the_reported_turn_in_either_order() {
    for started_first in [true, false] {
        let (mut entries, thread) = compact_prefix();
        if started_first {
            entries.push(compact_started(&thread));
        }
        entries.push(emit(json!({"id":3,"result":{}})));
        if !started_first {
            entries.push(compact_started(&thread));
        }
        entries.push(turn_completed(&thread, "compact-turn", "completed"));
        let mut h = start_syn("compact", entries).await;
        let turn = accepted(
            h.session
                .start_turn(
                    input("compact-input", "/COMPACT "),
                    &settings_for(RuntimeMode::ApprovalRequired, "compact-run"),
                )
                .await,
        );
        assert_eq!(turn, "compact-turn");
        let events = until(&mut h, is_finished).await;
        assert_eq!(
            turn_started_events(&events),
            [("compact-run".to_string(), turn)]
        );
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ));
        finish(h).await;
    }
}

#[tokio::test]
async fn compact_refusal_arguments_context_and_whitespace_handling() {
    // Refused by Codex: does not fall back to an ordinary turn.
    let (mut entries, _) = compact_prefix();
    entries.push(emit(
        json!({"id":3,"error":{"code":-32600,"message":"compaction refused"}}),
    ));
    let h = start_syn("compact-refused", entries).await;
    assert_eq!(
        start_msg(&h, "compact-input", "/compact").await,
        TurnStartResult::Declined {
            reason: "compaction refused".into()
        }
    );
    finish(h).await;

    // Extra arguments: refused locally without sending.
    let (entries, _, _) = basic_prefix("thread/started");
    let h = start_syn("compact-extra", entries).await;
    assert_eq!(
        start_msg(&h, "compact-input", "/compact keep details").await,
        TurnStartResult::Declined {
            reason: "Codex compaction does not support additional instructions.".into()
        }
    );
    finish(h).await;

    // Context-only or leading whitespace: sent as a normal turn.
    for (rendered, structured) in [
        ("/compact\n\n<context>selected tab</context>", true),
        ("  /compact", false),
    ] {
        let mut recording = load("codex-0.167.0/basic.json");
        for entry in &mut recording.entries {
            if let Entry::ExpectOutbound { frame, .. } = entry
                && frame["method"] == "turn/start"
            {
                frame["params"]["input"][0]["text"] = json!(rendered);
            }
        }
        let mut h = start_ok(&recording).await;
        let mut inputs = input("goat-input-1", rendered);
        if structured {
            inputs[0].kind =
                goat2_engine_api::classify_input(&EngineDriver::Codex, "/compact", true);
        }
        accepted(
            h.session
                .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
                .await,
        );
        until(&mut h, is_finished).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn compact_stop_interrupts_its_owned_native_turn() {
    let (mut entries, thread) = compact_prefix();
    entries.push(emit(json!({"id":3,"result":{}})));
    entries.push(compact_started(&thread));
    entries.extend(turn_interrupt(4, &thread, "compact-turn"));
    entries.push(turn_completed(&thread, "compact-turn", "interrupted"));
    let mut h = start_syn("compact-stop", entries).await;
    let turn = accepted(start_msg(&h, "compact-input", "/compact").await);
    assert!(matches!(
        h.session
            .steer(&turn, input("compact-steer", "/compact"))
            .await,
        SteerResult::Declined { .. }
    ));
    h.session.interrupt(&turn).await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn compact_stop_before_native_turn_id_interrupts_once_it_arrives() {
    let scratch = GateScratch::new("compact-stop-before-id");
    let (ready, release) = (scratch.path("ready"), scratch.path("release"));
    let (mut entries, thread) = compact_prefix();
    entries.push(emit(json!({"id":3,"result":{}})));
    entries.push(compact_started(&thread));
    entries.extend(turn_interrupt(4, &thread, "compact-turn"));
    entries.push(turn_completed(&thread, "compact-turn", "interrupted"));
    let mut h = start(
        &synthetic("compact-stop-before-id", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.stop_grace = Duration::from_secs(10);
            o.env_set.push((
                "GOAT2_FAKE_CODEX_READY_METHOD".into(),
                "thread/compact/start".into(),
            ));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_READY_PATH".into(),
                ready.clone().into_os_string(),
            ));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
                release.clone().into_os_string(),
            ));
        },
    )
    .await;
    let (result, stopped) = tokio::join!(start_msg(&h, "compact-input", "/compact"), async {
        wait_until("fake received compaction request", || ready.exists()).await;
        let res = h.session.interrupt("not-yet-known").await;
        std::fs::write(&release, b"release\n").unwrap();
        res
    });
    stopped.unwrap();
    assert_eq!(accepted(result), "compact-turn");
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    assert!(turn_started_events(&events).is_empty());
    finish(h).await;
}

// ---- recorded sessions ----

#[tokio::test]
async fn read_item_fetches_full_details_from_the_requested_turn() {
    let recorded = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recorded);
    let mut entries = entries_until(&recorded, |e| method_of(e) == Some("thread/started"));
    let wanted = [
        json!({"type": "commandExecution", "id": "cmd", "command": "first\nsecond", "status": "completed", "aggregatedOutput": "line one\nline two\n", "exitCode": 0}),
        json!({"type": "fileChange", "id": "file", "status": "completed", "changes": [
            {"path": "one.rs", "kind": {"type": "update"}, "diff": "--- a/one.rs\n+++ b/one.rs\n@@ -1 +1 @@\n-o\n+one"},
            {"path": "two.rs", "kind": {"type": "add"}, "diff": "two\n"}]}),
        json!({"type": "dynamicToolCall", "id": "tool", "tool": "example", "status": "completed", "arguments": {"query": "full"}, "contentItems": [{"type": "inputText", "text": "full output\nsecond line"}]}),
        json!({"type": "mcpToolCall", "id": "mcp", "server": "server", "tool": "call", "status": "completed", "arguments": {}, "result": {"content": [{"type": "text", "text": "result"}]}}),
        json!({"type": "mcpToolCall", "id": "call", "server": "goat", "tool": "goat_call", "status": "completed",
            "arguments": {"path": "html.render", "args": {"apiKey": "sk-live-0123456789abcdef", "note": "Authorization: Bearer abcdefghijklmnop0123456789", "title": "Report", "nested": {"ghp_0123456789abcdefABCDEF0123456789abcd": "present", "kept": 1}}},
            "result": {"content": [{"type": "text", "text": "password=hunter2-hunter2"}],
                "structuredContent": {"htmlRender": {"attachmentId": "att-1", "title": "Report Authorization: Bearer abcdefghijklmnop0123456789", "height": 400}}}}),
    ];
    // One thread/items/read per item (never the whole history), answered from the asked turn only.
    let mut id = 3;
    for item in &wanted {
        entries.push(expect(json!({"id": id, "method": "thread/items/read", "params": {"threadId": thread, "turnId": "wanted-turn", "itemIds": [item["id"]]}})));
        entries.push(emit(json!({"id": id, "result": {"data": [{"turnId": "wanted-turn", "item": item, "startedAtMs": 1, "completedAtMs": 2}]}})));
        id += 1;
    }
    for (turn, item) in [("missing", "cmd"), ("wanted-turn", "missing")] {
        entries.push(expect(json!({"id": id, "method": "thread/items/read", "params": {"threadId": thread, "turnId": turn, "itemIds": [item]}})));
        entries.push(emit(json!({"id": id, "result": {"data": []}})));
        id += 1;
    }
    let h = start(
        &synthetic("read-item", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let locator = |turn: &str, item: &str| EngineItemLocator {
        turn_id: turn.into(),
        item_id: item.into(),
    };
    let item = h
        .session
        .read_item(&locator("wanted-turn", "cmd"))
        .await
        .unwrap();
    assert!(
        matches!(item.body, TurnItemBody::CommandExecution { input, output: Some(output), output_omitted: None, .. } if input == "first\nsecond" && output == "line one\nline two\n")
    );
    let item = h
        .session
        .read_item(&locator("wanted-turn", "file"))
        .await
        .unwrap();
    assert!(
        matches!(item.body, TurnItemBody::FileChange { patch: Some(patch), patch_omitted: None, .. } if patch == "diff --git a/one.rs b/one.rs\n--- a/one.rs\n+++ b/one.rs\n@@ -1 +1 @@\n-o\n+one\ndiff --git a/two.rs b/two.rs\nnew file mode 100644\n--- /dev/null\n+++ b/two.rs\n@@ -0,0 +1,1 @@\n+two\n")
    );
    let item = h
        .session
        .read_item(&locator("wanted-turn", "tool"))
        .await
        .unwrap();
    assert!(
        matches!(item.body, TurnItemBody::DynamicTool { input, output: Some(output), output_omitted: None, .. } if input == json!({"query": "full"}) && output == json!([{"type": "inputText", "text": "full output\nsecond line"}]))
    );
    let item = h
        .session
        .read_item(&locator("wanted-turn", "mcp"))
        .await
        .unwrap();
    assert!(
        matches!(item.body, TurnItemBody::DynamicTool { output: Some(output), output_omitted: None, .. } if output == json!([{"type": "text", "text": "result"}]))
    );
    // A goat_call's full args come back for the expanded view, through the credential ruleset;
    // its output keeps the live stream's rule (lane E).
    let item = h
        .session
        .read_item(&locator("wanted-turn", "call"))
        .await
        .unwrap();
    let TurnItemBody::DynamicTool {
        input,
        output,
        output_meta,
        ..
    } = item.body
    else {
        panic!("not a tool call");
    };
    let replacement = goat2_secret_redaction::replacement();
    assert_eq!(input["path"], "html.render");
    assert_eq!(input["args"]["apiKey"], replacement);
    assert_eq!(input["args"]["title"], "Report");
    // A credential-shaped key is redacted too, its value kept (pen-cc-02).
    assert_eq!(input["args"]["nested"]["kept"], 1);
    assert_eq!(input["args"]["nested"][replacement], "present");
    let args = input.to_string();
    assert!(
        !args.contains("sk-live-0123456789abcdef")
            && !args.contains("abcdefghijklmnop0123456789")
            && !args.contains("ghp_0123456789abcdefABCDEF0123456789abcd"),
        "{args}"
    );
    // The output keeps the live stream's rule; the credential ruleset is for args and metadata.
    // (v1 mcpToolResultOutput: the structured content when it has no image, unchanged.)
    assert_eq!(
        output,
        Some(
            json!({"htmlRender": {"attachmentId": "att-1", "title": "Report Authorization: Bearer abcdefghijklmnop0123456789", "height": 400}})
        )
    );
    // The metadata reads as the logged item has it: the credential ruleset applied (round 2).
    let title = output_meta
        .and_then(|m| m.html_render)
        .map(|p| p.title)
        .unwrap();
    assert!(!title.contains("abcdefghijklmnop0123456789"), "{title}");
    assert!(title.starts_with("Report"), "{title}");
    assert!(
        h.session
            .read_item(&locator("missing", "cmd"))
            .await
            .is_err()
    );
    assert!(
        h.session
            .read_item(&locator("wanted-turn", "missing"))
            .await
            .is_err()
    );
    finish(h).await;
}

#[tokio::test]
async fn basic_turn_streams_text_and_completes() {
    let t = load("codex-0.167.0/basic.json");
    let mut h = start_ok(&t).await;
    assert_eq!(h.engine_ref.id, recorded_thread(&t));
    let turn = start_basic(&h).await;
    assert_eq!(turn, recorded_turn(&t));
    let events = until(&mut h, is_finished).await;
    let streamed: String = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "GOAT2-OK");
    let (text, locator) = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, locator, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    Some((text.clone(), locator.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .expect("assistant message item");
    assert_eq!(
        (text.as_str(), locator.unwrap().turn_id.as_str()),
        ("GOAT2-OK", turn.as_str())
    );
    assert!(!events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::UserMessage { .. }))));
    assert_eq!(
        events.last(),
        Some(&EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Done
        })
    );
    if cfg!(unix) {
        assert!(h.session.process_group_id().is_some_and(|pgid| pgid > 0));
        assert!(h.session.group_rss_bytes().is_some_and(|rss| rss > 0));
    }
    finish(h).await;
}

#[tokio::test]
async fn resume_reopens_the_recorded_thread_with_goat_mcp() {
    let t = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&t);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    assert_eq!(h.engine_ref.id, thread);
    accepted(start_msg(&h, "goat-input-1", "Reply with exactly: RESUMED").await);
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn interrupt_ends_the_turn_interrupted() {
    let t = load("codex-0.167.0/interrupt.json");
    let mut h = start(&t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(
                input(
                    "goat-input-1",
                    "Run the shell command `sleep 30` exactly once, then reply with exactly: DONE",
                ),
                &settings(RuntimeMode::AutoAcceptEdits),
            )
            .await,
    );
    h.session.interrupt(&turn).await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert_eq!(
        events.last(),
        Some(&EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Interrupted
        })
    );
    finish(h).await;
}

#[tokio::test]
async fn command_approval_round_trip() {
    let t = load("codex-0.167.0/approval.json");
    let (mut h, turn) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let (turn_id, key, kind, summary, item) = next_request(&mut h).await;
    assert_eq!((turn_id, kind), (turn, RequestKind::Approval));
    assert!(summary.contains("touch approved.txt"), "{summary}");
    let item = item.expect("waiting approval item");
    assert!(
        matches!(&item.body, TurnItemBody::ApprovalRequest { prompt: Some(p), .. } if p.contains("touch approved.txt"))
    );
    let TurnItemBody::ApprovalRequest {
        options: Some(options),
        ..
    } = &item.body
    else {
        panic!("expected options: {:?}", item.body);
    };
    assert!(
        options
            .iter()
            .all(|o| o.decision != ApprovalDecision::AcceptForSession),
        "{options:?}"
    );
    let refused = h
        .session
        .answer_request(&key, req_answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("acceptForSession is not allowed for this command approval"),
        "{refused}"
    );
    answer_req(&h, &key, RequestOutcome::Accept).await;
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert!(
        h.session
            .answer_request("codex:2:0", req_answer(RequestOutcome::Accept))
            .await
            .is_err()
    );
    finish(h).await;
}

fn approval_prefix() -> (Transcript, Vec<Entry>, String, String) {
    let t = load("codex-0.167.0/approval.json");
    let prefix = entries_until(&t, |e| {
        method_of(e) == Some("item/commandExecution/requestApproval")
    });
    let (thread, turn) = (recorded_thread(&t), recorded_turn(&t));
    (t, prefix, thread, turn)
}

fn session_approval_prefix() -> (Transcript, Vec<Entry>, String, String) {
    let (t, mut entries, thread, turn) = approval_prefix();
    let Some(Entry::EmitInbound { frame, .. }) = entries.last_mut() else {
        panic!("approval_prefix ends with the recorded request")
    };
    let offered = frame["params"]["availableDecisions"]
        .as_array_mut()
        .expect("availableDecisions");
    assert!(!offered.contains(&json!("acceptForSession")), "{offered:?}");
    offered.insert(1, json!("acceptForSession"));
    (t, entries, thread, turn)
}

async fn start_approval(t: &Transcript, mode: RuntimeMode) -> (EngineHandle, String) {
    let h = start(t, mode.clone(), None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Run exactly this shell command once: touch approved.txt  Then reply with exactly: DONE"),
                &settings(mode),
            )
            .await,
    );
    (h, turn)
}

#[tokio::test]
async fn decline_and_session_allowance() {
    let (_, mut entries, thread, turn) = session_approval_prefix();
    entries.extend([
        expect(json!({"id": 0, "result": {"decision": "acceptForSession"}})),
        emit(json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {"threadId": thread, "turnId": turn, "itemId": "exec-2", "startedAtMs": 1, "command": "ls"}})),
        expect(json!({"id": 1, "result": {"decision": "acceptForSession"}})),
        emit(json!({"id": 2, "method": "item/fileChange/requestApproval", "params": {"threadId": thread, "turnId": turn, "itemId": "patch-1", "startedAtMs": 1}})),
        expect(json!({"id": 2, "result": {"decision": "decline"}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let (mut h, _) = start_approval(
        &synthetic("allowance", entries),
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (_, key, _, _, _) = next_request(&mut h).await;
    answer_req(&h, &key, RequestOutcome::AcceptForSession).await;
    let (_, key, _, _, item) = next_request(&mut h).await;
    assert!(matches!(
        item.unwrap().body,
        TurnItemBody::ApprovalRequest {
            request_kind: goat2_contracts::ProviderRequestKind::FileChange,
            ..
        }
    ));
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn full_access_auto_accepts_only_without_network() {
    let (_, mut entries, thread, turn) = approval_prefix();
    wildcard_turn_start(&mut entries);
    entries.extend([
        expect(json!({"id": 0, "result": {"decision": "accept"}})),
        emit(json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {"threadId": thread, "turnId": turn, "itemId": "exec-net", "startedAtMs": 1, "command": "curl example.com", "networkApprovalContext": {}}})),
        expect(json!({"id": 1, "result": {"decision": "decline"}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let (mut h, _) =
        start_approval(&synthetic("full-access", entries), RuntimeMode::FullAccess).await;
    let (_, key, _, summary, _) = next_request(&mut h).await;
    assert!(
        summary.contains("curl"),
        "only the network request is shown: {summary}"
    );
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn full_access_answers_codex_mcp_tool_approval_questions_without_a_card() {
    let (_, mut entries, thread, turn) = approval_prefix();
    wildcard_turn_start(&mut entries);
    entries.extend([
        expect(json!({"id": 0, "result": {"decision": "accept"}})),
        emit(json!({"id": 1, "method": "item/tool/requestUserInput", "params": {"threadId": thread, "turnId": turn, "itemId": "mcp-call-1", "questions": [{"id": "mcp_tool_call_approval_call-1", "header": "Approve app tool call?", "question": "Allow the goat MCP server to run tool \"goat_call\"?", "isOther": false, "options": [{"label": "Allow", "description": "Run the tool and continue."}, {"label": "Cancel", "description": "Cancel this tool call."}]}]}})),
        expect(json!({"id": 1, "result": {"answers": {"mcp_tool_call_approval_call-1": {"answers": ["Allow"]}}}})),
        emit(json!({"id": 2, "method": "item/tool/requestUserInput", "params": {"threadId": thread, "turnId": turn, "itemId": "ask-1", "questions": [{"id": "q-deploy", "header": "Deploy?", "question": "Deploy now?", "isOther": false, "options": [{"label": "Allow", "description": "Deploy."}, {"label": "Cancel", "description": "Stop."}]}]}})),
        expect(json!({"id": 2, "result": {"answers": {}}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let (mut h, _) = start_approval(
        &synthetic("full-access-mcp-question", entries),
        RuntimeMode::FullAccess,
    )
    .await;
    let (_, key, _, summary, _) = next_request(&mut h).await;
    assert!(summary.contains("Deploy"), "{summary}");
    answer_req(&h, &key, RequestOutcome::Cancel).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn process_death_closes_open_requests() {
    let (_, mut entries, _, _) = approval_prefix();
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let (mut h, _) =
        start_approval(&synthetic("death", entries), RuntimeMode::ApprovalRequired).await;
    let (_, key, _, _, _) = next_request(&mut h).await;
    let rest = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert_eq!(rest[0], EngineEvent::RequestClosed { key: key.clone() });
    assert!(matches!(rest.last(), Some(EngineEvent::Exited { .. })));
    assert!(
        h.session
            .answer_request(&key, req_answer(RequestOutcome::Accept))
            .await
            .is_err()
    );
    assert!(matches!(
        start_msg(&h, "x", "y").await,
        TurnStartResult::Declined { .. }
    ));
}

#[tokio::test]
async fn a_start_whose_process_dies_before_turn_start_is_declined() {
    let (mut entries, _, _) = basic_prefix("config/read");
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let h = start_syn("death-while-configuring", entries).await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Declined { .. }
    ));
}

#[tokio::test]
async fn a_running_command_shows_first_and_its_completion_keeps_id_and_place() {
    let t = load("codex-0.167.0/approval.json");
    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let before = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let started: Vec<_> = before
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => Some(item.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 1, "{before:#?}");
    let running = &started[0];
    assert_eq!(
        (&running.status, &running.completed_at),
        (&TurnItemStatus::Running, &None)
    );
    assert!(
        matches!(&running.body, TurnItemBody::CommandExecution { input, output: None, output_omitted: None, .. } if input.contains("touch approved.txt"))
    );
    let Some(EngineEvent::RequestOpened { key, .. }) = before.last().cloned() else {
        unreachable!()
    };
    answer_req(&h, &key, RequestOutcome::Accept).await;
    let after = until(&mut h, is_finished).await;
    let completed: Vec<_> = after
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.clone()),
            _ => None,
        })
        .collect();
    let command = completed
        .iter()
        .find(|i| i.id == running.id)
        .expect("command completes with same id");
    assert_eq!(
        (command.ordinal, &command.status),
        (running.ordinal, &TurnItemStatus::Failed)
    );
    let answer = completed
        .iter()
        .find(|i| matches!(i.body, TurnItemBody::AssistantMessage { .. }))
        .expect("answer");
    assert!(answer.ordinal > running.ordinal);
    assert!(
        !after
            .iter()
            .any(|e| matches!(e, EngineEvent::ItemStarted { .. }))
    );
    finish(h).await;
}

#[tokio::test]
async fn a_sleep_is_a_tool_wait_and_never_an_item() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let sleep = json!({"type": "sleep", "id": "sleep-1", "durationMs": 840_000});
    entries.extend([
        item_event(
            "item/started",
            &thread,
            "someone-elses-turn",
            json!({"type": "sleep", "id": "sleep-other", "durationMs": 1000}),
        ),
        item_event("item/started", &thread, &turn, sleep.clone()),
        item_event("item/completed", &thread, &turn, sleep),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("sleep", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let waits: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ToolWait {
                turn_id,
                item_id,
                waiting,
            } => Some((turn_id.clone(), item_id.as_str().to_string(), *waiting)),
            _ => None,
        })
        .collect();
    assert_eq!(
        waits,
        vec![
            (turn.clone(), "sleep-1".to_string(), true),
            (turn.clone(), "sleep-1".to_string(), false)
        ]
    );
    assert!(!events.iter().any(|e| matches!(e, EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } if item.id.as_str().starts_with("sleep"))));
    finish(h).await;
}

#[tokio::test]
async fn a_trailing_empty_final_answer_after_the_answer_is_not_an_item() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let message = |id: &str, text: &str, phase: &str| {
        item_event(
            "item/completed",
            &thread,
            &turn,
            json!({"type": "agentMessage", "id": id, "text": text, "phase": phase}),
        )
    };
    entries.extend([
        message("msg-commentary", "", "commentary"),
        message("msg-answer", "CODEX_RECOVERY_OK", "final_answer"),
        message("msg-empty", "", "final_answer"),
        message("msg-blank", "  \n", "final_answer"),
        emit(json!({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": turn, "itemId": "msg-streamed", "delta": "draft"}})),
        message("msg-streamed", "", "final_answer"),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("trailing-empty-final", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let answers: Vec<(String, String)> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => {
                    Some((item.id.as_str().to_string(), text.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        vec![
            ("msg-commentary".into(), String::new()),
            ("msg-answer".into(), "CODEX_RECOVERY_OK".into()),
            ("msg-streamed".into(), String::new())
        ]
    );
    finish(h).await;
}

#[tokio::test]
async fn a_file_change_shows_only_when_done_and_other_turns_show_nothing() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let file = json!({"type": "fileChange", "id": "fc-1", "changes": [{"path": "a.txt", "kind": {"type": "add"}}], "status": "inProgress"});
    let mcp = json!({"type": "mcpToolCall", "id": "mcp-1", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "inProgress"});
    entries.extend([
        emit(json!({"method": "item/started", "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "item": file}})),
        emit(json!({"method": "item/started", "params": {"threadId": thread, "turnId": "someone-elses-turn", "startedAtMs": 1_795_953_000_000_i64, "item": {"type": "mcpToolCall", "id": "mcp-other", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "inProgress"}}})),
        emit(json!({"method": "item/started", "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "item": mcp.clone()}})),
        emit(json!({"method": "item/started", "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "item": mcp}})),
        emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_001_000_i64, "item": {"type": "mcpToolCall", "id": "mcp-1", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "completed"}}})),
        emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_002_000_i64, "item": {"type": "fileChange", "id": "fc-1", "changes": [{"path": "a.txt", "kind": {"type": "add"}}], "status": "completed"}}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("item-started", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let started: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { turn_id, item } => Some((turn_id.clone(), item.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 2);
    assert!(
        started
            .iter()
            .all(|(t, i)| *t == turn && i.id.as_str() == "mcp-1")
    );
    assert_eq!(started[0].1.ordinal, started[1].1.ordinal);
    assert!(matches!(
        &started[0].1.body,
        TurnItemBody::DynamicTool { tool_name: Some(n), .. } if n == "clock.curr_time"
    ));
    let done = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "mcp-1" => {
                Some(item.clone())
            }
            _ => None,
        })
        .unwrap();
    let file = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "fc-1" => {
                Some(item.clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (done.ordinal, &done.status),
        (started[0].1.ordinal, &TurnItemStatus::Completed)
    );
    assert!(
        file.ordinal < done.ordinal
            && file.started_at.as_deref() == Some("2026-11-29T11:50:00.000Z")
    );
    finish(h).await;
}

#[tokio::test]
async fn file_change_completed_emits_redacted_inline_patch_and_line_counts_mid_turn() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let cwd_trimmed = cwd.trim_end_matches('/');
    entries.extend([
        item_event("item/completed", &thread, &turn, json!({
            "type": "fileChange", "id": "fc-live", "status": "completed",
            "changes": [
                {"path": format!("{cwd_trimmed}/src/config.rs"), "kind": {"type": "update"}, "diff": "@@ -1,2 +1,2 @@\n-OLD=test-token-0123456789abcdef\n+NEW=sk-live-0123456789abcdef0123456789\n"},
                {"path": format!("{cwd_trimmed}/src/extra.rs"), "kind": {"type": "add"}, "diff": "pub fn ok() {}\n"}
            ]
        })),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("file-change-inline-diff", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let file = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "fc-live" => {
                Some(item.clone())
            }
            _ => None,
        })
        .unwrap();
    let TurnItemBody::FileChange {
        additions,
        deletions,
        patch: Some(patch),
        patch_omitted: None,
        ..
    } = file.body
    else {
        panic!("expected inline FileChange patch, got {:?}", file.body);
    };
    assert_eq!((additions, deletions), (Some(2), Some(1)));
    assert!(
        patch.contains("diff --git a/src/config.rs b/src/config.rs")
            && patch.contains("diff --git a/src/extra.rs b/src/extra.rs")
            && patch.contains("-OLD=[redacted]")
    );
    assert!(
        !patch.contains("test-token-0123456789abcdef")
            && !patch.contains("sk-live-0123456789abcdef0123456789")
    );
    finish(h).await;
}

#[tokio::test]
async fn a_running_command_streams_its_output_under_its_item_id() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let command = json!({"type": "commandExecution", "id": "exec-1", "command": "/bin/zsh -lc 'echo a; echo b'", "cwd": "/tmp", "status": "inProgress", "commandActions": []});
    let delta = |t: &str, text: &str| {
        emit(
            json!({"method": "item/commandExecution/outputDelta", "params": {"threadId": thread, "turnId": t, "itemId": "exec-1", "delta": text}}),
        )
    };
    let mut done = command.clone();
    done["status"] = json!("completed");
    done["exitCode"] = json!(0);
    entries.extend([
        item_event("item/started", &thread, &turn, command),
        delta(&turn, "a\n"),
        delta("someone-elses-turn", "not ours\n"),
        delta(&turn, "b\n"),
        delta(&turn, "GOAT=test-tok"),
        delta(&turn, "en-0123456789abcdef\nend te"),
        item_event("item/completed", &thread, &turn, done),
        delta(&turn, "late output after completion\n"),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("command-output", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let mut shown = String::new();
    for e in &events {
        if let EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text,
        } = e
        {
            assert_eq!(
                (turn_id, item_id.as_str(), *stream_kind),
                (&turn, "exec-1", ContentStreamKind::CommandOutput)
            );
            shown.push_str(text);
        }
    }
    assert_eq!(shown, "a\nb\nGOAT=[redacted]\nend te");
    let at = |pred: &dyn Fn(&EngineEvent) -> bool| events.iter().position(pred).unwrap();
    assert!(
        at(&|e| matches!(e, EngineEvent::ItemStarted { .. }))
            < at(&|e| matches!(e, EngineEvent::ContentDelta { .. }))
            && at(&|e| matches!(e, EngineEvent::ContentDelta { .. }))
                < at(
                    &|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "exec-1")
                )
    );
    finish(h).await;
}

#[tokio::test]
async fn account_rate_limits_reach_the_host_once_per_change() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let limits = json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {"limitId": "codex", "planType": "pro", "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300}, "secondary": {"usedPercent": 7, "windowDurationMins": 10080}}}});
    entries.extend([
        emit(limits.clone()),
        emit(limits),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("rate-limits", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let usage: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ProviderUsage { usage } => Some(usage.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        (
            usage.len(),
            usage[0].provider_instance_id.as_str(),
            &usage[0].account_id
        ),
        (1, "codex", &None)
    );
    assert_eq!(
        usage[0]
            .windows
            .iter()
            .map(|w| (w.id.as_str(), w.label.as_str(), w.used_percent))
            .collect::<Vec<_>>(),
        [("primary", "Session", 42.0), ("secondary", "Weekly", 7.0)]
    );
    finish(h).await;
}

#[tokio::test]
async fn declined_steer_is_reported() {
    let t = load("codex-0.167.0/steer.json");
    let (thread, turn) = (recorded_thread(&t), recorded_turn(&t));
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.extend([
        emit(json!({"id": steer_id, "error": {"code": -32600, "message": "turn is compacting"}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start(
        &synthetic("steer-declined", entries),
        RuntimeMode::AutoAcceptEdits,
        None,
        |_| {},
    )
    .await;
    let turn = accepted(
        h.session
            .start_turn(
                input(
                    "goat-input-1",
                    "Run the shell command `sleep 6` exactly once, then reply with exactly: DONE",
                ),
                &settings(RuntimeMode::AutoAcceptEdits),
            )
            .await,
    );
    assert_eq!(
        h.session
            .steer(
                &turn,
                input(
                    "goat-input-2",
                    "After that, reply with exactly: DONE STEERED"
                )
            )
            .await,
        SteerResult::Declined {
            reason: "turn is compacting".into()
        }
    );
    until(&mut h, is_finished).await;
    assert!(matches!(
        h.session
            .steer("someone-elses-turn", input("goat-input-3", "x"))
            .await,
        SteerResult::Declined { .. } | SteerResult::RefusedUnowned { .. }
    ));
    finish(h).await;
}

fn late_turn_json(status: &str) -> Value {
    json!({"id": "late-turn", "items": [], "status": status, "error": null})
}

fn late_turn_prefix() -> (Vec<Entry>, String) {
    let (mut entries, thread, _) = basic_prefix("turn/start");
    entries.extend(rpc(
        5,
        "config/read",
        json!({"cwd": null, "includeLayers": false}),
        json!({"config": {}, "origins": {}}),
    ));
    (entries, thread)
}

fn late_turn_opts(stop_grace: Duration) -> impl FnOnce(&mut CodexEngineOptions) {
    move |o| {
        realtime(o);
        o.stop_grace = stop_grace;
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    }
}

async fn assert_stop_grace_exit(h: &mut EngineHandle) {
    let reason = loop {
        match next(h).await {
            EngineEvent::Exited { reason } => break reason,
            EngineEvent::TurnFinished { .. } | EngineEvent::TurnStarted { .. } => {
                panic!("the late turn never belonged to a run")
            }
            _ => {}
        }
    };
    assert_eq!(
        reason,
        "the stop did not finish within the grace period; GOAT ended the Codex process"
    );
}

#[tokio::test]
async fn a_late_turn_that_ignores_its_interrupt_ends_the_process_after_the_stop_grace() {
    let (mut entries, thread) = late_turn_prefix();
    entries.push(emit_after(
        json!({"id": 4, "result": {"turn": late_turn_json("inProgress")}}),
        600,
    ));
    entries.extend(turn_interrupt(6, &thread, "late-turn"));
    entries.extend(foreign_started(&thread, "late-turn"));
    entries.push(emit(json!({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": "late-turn", "itemId": "old-msg", "delta": "still here"}})));
    let mut h = start(
        &synthetic("late-start-ignores-interrupt", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(400)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    assert_stop_grace_exit(&mut h).await;
}

#[tokio::test]
async fn a_late_turn_that_ends_after_its_interrupt_keeps_the_process() {
    let (mut entries, thread) = late_turn_prefix();
    entries.push(emit_after(
        json!({"id": 4, "result": {"turn": late_turn_json("inProgress")}}),
        600,
    ));
    entries.extend(turn_interrupt(6, &thread, "late-turn"));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late_turn_json("inProgress")}})));
    entries.push(turn_completed(&thread, "late-turn", "interrupted"));
    entries.push(marker(7));
    let mut h = start(
        &synthetic("late-start-ends", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(400)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    until_marker(&mut h).await;
    let quiet = tokio::time::timeout(Duration::from_millis(1200), async {
        loop {
            if let EngineEvent::Exited { reason } = next(&mut h).await {
                return reason;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "no stop-timer exit: {quiet:?}");
    finish(h).await;
}

#[tokio::test]
async fn a_late_answer_for_a_turn_that_already_ended_stops_nothing() {
    let (mut entries, thread) = late_turn_prefix();
    entries.push(emit_after(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late_turn_json("inProgress")}}), 600));
    entries.push(turn_completed(&thread, "late-turn", "completed"));
    entries.push(emit(
        json!({"id": 4, "result": {"turn": late_turn_json("completed")}}),
    ));
    entries.push(marker(7));
    let mut h = start(
        &synthetic("late-answer-after-end", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(300)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    until_marker(&mut h).await;
    let quiet = tokio::time::timeout(Duration::from_millis(900), async {
        loop {
            if let EngineEvent::Exited { reason } = next(&mut h).await {
                return reason;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "no stop-timer exit: {quiet:?}");
    finish(h).await;
}

#[tokio::test]
async fn a_late_turn_a_newer_start_does_not_adopt_is_stopped_after_that_start() {
    let (mut entries, thread) = late_turn_prefix();
    let template = basic_turn_start_template(&thread);
    let mut second = later_turn(&template, 6, &thread, "unused");
    second.truncate(3);
    entries.extend(second);
    entries.push(emit(
        json!({"id": 4, "result": {"turn": late_turn_json("inProgress")}}),
    ));
    entries.push(emit(
        json!({"id": 6, "error": {"code": -32600, "message": "not now"}}),
    ));
    entries.extend(turn_interrupt(7, &thread, "late-turn"));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late_turn_json("inProgress")}})));
    let mut h = start(
        &synthetic("late-answer-during-newer-start", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(400)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    assert!(matches!(
        h.session
            .start_turn(
                input("goat-input-2", "second"),
                &settings_for(RuntimeMode::ApprovalRequired, "run-2")
            )
            .await,
        TurnStartResult::Declined { .. }
    ));
    assert_stop_grace_exit(&mut h).await;
}

#[tokio::test]
async fn a_late_turn_codex_never_names_ends_the_process_when_the_thread_stays_active() {
    let (mut entries, thread) = late_turn_prefix();
    entries.push(emit_after(
        json!({"id": 4, "result": {"turn": late_turn_json("inProgress")}}),
        600,
    ));
    entries.extend(turn_interrupt(6, &thread, "late-turn"));
    entries.push(child_active(&thread));
    let mut h = start(
        &synthetic("late-start-active-unnamed", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(400)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    assert_stop_grace_exit(&mut h).await;
}

#[tokio::test]
async fn a_late_turn_that_starts_after_its_first_deadline_is_still_bounded() {
    let (mut entries, thread) = late_turn_prefix();
    entries.push(emit_after(
        json!({"id": 4, "result": {"turn": late_turn_json("inProgress")}}),
        600,
    ));
    entries.extend(turn_interrupt(6, &thread, "late-turn"));
    entries.push(marker(7));
    entries.push(emit_after(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late_turn_json("inProgress")}}), 900));
    entries.push(marker(8));
    let mut h = start(
        &synthetic("late-start-queued", entries),
        RuntimeMode::ApprovalRequired,
        None,
        late_turn_opts(Duration::from_millis(400)),
    )
    .await;
    assert!(matches!(
        start_msg(&h, "goat-input-1", "Reply with exactly: GOAT2-OK").await,
        TurnStartResult::Unknown { .. }
    ));
    let mut markers = 0;
    let reason = loop {
        match next(&mut h).await {
            EngineEvent::ProviderUsage { .. } => markers += 1,
            EngineEvent::Exited { reason } => break reason,
            _ => {}
        }
    };
    assert_eq!(
        (markers, reason.as_str()),
        (
            2,
            "the stop did not finish within the grace period; GOAT ended the Codex process"
        )
    );
}

#[tokio::test]
async fn idle_process_stops() {
    let t = load("codex-0.167.0/basic.json");
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.idle_timeout = Some(Duration::from_millis(300));
    })
    .await;
    start_basic(&h).await;
    until(&mut h, is_finished).await;
    assert!(matches!(next(&mut h).await, EngineEvent::Exited { reason } if reason == "idle"));
}

// ---- review round 1 regressions ----

/// SB-04: a terminals list the transcript expects for this thread, answered by `answer`.
fn terminals_list(id: u64, thread: &str, data: Value) -> [Entry; 2] {
    rpc(
        id,
        "thread/backgroundTerminals/list",
        json!({"threadId": thread}),
        json!({"data": data, "nextCursor": null}),
    )
}

fn turn_start_template(t: &Transcript) -> Value {
    t.entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap()
}

fn stdin_method_count(stdin_log: &std::path::Path, method: &str) -> usize {
    child_read(stdin_log)
        .into_iter()
        .filter(|(m, _)| m == method)
        .count()
}

#[tokio::test]
async fn a_background_terminal_keeps_the_process_until_codex_lists_none() {
    // SB-04 (v1 codexThreadStatuses.ts terminalsRunning): a dev server the turn left running on a
    // PTY dies with the app-server, so the driver stays busy (the host's idle reclaim keeps the
    // engine) and its own idle exit waits until Codex lists no terminal.
    let mut t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let dev = json!([{"command": "pnpm dev", "cwd": "/w", "itemId": "exec-1", "processId": "p-1"}]);
    t.entries.extend(terminals_list(90, &thread, dev));
    t.entries.extend(terminals_list(91, &thread, json!([])));
    let scratch = GateScratch::new("terminals");
    let stdin_log = scratch.path("stdin.jsonl");
    let recheck = Duration::from_millis(600);
    let idle = Duration::from_millis(300);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.idle_timeout = Some(idle);
        o.terminal_recheck = recheck;
        log_child_stdin(o, &stdin_log);
    })
    .await;
    start_basic(&h).await;
    until(&mut h, is_finished).await;
    let finished = std::time::Instant::now();
    // Busy from the quiet edge on: the list is out, then a terminal runs.
    busy_until_second_terminals_list(&h, &stdin_log).await;
    match tokio::time::timeout(Duration::from_secs(10), h.events.recv()).await {
        Ok(Some(EngineEvent::Exited { reason })) => assert_eq!(reason, "idle"),
        other => panic!("expected an idle exit, got {other:?}"),
    }
    assert!(
        finished.elapsed() >= recheck + idle,
        "the idle exit waited for the empty list: {:?}",
        finished.elapsed()
    );
    assert_eq!(
        stdin_method_count(&stdin_log, "thread/backgroundTerminals/list"),
        2,
        "asked once quiet, then once more after the recheck"
    );
}

#[tokio::test]
async fn a_resumed_busy_thread_that_ends_with_a_terminal_running_keeps_the_process() {
    // C-Gate P1: the resume answers busy and the foreign turn ends (leaving a dev server on a
    // PTY) before the driver's loop ever sees it busy.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": "foreign-turn",
        "item": {"type": "commandExecution", "id": "exec-1", "command": "pnpm dev", "status": "completed", "processId": "p-1"}}})));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    entries.push(thread_idle(&thread));
    let dev = json!([{"command": "pnpm dev", "cwd": "/w", "itemId": "exec-1", "processId": "p-1"}]);
    entries.extend(terminals_list(90, &thread, dev));
    entries.extend(terminals_list(91, &thread, json!([])));
    let scratch = GateScratch::new("resume-terminals");
    let stdin_log = scratch.path("stdin.jsonl");
    let h = start(
        &synthetic("busy-resume-terminal", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |o| {
            o.idle_timeout = Some(Duration::from_secs(60));
            o.terminal_recheck = Duration::from_millis(600);
            log_child_stdin(o, &stdin_log);
        },
    )
    .await;
    busy_until_second_terminals_list(&h, &stdin_log).await;
    assert_eq!(
        stdin_method_count(&stdin_log, "thread/backgroundTerminals/list"),
        2,
        "asked after the batch, then after the recheck"
    );
    finish(h).await;
}

/// SB-04: waits (bounded, 10 s) for the driver's busy flag to clear and checks it never cleared
/// before the fake read the second terminals list. The flag is read first: a false reading means
/// the driver already applied the empty answer, which the fake sends only after it logged the
/// list it answers. So the check holds however slowly the machine runs.
async fn busy_until_second_terminals_list(h: &EngineHandle, stdin_log: &std::path::Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let busy = h.session.has_pending_background_work();
        let lists = child_read(stdin_log)
            .into_iter()
            .filter(|(method, _)| method == "thread/backgroundTerminals/list")
            .count();
        if !busy {
            assert!(
                lists >= 2,
                "quiet before Codex listed no terminal ({lists} lists)"
            );
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "still busy 10 s after the empty list was due"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s deadline) of the busy flag, never a fixed wait
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn resume_onto_an_active_thread_lists_turns_and_adopts() {
    // v1 CodexTurnStartGuard.ts:58-73,113-116: a busy resume lists turns before steering.
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        foreign_running(50),
        expect(json!({"id": 51, "method": "turn/steer", "params": {
            "threadId": thread, "expectedTurnId": "foreign-turn", "clientUserMessageId": "goat-input-1",
            "input": [{"type": "text", "text": "Reply with exactly: RESUMED", "text_elements": []}]}})),
        steer_taken(51, "foreign-turn"),
    ]);
    let mut h = start_resume("resume-active", entries, &thread).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "Reply with exactly: RESUMED").await),
        "foreign-turn"
    );
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

/// A later turn/start in another runtime mode: the recorded frame with the mode-dependent
/// fields left open, answered with a fresh turn.
fn later_turn(template: &Value, rpc: u64, thread: &str, turn: &str) -> Vec<Entry> {
    // v1 reads the reasoning-summary setting before every start (CodexAdapterV2.ts:6597-6606).
    let read = Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": rpc + 1000, "method": "config/read", "params": {
            "cwd": template["params"]["cwd"], "includeLayers": false}}),
        wildcards: vec!["/params/cwd".into()],
    };
    let read_answer = emit(json!({"id": rpc + 1000, "result": {"config": {}}}));
    let mut frame = template.clone();
    frame["id"] = json!(rpc);
    let start = Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: [
            "/params/approvalPolicy",
            "/params/sandboxPolicy",
            "/params/approvalsReviewer",
            "/params/input",
            "/params/clientUserMessageId",
        ]
        .map(String::from)
        .to_vec(),
    };
    let info = json!({"id": turn, "items": [], "status": "inProgress", "error": null});
    vec![
        read,
        read_answer,
        start,
        emit(json!({"id": rpc, "result": {"turn": info.clone()}})),
        emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": info}})),
    ]
}

#[tokio::test]
async fn session_allowance_ends_on_a_mode_round_trip() {
    // v1 CodexAdapterV2.ts:1150-1158: any mode change ends session allowances.
    let (t, mut entries, thread, turn) = session_approval_prefix();
    let template = turn_start_template(&t);
    entries.extend([
        expect(json!({"id": 0, "result": {"decision": "acceptForSession"}})),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "turn-2", "completed"),
    ]);
    entries.extend(later_turn(&template, 61, &thread, "turn-3"));
    entries.extend([
        emit(json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": thread, "turnId": "turn-3", "itemId": "exec-3", "startedAtMs": 1, "command": "ls"}})),
        expect(json!({"id": 9, "result": {"decision": "decline"}})),
        turn_completed(&thread, "turn-3", "completed"),
    ]);
    let t = synthetic("allowance-mode-round-trip", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let (_, key, _, _, _) = next_request(&mut h).await;
    answer_req(&h, &key, RequestOutcome::AcceptForSession).await;
    until(&mut h, is_finished).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-2", "again"),
                &settings(RuntimeMode::AutoAcceptEdits),
            )
            .await,
    );
    until(&mut h, is_finished).await;
    accepted(start_msg(&h, "goat-input-3", "again").await);
    let (_, key, _, _, _) = next_request(&mut h).await;
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

/// resume.json up to the resume answer, with the answer reporting the thread busy. Codex
/// 0.167.0 sends an idle thread/status/changed before that answer (recorded order).
fn busy_resume_prefix() -> (Vec<Entry>, String) {
    let t = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(
        &t,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    if let Some(Entry::EmitInbound { frame, .. }) = entries.last_mut() {
        frame["result"]["thread"]["status"] = json!({"type": "active", "activeFlags": []});
    }
    (entries, thread)
}

fn turns_list(rpc: u64, thread: &str) -> Entry {
    expect(json!({"id": rpc, "method": "thread/turns/list", "params": {
        "threadId": thread, "limit": 10, "sortDirection": "desc", "itemsView": "summary"}}))
}

fn foreign_running(rpc: u64) -> Entry {
    emit(json!({"id": rpc, "result": {"data": [
        {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}]}}))
}

async fn refused_start(h: &EngineHandle, id: &str) {
    let result = h
        .session
        .start_turn(input(id, "hi"), &settings(RuntimeMode::ApprovalRequired))
        .await;
    assert!(
        matches!(result, TurnStartResult::RefusedUnowned { .. }),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_failed_turn_list_after_a_busy_resume_keeps_every_retry_guarded() {
    // v1 classify (CodexTurnStartGuard.ts:78-105): busy with no turn named fails closed.
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        err(50, -32603, "list failed"),
        turns_list(51, &thread),
        ok(51, json!({"data": "not a list"})),
        turns_list(52, &thread),
        ok(52, json!({})),
        turns_list(53, &thread),
        ok(53, json!({"data": [{"id": "foreign-turn", "items": []}]})),
        turns_list(54, &thread),
        foreign_running(54),
        adopting_steer(55, &thread, "foreign-turn", "goat-input-5"),
        steer_taken(55, "foreign-turn"),
    ]);
    let mut h = start_resume("busy-resume-list-failures", entries, &thread).await;
    for id in [
        "goat-input-1",
        "goat-input-2",
        "goat-input-3",
        "goat-input-4",
    ] {
        refused_start(&h, id).await;
    }
    adopted_start(&mut h, "goat-input-5").await;
    finish(h).await;
}

#[tokio::test]
async fn idle_stop_spares_a_resumed_turn_goat_does_not_own() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        foreign_running(50),
        adopting_steer(51, &thread, "foreign-turn", "goat-input-1"),
        steer_taken(51, "foreign-turn"),
    ]);
    let mut h = start(
        &synthetic("busy-resume-idle", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |o| {
            o.idle_timeout = Some(Duration::from_millis(200));
        },
    )
    .await;
    let quiet = tokio::time::timeout(Duration::from_millis(1500), h.events.recv()).await;
    assert!(quiet.is_err(), "no event (and no idle exit): {quiet:?}");
    adopted_start(&mut h, "goat-input-1").await;
    finish(h).await;
}

#[tokio::test]
async fn a_late_session_answer_across_a_mode_round_trip_records_nothing() {
    // v1 binds an answer to the approval set of its request (CodexAdapterV2.ts:1144-1170).
    let (t, mut entries, thread, turn) = session_approval_prefix();
    let template = turn_start_template(&t);
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "turn-2", "completed"),
    ]);
    entries.extend(later_turn(&template, 61, &thread, "turn-3"));
    entries.extend([
        expect(json!({"id": 0, "result": {"decision": "acceptForSession"}})),
        emit(json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": thread, "turnId": "turn-3", "itemId": "exec-3", "startedAtMs": 1, "command": "ls"}})),
        expect(json!({"id": 9, "result": {"decision": "decline"}})),
        turn_completed(&thread, "turn-3", "completed"),
    ]);
    let t = synthetic("late-answer-mode-round-trip", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let (_, old, _, _, _) = next_request(&mut h).await;
    until(&mut h, is_finished).await;
    for (id, mode) in [
        ("goat-input-2", RuntimeMode::AutoAcceptEdits),
        ("goat-input-3", RuntimeMode::ApprovalRequired),
    ] {
        accepted(
            h.session
                .start_turn(input(id, "again"), &settings(mode.clone()))
                .await,
        );
        if mode == RuntimeMode::AutoAcceptEdits {
            until(&mut h, is_finished).await;
        }
    }
    answer_req(&h, &old, RequestOutcome::AcceptForSession).await;
    let (_, key, _, _, _) = next_request(&mut h).await;
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

fn realtime(o: &mut CodexEngineOptions) {
    o.env_set
        .push(("GOAT2_FAKE_CODEX_REALTIME".into(), "1".into()));
}

#[tokio::test]
async fn a_stop_while_the_guard_checks_cancels_the_start_and_kills_nothing() {
    // Nothing was sent, so the stop only cancels the start; no stop timer may end the process
    // (a foreign turn may be running in it).
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(emit_after(
        json!({"id": 50, "result": {"data": [
            {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}]}}),
        800,
    ));
    entries.push(adopting_steer(51, &thread, "foreign-turn", "goat-input-2"));
    entries.push(steer_taken(51, "foreign-turn"));
    let t = synthetic("stop-while-guarding", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(300);
    })
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let (result, stopped) = tokio::join!(
        h.session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            h.session.interrupt("any").await
        }
    );
    stopped.unwrap();
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    let quiet = tokio::time::timeout(Duration::from_millis(1500), h.events.recv()).await;
    assert!(quiet.is_err(), "no stop-timer exit: {quiet:?}");
    // The listed foreign turn still guards the next start: it goes in as a steer.
    adopted_start(&mut h, "goat-input-2").await;
    finish(h).await;
}

#[tokio::test]
async fn a_stop_while_codex_declines_the_start_clears_the_stop_timer() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/start"));
    let rpc = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit_after(
        json!({"id": rpc, "error": {"code": -32600, "message": "not now"}}),
        300,
    ));
    let t = synthetic("stop-while-declined", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(600);
    })
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let (result, stopped) = tokio::join!(
        h.session.start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &approval
        ),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            h.session.interrupt("any").await
        }
    );
    stopped.unwrap();
    assert_eq!(
        result,
        TurnStartResult::Declined {
            reason: "not now".into()
        }
    );
    let quiet = tokio::time::timeout(Duration::from_millis(1200), h.events.recv()).await;
    assert!(quiet.is_err(), "no stop-timer exit: {quiet:?}");
    finish(h).await;
}

#[tokio::test]
async fn a_turn_list_overtaken_by_an_idle_status_is_ignored() {
    // v1 re-checks the thread after the list (CodexTurnStartGuard.ts:78-86).
    let t = load("codex-0.167.0/resume.json");
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        thread_idle(&thread),
        emit_after(
            json!({"id": 50, "result": {"data": [
                {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}]}}),
            50,
        ),
    ]);
    let from = t
        .entries
        .iter()
        .position(|e| method_of(e) == Some("config/read"))
        .unwrap();
    entries.extend(t.entries[from..].iter().cloned());
    let mut h = start_resume("stale-list", entries, &thread).await;
    accepted(start_msg(&h, "goat-input-1", "Reply with exactly: RESUMED").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

/// basic.json with its config/read answer and expected turn/start summary rewritten.
fn basic_with_config(answer: Value, summary: &str) -> Transcript {
    let mut t = load("codex-0.167.0/basic.json");
    let mut read_id = None;
    for e in &mut t.entries {
        match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "config/read" => {
                read_id = Some(frame["id"].clone());
            }
            Entry::EmitInbound { frame, .. }
                if read_id.is_some() && frame.get("id") == read_id.as_ref() =>
            {
                let id = frame["id"].clone();
                *frame = answer.clone();
                frame["id"] = id;
                read_id = None;
            }
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                frame["params"]["summary"] = json!(summary);
            }
            _ => {}
        }
    }
    t
}

#[tokio::test]
async fn each_start_uses_the_reasoning_summary_read_just_before_it() {
    // v1 reads model_reasoning_summary before every start (CodexAdapterV2.ts:6597-6606), falling
    // back to "auto" when config/read fails.
    for (answer, summary) in [
        (
            json!({"result": {"config": {"model_reasoning_summary": "detailed"}}}),
            "detailed",
        ),
        (
            json!({"error": {"code": -32603, "message": "config unavailable"}}),
            "auto",
        ),
    ] {
        let mut h = start_ok(&basic_with_config(answer, summary)).await;
        start_basic(&h).await;
        until(&mut h, is_finished).await;
        finish(h).await;
    }
}

/// The fake exits with status 3 after printing on stderr the frame it expected (here
/// thread/read, with `params`), when GOAT sends turn/start instead.
async fn exit_with_stderr(
    scenario: &str,
    params: Value,
    diagnostics: Option<goat2_engine_codex::engine::DiagnosticsSink>,
) -> String {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 9, "method": "thread/read", "params": params}),
    ));
    let t = synthetic(scenario, entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.diagnostics = diagnostics
    })
    .await;
    let _ = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    let events = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    let Some(EngineEvent::Exited { reason }) = events.last() else {
        unreachable!()
    };
    reason.clone()
}

/// A sink that keeps every diagnostic it is given.
fn collecting() -> (
    goat2_engine_codex::engine::DiagnosticsSink,
    Arc<std::sync::Mutex<Vec<goat2_engine_codex::engine::CodexDiagnostic>>>,
) {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = Arc::clone(&seen);
    (
        Arc::new(move |d| {
            keep.lock().unwrap().push(d);
            true
        }),
        seen,
    )
}

/// Owner decision: an unexpected exit has a fixed reason; Codex's stderr goes only to the
/// host's diagnostics log, which the reason names.
#[tokio::test]
async fn an_unexpected_exit_keeps_codex_stderr_out_of_the_reason() {
    let (sink, seen) = collecting();
    let reason = exit_with_stderr("exit-stderr", json!({}), Some(sink)).await;
    let diagnostics = seen.lock().unwrap().clone();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let d = &diagnostics[0];
    assert_eq!(
        reason,
        format!(
            "Codex exited unexpectedly (status 3); details: diag {}",
            d.id
        )
    );
    assert_eq!(d.what, "exit");
    assert_eq!(d.thread_id, "goat-thread-1");
    assert!(
        d.text.contains("goat2-fake-codex") && d.text.contains("mismatch at /method"),
        "{}",
        d.text
    );
    // Without a diagnostics log the stderr is dropped and nothing is named.
    let reason = exit_with_stderr("exit-stderr-nosink", json!({}), None).await;
    assert_eq!(reason, "Codex exited unexpectedly (status 3)");
    // Nor when the log could not keep it (final review P2: only a kept record is named).
    let refusing: goat2_engine_codex::engine::DiagnosticsSink = Arc::new(|_| false);
    let reason = exit_with_stderr("exit-stderr-unkept", json!({}), Some(refusing)).await;
    assert_eq!(reason, "Codex exited unexpectedly (status 3)");
}

/// API-key review r2 P1: a key Codex prints on stderr is in no reason, and is scrubbed from the
/// diagnostic too.
#[tokio::test]
async fn an_exit_reason_never_carries_a_key_from_stderr() {
    let key = "sk-test-StderrSecret0123456789";
    let (sink, seen) = collecting();
    let reason = exit_with_stderr(
        "exit-stderr-key",
        json!({"note": format!("Incorrect API key provided: {key}"), "azure": HEX_KEY}),
        Some(sink),
    )
    .await;
    assert!(reason.starts_with("Codex exited unexpectedly (status 3); details: diag "));
    let text = seen.lock().unwrap()[0].text.clone();
    assert!(text.contains("[REDACTED]"), "{text}");
    assert!(!text.contains(key) && !text.contains(HEX_KEY), "{text}");
}

#[tokio::test]
async fn a_foreign_turn_seen_while_the_setting_is_read_takes_the_start_as_a_steer() {
    // The guard admitted the start, but a turn GOAT does not own started before config/read
    // answered: the start is judged again and goes into that turn as a steer (v1
    // CodexTurnStartGuard.ts:113-116, 139-213); turn/start is never sent.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("config/read"));
    let read_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}}})));
    entries.push(emit(json!({"id": read_id, "result": {"config": {}}})));
    entries.push(adopting_steer(60, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(60, "foreign-turn"));
    let t = synthetic("foreign-during-config", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    adopted_start(&mut h, "goat-input-1").await;
    // Nothing more was sent: the fake had nothing left to expect.
    finish(h).await;
}

#[tokio::test]
async fn an_idle_status_sent_just_before_the_list_answer_wins() {
    // The idle notification and the list answer arrive back to back while the driver is still
    // working through a backlog, so both are pending when it gets to them and its event loop
    // may pick the list answer first (tokio::select! picks at random). The driver must apply
    // the notification first every time; eight rounds make a missed ordering show up.
    let recorded = load("codex-0.167.0/resume.json");
    let from = recorded
        .entries
        .iter()
        .position(|e| method_of(e) == Some("config/read"))
        .unwrap();
    for round in 0..8 {
        let (mut entries, thread) = busy_resume_prefix();
        entries.push(turns_list(50, &thread));
        for n in 0..3000 {
            // Unknown methods are logged and skipped; they only keep the event loop busy.
            entries.push(emit(
                json!({"method": "goat2/test/backlog", "params": {"n": n}}),
            ));
        }
        entries.push(thread_idle(&thread));
        entries.push(foreign_running(50));
        entries.extend(recorded.entries[from..].iter().cloned());
        let t = synthetic("stale-list-backlog", entries);
        let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
        let result = h
            .session
            .start_turn(
                input("goat-input-1", "Reply with exactly: RESUMED"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await;
        assert!(
            matches!(result, TurnStartResult::Accepted { .. }),
            "round {round}: {result:?}"
        );
        until(&mut h, is_finished).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn an_elicitation_without_a_turn_waits_for_the_start_answer() {
    // v1 awaits the registered turn (CodexAdapterV2.ts:5061-5066).
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let at = t
        .entries
        .iter()
        .position(|e| method_of(e) == Some("turn/start"))
        .unwrap();
    let mut entries: Vec<Entry> = t.entries[..=at].to_vec();
    entries.push(emit(
        json!({"id": 7, "method": "mcpServer/elicitation/request", "params": {
        "threadId": thread, "serverName": "goat", "mode": "form", "message": "Allow the GOAT tool?",
        "requestedSchema": {"type": "object", "properties": {}}}}),
    ));
    entries.extend(t.entries[at + 1..].iter().cloned());
    entries.push(expect(json!({"id": 7, "result": {"action": "decline"}})));
    let mut h = start_syn("turnless-elicitation", entries).await;
    let turn = start_basic(&h).await;
    let (turn_id, key, kind, _, _) = next_request(&mut h).await;
    assert_eq!((turn_id, kind), (turn, RequestKind::Approval));
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn url_and_form_mcp_elicitations_bridge_interactively_and_cancel_on_decline() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let at = t
        .entries
        .iter()
        .position(|e| method_of(e) == Some("turn/start"))
        .unwrap();
    let mut entries: Vec<Entry> = t.entries[..=at].to_vec();
    entries.extend([
        emit(
            json!({"id": 11, "method": "mcpServer/elicitation/request", "params": {
            "threadId": thread, "serverName": "github", "mode": "url",
            "elicitationId": "elicit-url-11", "message": "Authorize GitHub",
            "url": "https://github.com/login/oauth/authorize"}}),
        ),
        emit(
            json!({"id": 12, "method": "mcpServer/elicitation/request", "params": {
            "threadId": thread, "serverName": "deploy", "mode": "form",
            "message": "Choose target environment",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "env": {"type": "string", "enum": ["staging", "prod"]},
                    "dryRun": {"type": "boolean"}
                },
                "required": ["env"]
            }}}),
        ),
    ]);
    entries.extend(t.entries[at + 1..].iter().cloned());
    entries.extend([
        expect(json!({"id": 11, "result": {"action": "cancel"}})),
        expect(
            json!({"id": 12, "result": {"action": "accept", "content": {"env": "staging", "dryRun": true}}}),
        ),
    ]);
    let mut h = start_syn("elicitation-url-and-form", entries).await;
    start_basic(&h).await;
    let (mut opened_url, mut opened_form) = (None, None);
    while opened_url.is_none() || opened_form.is_none() {
        let (_, key, kind, _, _) = next_request(&mut h).await;
        if kind == RequestKind::Approval && opened_url.is_none() {
            opened_url = Some(key);
        } else if kind == RequestKind::Question && opened_form.is_none() {
            opened_form = Some(key);
        }
    }
    answer_req(&h, &opened_url.unwrap(), RequestOutcome::Decline).await;
    let answers = serde_json::Map::from_iter([
        ("env".into(), json!("staging")),
        ("dryRun".into(), json!("true")),
    ]);
    h.session
        .answer_request(
            &opened_form.unwrap(),
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some(answers),
            },
        )
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn host_launch_and_instructions_reach_codex() {
    let mut t = load("codex-0.167.0/basic.json");
    for e in &mut t.entries {
        if let Entry::ExpectOutbound { frame, .. } = e
            && frame["method"] == "turn/start"
        {
            frame["params"]["additionalContext"] = json!({
                "goat_instructions_01": {"kind": "application", "value": "GOAT rules\n\nBot brief"}
            });
        }
    }
    let entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let path = write_temp(&synthetic("host-launch", entries));
    let factory = CodexEngineFactory::new(CodexEngineOptions {
        program: "/nonexistent/codex".into(),
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    });
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    let mut target = default_target("codex");
    target.launch = Some(goat2_engine_api::LaunchSpec {
        binary: Some(env!("CARGO_BIN_EXE_goat2-fake-codex").into()),
        args: Vec::new(),
        env: [(
            "GOAT2_FAKE_CODEX_TRANSCRIPT".to_string(),
            path.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect(),
    });
    s.instance = Some(target);
    s.instructions = Some(goat2_engine_api::Instructions {
        append_system_prompt: Some("GOAT rules".into()),
        first_message_preamble: Some("Bot brief".into()),
    });
    let mut h = factory
        .start(s)
        .await
        .expect("started through the host launch");
    start_basic(&h).await;
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    assert_eq!(
        h.session
            .set_config(&settings(RuntimeMode::FullAccess))
            .await,
        Ok(())
    );
    assert_eq!(
        factory.capabilities(),
        goat2_engine_codex::capabilities::codex_capabilities()
    );
    finish(h).await;
}

fn image_attachment(id: &str) -> goat2_contracts::ChatAttachment {
    goat2_contracts::ChatAttachment {
        kind: goat2_contracts::ChatAttachmentType::Image,
        id: id.into(),
        name: "a.png".into(),
        mime_type: "image/png".into(),
        size_bytes: 3,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    }
}

async fn run_local_image_turn(rendered: &str, structured_compact: bool) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.png");
    std::fs::write(&file, b"foo").unwrap();
    let mut recording = load("codex-0.167.0/basic.json");
    for entry in &mut recording.entries {
        if let Entry::ExpectOutbound { frame, .. } = entry
            && frame["method"] == "turn/start"
        {
            frame["params"]["input"] = json!([
                {"type":"text", "text_elements":[], "text":format!("{rendered}\n\n[Attached image \"a.png\" is saved at: {}]", file.display())},
                {"type":"localImage", "path":file}
            ]);
        }
    }
    let resolved = file.clone();
    let mut h = start(&recording, RuntimeMode::ApprovalRequired, None, move |o| {
        o.attachment_resolver = Some(Arc::new(move |thread, attachment, want_bytes| {
            assert_eq!(thread, &ThreadId::new("goat-thread-1"));
            assert!(!want_bytes);
            (attachment.id == "att-1").then(|| {
                goat2_engine_codex::attachments::ResolvedAttachment {
                    path: resolved.clone(),
                    bytes: want_bytes.then(|| std::fs::read(&resolved).unwrap()),
                }
            })
        }));
    })
    .await;
    let mut inputs = input("goat-input-1", rendered);
    if structured_compact {
        inputs[0].kind = goat2_engine_api::classify_input(&EngineDriver::Codex, "/compact", true);
    }
    inputs[0].attachments.push(image_attachment("att-1"));
    accepted(
        h.session
            .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn structured_compact_and_normal_image_attachments_send_local_image() {
    run_local_image_turn("/compact\n\n<context>chosen tab</context>", true).await;
    run_local_image_turn("Reply with exactly: GOAT2-OK", false).await;
}

#[tokio::test]
async fn an_image_that_cannot_be_found_declines_before_sending() {
    // v1 CodexAdapterV2.ts:2639-2645: an unresolvable image is an error, never a silent drop.
    let t = load("codex-0.167.0/basic.json");
    let entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    let h = start_syn("attachment-missing", entries).await;
    let mut inputs = input("goat-input-1", "Look");
    inputs[0].attachments.push(image_attachment("att-1"));
    assert_eq!(
        h.session
            .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
            .await,
        TurnStartResult::Declined {
            reason: "Invalid attachment id 'att-1'".into()
        }
    );
    finish(h).await;
}

// ---- per-instance homes (v1 CodexHomeLayout) ----

#[cfg(unix)]
fn instance_target(
    home: &std::path::Path,
    shared: &std::path::Path,
) -> goat2_engine_api::ProviderTarget {
    goat2_engine_api::ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(home.to_path_buf()),
        shared_home: Some(shared.to_path_buf()),
        server_url: None,
        server_password: None,
    }
}

#[cfg(unix)]
fn instance_root(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("goat2-engine-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("shared")).unwrap();
    std::fs::create_dir_all(dir.join("instance")).unwrap();
    std::fs::write(dir.join("shared/config.toml"), "").unwrap();
    dir.canonicalize().unwrap()
}

/// A session for a second instance starts Codex in that instance's overlay home.
#[cfg(unix)]
#[tokio::test]
async fn a_session_for_an_instance_starts_in_its_own_home() {
    let root = instance_root("start");
    let record = root.join("record");
    let wrapper = root.join("codex");
    test_script::write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" > '{}'\nexec '{}' \"$@\"\n",
            record.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let t = load("codex-0.167.0/basic.json");
    let mut o = options(&t);
    o.program = wrapper;
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(
        &root.join("instance"),
        &root.join("shared"),
    ));
    let h = CodexEngineFactory::new(o).start(s).await.expect("start");
    assert_eq!(h.engine_ref.id, recorded_thread(&t));
    assert_eq!(
        std::fs::read_to_string(&record).unwrap().trim_end(),
        root.join("instance").display().to_string()
    );
    assert_eq!(
        std::fs::read_link(root.join("instance/config.toml")).unwrap(),
        root.join("shared/config.toml")
    );
    h.session.shutdown().await;
    std::fs::remove_dir_all(&root).unwrap();
}

/// SB-10 zero-orphan teardown: a process the provider started (an MCP server, a tool helper) ends
/// with the session, whether GOAT shuts the session down or drops it (a host or turn teardown).
#[cfg(unix)]
async fn grandchild_outlives_teardown(
    name: &str,
    teardown: impl AsyncFnOnce(EngineHandle),
) -> bool {
    fn alive(pid: i32) -> bool {
        // A killed grandchild is reparented and may wait as a zombie for a reaper: not running.
        #[cfg(target_os = "linux")]
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(state) = stat
                .rsplit(')')
                .next()
                .and_then(|rest| rest.split_whitespace().next())
        {
            return state != "Z" && state != "X";
        }
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }
    let root = instance_root(name);
    let pid_file = root.join("grandchild.pid");
    let wrapper = root.join("codex");
    test_script::write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nsleep 300 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nexec '{}' \"$@\"\n",
            pid_file.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let t = load("codex-0.167.0/basic.json");
    let mut o = options(&t);
    o.program = wrapper;
    let h = CodexEngineFactory::new(o)
        .start(spec(RuntimeMode::ApprovalRequired, None))
        .await
        .expect("start");
    // The child proves it started its grandchild before the teardown is judged (bounded, 10 s).
    let started = std::time::Instant::now();
    let grandchild: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            break pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no grandchild pid"
        );
        // discipline-allow: test-fixed-sleep poll tick of a bounded (10 s) wait for the child's pid file
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(alive(grandchild), "the grandchild runs before the teardown");
    teardown(h).await;
    let gone_by = std::time::Instant::now() + Duration::from_secs(10);
    while alive(grandchild) && std::time::Instant::now() < gone_by {
        // discipline-allow: test-fixed-sleep poll tick of a bounded (10 s) wait for the grandchild to end
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let survived = alive(grandchild);
    if survived {
        // SAFETY: ends the test's own leftover sleep so a failure leaves nothing running.
        unsafe { libc::kill(grandchild, libc::SIGKILL) };
    }
    std::fs::remove_dir_all(&root).unwrap();
    survived
}

#[cfg(unix)]
#[tokio::test]
async fn a_shut_down_session_leaves_no_provider_grandchild_running() {
    let survived = grandchild_outlives_teardown("orphan-shutdown", async |h: EngineHandle| {
        h.session.shutdown().await;
    })
    .await;
    assert!(
        !survived,
        "a provider grandchild outlived the session shutdown"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_dropped_session_leaves_no_provider_grandchild_running() {
    let survived = grandchild_outlives_teardown("orphan-drop", async |h: EngineHandle| {
        drop(h);
    })
    .await;
    assert!(
        !survived,
        "a provider grandchild outlived the dropped session"
    );
}

/// v1: a home that cannot be laid out stops the start; the error names no path.
#[cfg(unix)]
#[tokio::test]
async fn a_session_whose_home_cannot_be_laid_out_does_not_start() {
    let root = instance_root("conflict");
    std::fs::write(root.join("instance/config.toml"), "mine").unwrap();
    let t = load("codex-0.167.0/basic.json");
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(
        &root.join("instance"),
        &root.join("shared"),
    ));
    let error = match CodexEngineFactory::new(options(&t)).start(s).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("started with a conflicting home"),
    };
    assert!(
        error.contains("Failed to materialize the Codex shadow home"),
        "{error}"
    );
    assert!(!error.contains(root.to_str().unwrap()), "{error}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r1 and the owner's stderr decision: a failed start has a fixed reason; Codex's stderr
/// (naming the private home) goes only to the diagnostics log, with the home redacted.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_instance_start_keeps_stderr_out_and_redacts_its_home() {
    let root = instance_root("stderr");
    let wrapper = root.join("codex");
    test_script::write_script(
        &wrapper,
        "#!/bin/sh\necho \"cannot open $CODEX_HOME/auth.json\" >&2\nexit 1\n",
    );
    let t = load("codex-0.167.0/basic.json");
    let mut o = options(&t);
    o.program = wrapper;
    let (sink, seen) = collecting();
    o.diagnostics = Some(sink);
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(
        &root.join("instance"),
        &root.join("shared"),
    ));
    let error = match CodexEngineFactory::new(o).start(s).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("started"),
    };
    let diagnostics = seen.lock().unwrap().clone();
    assert_eq!(diagnostics.len(), 1, "{error}");
    let d = &diagnostics[0];
    assert!(
        error.contains("Codex could not start (status 1): "),
        "{error}"
    );
    assert!(
        error.ends_with(&format!("; details: diag {}", d.id)),
        "{error}"
    );
    assert!(
        !error.contains("auth.json"),
        "no stderr in the reason: {error}"
    );
    assert_eq!(d.what, "start");
    assert!(d.text.contains("<instance home>/auth.json"), "{}", d.text);
    assert!(
        !d.text.contains(root.join("instance").to_str().unwrap()),
        "{}",
        d.text
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r2: every event reaching the host has the private home replaced: the approval's
/// summary and waiting item, the completed command item and the rest, as Codex names it.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_session_redacts_its_home_from_every_event() {
    let root = instance_root("events");
    let instance = root.join("instance");
    let named = format!("touch {}/approved.txt", instance.display());
    // The recorded approval session, with Codex naming the private home in what it sends.
    let mut t = load("codex-0.167.0/approval.json");
    for entry in &mut t.entries {
        if let Entry::EmitInbound { frame, .. } = entry {
            let text = serde_json::to_string(frame).unwrap();
            *frame = serde_json::from_str(&text.replace("touch approved.txt", &named)).unwrap();
        }
    }
    let mut s = spec(RuntimeMode::ApprovalRequired, None);
    s.instance = Some(instance_target(&instance, &root.join("shared")));
    let mut h = CodexEngineFactory::new(options(&t))
        .start(s)
        .await
        .expect("start");
    let _turn = accepted(
        h.session
            .start_turn(
                input(
                    "goat-input-1",
                    "Run exactly this shell command once: touch approved.txt  Then reply with exactly: DONE",
                ),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let mut events = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened {
        key, summary, item, ..
    }) = events.last().cloned()
    else {
        unreachable!()
    };
    assert!(
        summary.contains("<instance home>/approved.txt"),
        "{summary}"
    );
    assert!(
        format!("{item:?}").contains("<instance home>/approved.txt"),
        "{item:?}"
    );
    answer_req(&h, &key, RequestOutcome::Accept).await;
    events.extend(until(&mut h, is_finished).await);
    let shown = format!("{events:?}");
    assert!(!shown.contains(instance.to_str().unwrap()), "{shown}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. }
            if format!("{item:?}").contains("<instance home>/approved.txt"))),
        "{shown}"
    );
    h.session.shutdown().await;
    std::fs::remove_dir_all(&root).unwrap();
}

/// API-key review r2 P1: Codex text that quotes a key never leaves in a failed-turn reason, even
/// without an unauthorized code (codexErrorInfo absent or null).
#[tokio::test]
async fn a_failed_turn_reason_never_carries_a_quoted_key() {
    let key = "sk-proj-EchoedSecret0123456789";
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..12].to_vec();
    let Entry::EmitInbound {
        frame: mut done, ..
    } = t.entries[22].clone()
    else {
        panic!("entry 22 is turn/completed")
    };
    done["params"]["turn"]["status"] = json!("failed");
    done["params"]["turn"]["error"] = json!({
        "message": format!("stream error: Incorrect API key provided: {key}; api-key {HEX_KEY}"),
        "codexErrorInfo": null});
    entries.push(emit(done));
    let mut h = start_syn("failed-quotes-key", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let Some(EngineEvent::TurnFinished {
        outcome: TurnOutcome::Failed { reason },
        ..
    }) = events.last()
    else {
        panic!("{events:#?}")
    };
    assert_eq!(
        reason,
        "stream error: Incorrect API key provided: [REDACTED]; api-key [REDACTED]"
    );
    assert!(!format!("{events:?}").contains(key) && !format!("{events:?}").contains(HEX_KEY));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. }))
    );
    finish(h).await;
}

/// A bare Azure-style key (32 hex characters), which has no `sk-` prefix (API-key review r3).
const HEX_KEY: &str = "0123456789abcdef0123456789abcdef";

/// API-key review r3 P1: a key in Codex's RPC error text never leaves in a steer reason.
#[tokio::test]
async fn a_declined_steer_reason_never_carries_a_key() {
    let t = load("codex-0.167.0/steer.json");
    let (thread, turn) = (recorded_thread(&t), recorded_turn(&t));
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].as_u64().unwrap(),
        _ => unreachable!(),
    };
    entries.extend([
        err(
            steer_id,
            -32600,
            &format!("upstream refused api-key {HEX_KEY}"),
        ),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start(
        &synthetic("steer-declined-key", entries),
        RuntimeMode::AutoAcceptEdits,
        None,
        |_| {},
    )
    .await;
    let turn = accepted(
        h.session
            .start_turn(
                input(
                    "goat-input-1",
                    "Run the shell command `sleep 6` exactly once, then reply with exactly: DONE",
                ),
                &settings(RuntimeMode::AutoAcceptEdits),
            )
            .await,
    );
    assert_eq!(
        h.session
            .steer(
                &turn,
                input(
                    "goat-input-2",
                    "After that, reply with exactly: DONE STEERED",
                ),
            )
            .await,
        SteerResult::Declined {
            reason: "upstream refused api-key [REDACTED]".into()
        }
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

// ---- TurnStarted (engine API: once per GOAT-started turn, before its content) ----

fn turn_started_events(events: &[EngineEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TurnStarted { run_id, turn } => {
                assert_eq!(turn.driver, goat2_contracts::EngineDriver::Codex);
                Some((run_id.to_string(), turn.id.clone()))
            }
            _ => None,
        })
        .collect()
}

fn first_content(events: &[EngineEvent]) -> usize {
    events
        .iter()
        .position(|e| {
            matches!(
                e,
                EngineEvent::TextDelta { .. }
                    | EngineEvent::ContentDelta { .. }
                    | EngineEvent::ItemCompleted { .. }
                    | EngineEvent::RequestOpened { .. }
            )
        })
        .expect("the turn has content")
}

fn turn_started_index(events: &[EngineEvent]) -> usize {
    events
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnStarted { .. }))
        .expect("a TurnStarted")
}

/// The recorded turn: Codex answers turn/start inProgress, then sends turn/started; the driver
/// sends one TurnStarted with the host's run id, before the turn's first content.
#[tokio::test]
async fn turn_started_comes_once_with_the_run_before_any_content() {
    let t = load("codex-0.167.0/basic.json");
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    assert!(h.session.reports_turn_started());
    let turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings_for(RuntimeMode::ApprovalRequired, "run-7"),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    assert_eq!(turn_started_events(&events), [("run-7".to_string(), turn)]);
    assert!(
        turn_started_index(&events) < first_content(&events),
        "{events:#?}"
    );
    finish(h).await;
}

/// turn/started (and the turn's content) arriving before Codex answers turn/start, with an
/// answer that does not say inProgress: the driver cannot know the turn is GOAT's until the
/// answer, so TurnStarted comes when the answer arrives, still once and before the content.
#[tokio::test]
async fn turn_started_before_the_start_answer_waits_for_the_answer() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries.clone();
    // 9: the turn/start answer; 10: thread active; 11: turn/started. Answer after them, not
    // inProgress.
    let Entry::EmitInbound {
        frame: mut answer, ..
    } = entries.remove(9)
    else {
        panic!("entry 9 is the turn/start answer")
    };
    answer["result"]["turn"]["status"] = json!("queued");
    entries.insert(12, emit(answer));
    let t = synthetic("started-before-answer", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    assert_eq!(turn_started_events(&events), [("run-1".to_string(), turn)]);
    assert!(
        turn_started_index(&events) < first_content(&events),
        "{events:#?}"
    );
    finish(h).await;
}

/// Stop then start, through the start guard (lane E's race): run-1's turn/start times out
/// (Unknown) and its late turn is interrupted, but it keeps running and sends content. Run-2's
/// start then waits in the guard for that stopped turn (interrupting it again) and is sent only
/// once it has ended. The stopped turn never gets a TurnStarted (run-1's answer was Unknown);
/// run-2's names its own turn and comes after the old turn ended, so nothing the old turn did
/// can count for run-2. v1 resolves only the started turn's own context (CodexAdapterV2.ts:4012-4030).
#[tokio::test]
async fn stop_then_start_names_each_run_only_for_its_own_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = match &t.entries[8] {
        Entry::ExpectOutbound { frame, .. } => frame.clone(),
        _ => panic!("entry 8 is turn/start"),
    };
    let late =
        |status: &str| json!({"id": "late-turn", "items": [], "status": status, "error": null});
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/start"));
    entries.push(expect(
        json!({"id": 5, "method": "config/read", "params": {"cwd": null, "includeLayers": false}}),
    ));
    entries.push(emit(
        json!({"id": 5, "result": {"config": {}, "origins": {}}}),
    ));
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"id": 4, "result": {"turn": late("inProgress")}}),
        after_ms: Some(600),
    });
    entries.push(expect(json!({"id": 6, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": "late-turn"}})));
    entries.push(emit(json!({"id": 6, "result": {}})));
    // The stopped turn keeps running and sends content.
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}})));
    entries.push(emit(json!({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": "late-turn", "itemId": "old-msg", "delta": "still here"}})));
    // Run-2's guard stops it again, then waits for it to end.
    entries.push(expect(json!({"id": 7, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": "late-turn"}})));
    entries.push(emit(json!({"id": 7, "result": {}})));
    entries.push(thread_idle(&thread));
    entries.push(emit(json!({"method": "turn/completed", "params": {"threadId": thread, "turn": late("interrupted")}})));
    entries.extend(later_turn(&template, 8, &thread, "turn-b"));
    let t = synthetic("stop-then-start", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let first = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings_for(RuntimeMode::ApprovalRequired, "run-1"),
        )
        .await;
    assert!(
        matches!(first, TurnStartResult::Unknown { .. }),
        "{first:?}"
    );
    // Let the late turn start running before the next start.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let second = h
        .session
        .start_turn(
            input("goat-input-2", "second"),
            &settings_for(RuntimeMode::ApprovalRequired, "run-2"),
        )
        .await;
    assert_eq!(accepted(second), "turn-b");
    let events = until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    assert_eq!(
        turn_started_events(&events),
        [("run-2".to_string(), "turn-b".to_string())],
        "{events:#?}"
    );
    finish(h).await;
}

/// Review r1 P1: GOAT stops a start while turn/start is unanswered. The turn is stopping from
/// the moment Codex names it, so no TurnStarted comes: neither when the answer says inProgress
/// (answer first), nor when turn/started arrives first and is held until the answer.
async fn stopped_pending_start(name: &str, started_first: bool) {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let info = |status: &str| json!({"id": turn, "items": [], "status": status, "error": null});
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/start"));
    let started = json!({"method": "turn/started", "params": {"threadId": thread, "turn": info("inProgress")}});
    if started_first {
        entries.push(emit_after(started.clone(), 300));
        entries.push(emit_after(
            json!({"id": 4, "result": {"turn": info("queued")}}),
            300,
        ));
    } else {
        entries.push(emit_after(
            json!({"id": 4, "result": {"turn": info("inProgress")}}),
            500,
        ));
    }
    entries.push(expect(json!({"id": 5, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": turn}})));
    entries.push(emit(json!({"id": 5, "result": {}})));
    if !started_first {
        entries.push(emit(started));
    }
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    let t = synthetic(name, entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, realtime).await;
    let go = settings(RuntimeMode::ApprovalRequired);
    let (result, stopped) = tokio::join!(
        h.session
            .start_turn(input("goat-input-1", "Reply with exactly: GOAT2-OK"), &go),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            h.session.interrupt("any").await
        }
    );
    stopped.unwrap();
    assert_eq!(accepted(result), turn);
    let events = until(&mut h, is_finished).await;
    assert!(turn_started_events(&events).is_empty(), "{events:#?}");
    assert_eq!(
        events.last(),
        Some(&EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Interrupted
        })
    );
    finish(h).await;
}

#[tokio::test]
async fn a_start_stopped_before_its_answer_is_never_announced() {
    stopped_pending_start("stopped-pending-answer-first", false).await;
    stopped_pending_start("stopped-pending-started-first", true).await;
}

/// Review r1 P1: a request the driver answers itself (full-access command approval) for a turn
/// whose start answer did not say inProgress, with no turn/started yet, still comes after the
/// turn's TurnStarted.
#[tokio::test]
async fn a_request_answered_by_the_driver_is_preceded_by_turn_started() {
    let t = load("codex-0.167.0/approval.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries: Vec<Entry> = Vec::new();
    for (i, e) in t.entries.iter().enumerate() {
        match i {
            // The answer does not say inProgress; no turn/started or item before the request.
            9 => {
                let Entry::EmitInbound { frame, .. } = e else {
                    panic!("entry 9 is the turn/start answer")
                };
                let mut frame = frame.clone();
                frame["result"]["turn"]["status"] = json!("queued");
                entries.push(emit(frame));
            }
            11 | 12 | 13 | 15 => {}
            17.. => break,
            _ => entries.push(e.clone()),
        }
    }
    for e in &mut entries {
        if let Entry::ExpectOutbound {
            frame, wildcards, ..
        } = e
            && frame["method"] == "turn/start"
        {
            wildcards.extend(
                [
                    "/params/approvalPolicy",
                    "/params/sandboxPolicy",
                    "/params/approvalsReviewer",
                ]
                .map(String::from),
            );
        }
    }
    entries.push(expect(json!({"id": 0, "result": {"decision": "accept"}})));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("auto-approved-announced", entries);
    let (mut h, started) = start_approval(&t, RuntimeMode::FullAccess).await;
    assert_eq!(started, turn);
    let events = until(&mut h, is_finished).await;
    assert_eq!(
        turn_started_events(&events),
        [("run-1".to_string(), turn)],
        "{events:#?}"
    );
    finish(h).await;
}

/// A goat_call's kept target and the compact output metadata reach the log only after the live
/// output rule: the session's GOAT MCP token never shows in either; a target it touched is dropped
/// (pen-cc-03 review of 11fdd7c).
#[tokio::test]
async fn a_tool_calls_kept_target_and_metadata_never_show_the_session_token() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let token = "test-token-0123456789abcdef";
    let page = json!({"attachmentId": "att-1", "title": format!("Report {token}"), "height": 400});
    let call = |id: &str, path: String| {
        json!({"type": "mcpToolCall", "id": id, "server": "goat", "tool": "goat_call", "status": "completed",
            "arguments": {"path": path, "args": {"html": "x"}},
            "result": {"content": [], "structuredContent": {"status": "ok", "value": {"htmlRender": page, "threadId": "thr-1"}}}})
    };
    for item in [
        call("a", format!("html.render{token}")),
        call("b", "html.render".into()),
    ] {
        entries.push(item_event("item/completed", &thread, &turn, item));
    }
    entries.push(turn_completed(&thread, &turn, "completed"));
    let mut h = start_syn("tool-call-token", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let items: Vec<Value> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(serde_json::to_value(item).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(items.len(), 2, "{events:#?}");
    for item in &items {
        assert!(!item.to_string().contains(token), "{item}");
        assert_eq!(
            item["outputMeta"]["htmlRender"]["title"],
            "Report [redacted]"
        );
        assert_eq!(item["outputMeta"]["threadId"], "thr-1");
    }
    assert_eq!(items[0]["input"], Value::Null);
    assert_eq!(items[1]["input"], json!({"path": "html.render"}));
    finish(h).await;
}

/// The session reads the account's limits once as it opens, so the composer ring has a value
/// before the first turn (lane E2's usage freshness).
#[tokio::test]
async fn a_session_reads_its_accounts_limits_as_it_opens() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend([
        expect(json!({"id": 99, "method": "account/rateLimits/read"})),
        ok(99, json!({"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 1_795_960_000}}})),
    ]);
    let mut h = start_syn("usage-read", entries).await;
    let events = until(&mut h, |e| matches!(e, EngineEvent::ProviderUsage { .. })).await;
    let Some(EngineEvent::ProviderUsage { usage }) = events.last() else {
        panic!("{events:#?}");
    };
    assert_eq!(usage.windows.len(), 1, "{usage:?}");
    assert_eq!(usage.windows[0].used_percent, 42.0);
    finish(h).await;
}

fn route_read(id: u64) -> Entry {
    expect_wild(
        json!({"id": id, "method": "config/read", "params": {"cwd": "/w"}}),
        &["/params/cwd"],
    )
}

fn exhausted_open(config: Value) -> Transcript {
    exhausted_open_answering(json!({"id": 98, "result": {"config": config, "origins": {}}}))
}

fn exhausted_open_answering(route_answer: Value) -> Transcript {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    let used_up = json!({"limitId": "codex",
        "primary": {"usedPercent": 100, "windowDurationMins": 10080, "resetsAt": 1_795_960_000}});
    entries.extend([
        route_read(98),
        expect(json!({"id": 99, "method": "account/rateLimits/read"})),
        ok(99, json!({"rateLimits": used_up})),
        emit(json!({"method": "account/rateLimits/updated", "params": {"rateLimits": used_up}})),
        emit(route_answer),
    ]);
    synthetic("usage-route", entries)
}

async fn only_usage(mut h: EngineHandle) -> (bool, goat2_contracts::ProviderUsageSnapshot) {
    let events = until(&mut h, |e| {
        matches!(
            e,
            EngineEvent::ProviderUsage { .. } | EngineEvent::ProviderUsageRouted { .. }
        )
    })
    .await;
    let found = match events.last() {
        Some(EngineEvent::ProviderUsage { usage }) => (false, usage.clone()),
        Some(EngineEvent::ProviderUsageRouted { usage }) => (true, usage.clone()),
        _ => panic!("{events:#?}"),
    };
    finish(h).await;
    found
}

#[tokio::test]
async fn routed_and_unreadable_sessions_suppress_sign_in_limits_while_openai_keeps_them() {
    // Non-OpenAI routes (config base_url, custom model_provider, OPENAI_BASE_URL env) report
    // routed unavailable instead of the sign-in's limits.
    for (config, env_url, want_detail) in [
        (
            json!({"openai_base_url": "http://127.0.0.1:10100/v1"}),
            None,
            "http://127.0.0.1:10100",
        ),
        (
            json!({"model_provider": "gateway", "model_providers": {"gateway": {"name": "Gateway", "base_url": "https://gw.example/v1"}}}),
            None,
            "https://gw.example",
        ),
        (
            json!({}),
            Some("http://127.0.0.1:10100/v1"),
            "http://127.0.0.1:10100",
        ),
    ] {
        let t = exhausted_open(config);
        let h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
            if let Some(url) = env_url {
                o.env_set.push(("OPENAI_BASE_URL".into(), url.into()));
            }
        })
        .await;
        let (routed, usage) = only_usage(h).await;
        assert!(routed, "{usage:?}");
        assert_eq!(
            usage.status,
            Some(goat2_contracts::ProviderUsageStatus::Unavailable)
        );
        assert!(usage.windows.is_empty(), "{usage:?}");
        assert!(
            usage
                .status_detail
                .unwrap_or_default()
                .contains(want_detail),
            "{want_detail}"
        );
    }

    // Unreadable route: unrouted unavailable, no sign-in limits.
    let h = start_ok(&exhausted_open_answering(
        json!({"id": 98, "error": {"code": -32603, "message": "config unavailable"}}),
    ))
    .await;
    let (routed, usage) = only_usage(h).await;
    assert!(
        !routed
            && usage.status == Some(goat2_contracts::ProviderUsageStatus::Unavailable)
            && usage.windows.is_empty(),
        "{usage:?}"
    );

    // OpenAI's own service (default or explicit base_url overriding env) keeps sign-in limits.
    for config in [
        json!({}),
        json!({"openai_base_url": "https://api.openai.com/v1"}),
    ] {
        let t = exhausted_open(config.clone());
        let h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
            if config.get("openai_base_url").is_some() {
                o.env_set
                    .push(("OPENAI_BASE_URL".into(), "http://127.0.0.1:10100/v1".into()));
            }
        })
        .await;
        let (routed, usage) = only_usage(h).await;
        assert!(!routed && usage.status.is_none() && usage.windows.len() == 1);
        assert_eq!(usage.windows[0].used_percent, 100.0, "{config}");
    }
}

/// Codex `error` with `willRetry` for the owned turn reaches the host as `ProviderRetry`.
#[tokio::test]
async fn a_retry_error_notification_emits_provider_retry() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let (turn_id, thread_id) = (recorded_turn(&t), recorded_thread(&t));
    let retry = |turn: &str, message: &str| {
        emit(json!({"method": "error", "params": {
            "threadId": thread_id, "turnId": turn, "willRetry": true,
            "error": {"message": message, "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}}}}}))
    };
    entries.insert(complete_pos, retry(&turn_id, "Reconnecting... 2/5"));
    entries.insert(complete_pos, retry("another-turn", "Reconnecting... 1/5"));
    entries.insert(complete_pos, retry(&turn_id, "Reconnecting... 1/5"));
    let mut h = start_syn("provider-retry", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let retries: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ProviderRetry {
                turn_id: t,
                failure,
                retry,
            } => Some((
                t.clone(),
                failure.class.clone(),
                retry.attempt,
                retry.max_attempts,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        retries,
        vec![
            (
                turn_id.clone(),
                ProviderFailureClass::TransportError,
                1,
                Some(5)
            ),
            (turn_id, ProviderFailureClass::TransportError, 2, Some(5)),
        ]
    );
    finish(h).await;
}

/// Codex `thread/tokenUsage/updated` notifications for the owned turn emit `EngineEvent::TokenUsage`.
#[tokio::test]
async fn token_usage_updated_notification_emits_engine_token_usage() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let (turn_id, thread_id) = (recorded_turn(&t), recorded_thread(&t));
    entries.insert(
        complete_pos,
        emit(json!({"method": "thread/tokenUsage/updated", "params": {
        "threadId": thread_id, "turnId": turn_id, "tokenUsage": {
            "total": {"totalTokens": 4200, "inputTokens": 4000, "cachedInputTokens": 1500,
                "cacheWriteInputTokens": 0, "outputTokens": 200, "reasoningOutputTokens": 40},
            "last": {"totalTokens": 2100, "inputTokens": 2000, "cachedInputTokens": 1000,
                "cacheWriteInputTokens": 0, "outputTokens": 100, "reasoningOutputTokens": 20},
            "modelContextWindow": 258400
        }}})),
    );
    let mut h = start_syn("token-usage", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let (t_id, usage) = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::TokenUsage { turn_id: t, usage } => Some((t.as_deref(), usage)),
            _ => None,
        })
        .expect("EngineEvent::TokenUsage emitted");
    assert_eq!(t_id, Some(turn_id.as_str()));
    assert_eq!(
        (
            usage.used_tokens,
            usage.total_processed_tokens,
            usage.max_tokens,
            usage.cached_input_tokens,
            usage.last_cached_input_tokens
        ),
        (2100, Some(4200), Some(258400), Some(1500), Some(1000))
    );
    finish(h).await;
}

// ---- native subagents (src/subagents.rs) ----

fn spawn_call(id: &str, status: &str, thread: &str, receivers: &[&str], states: Value) -> Value {
    json!({"type": "collabAgentToolCall", "id": id, "tool": "spawnAgent", "status": status,
        "senderThreadId": thread, "receiverThreadIds": receivers, "prompt": "Count the files",
        "model": null, "reasoningEffort": null, "agentsStates": states})
}

fn item_event(method: &str, thread: &str, turn: &str, item: Value) -> Entry {
    emit(
        json!({"method": method, "params": {"threadId": thread, "turnId": turn,
        "startedAtMs": 1_795_953_000_000_i64, "completedAtMs": 1_795_953_001_000_i64, "item": item}}),
    )
}

fn child_turn_started(thread: &str, turn: &str) -> Entry {
    emit(
        json!({"method": "turn/started", "params": {"threadId": thread,
        "turn": {"id": turn, "items": [], "status": "inProgress", "error": null}}}),
    )
}

fn child_active(thread: &str) -> Entry {
    emit(
        json!({"method": "thread/status/changed", "params": {"threadId": thread,
        "status": {"type": "active", "activeFlags": []}}}),
    )
}

/// (live, turn, item) for every subagent item event, in order.
fn subagent_items(events: &[EngineEvent]) -> Vec<(bool, String, goat2_contracts::TurnItem)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { turn_id, item }
                if matches!(item.body, TurnItemBody::Subagent { .. }) =>
            {
                Some((true, turn_id.clone(), (**item).clone()))
            }
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if matches!(item.body, TurnItemBody::Subagent { .. }) =>
            {
                Some((false, turn_id.clone(), (**item).clone()))
            }
            _ => None,
        })
        .collect()
}

fn subagent_fields(item: &goat2_contracts::TurnItem) -> (&str, &str, Option<&str>, Option<&str>) {
    match &item.body {
        TurnItemBody::Subagent {
            subagent_id,
            prompt,
            progress,
            result,
            driver,
            child_thread_id,
            ..
        } => {
            assert_eq!(driver, "codex");
            assert_eq!(child_thread_id, &None);
            (
                subagent_id.as_str(),
                prompt.as_str(),
                progress.as_deref(),
                result.as_deref(),
            )
        }
        other => panic!("not a subagent: {other:?}"),
    }
}

#[tokio::test]
async fn a_codex_subagent_shows_while_it_works_and_is_stored_when_it_ends() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    entries.extend([
        item_event("item/started", &thread, &turn, spawn_call("spawn-1", "inProgress", &thread, &[], json!({}))),
        child_active("child-1"),
        child_turn_started("child-1", "ct-1"),
        item_event("item/completed", &thread, &turn, spawn_call("spawn-1", "completed", &thread, &["child-1"], json!({"child-1": {"status": "running", "message": null}}))),
        item_event("item/started", "child-1", "ct-1", json!({"type": "commandExecution", "id": "c1", "command": "ls -la", "status": "inProgress"})),
        item_event("item/completed", "child-1", "ct-1", json!({"type": "agentMessage", "id": "m1", "text": "There are 42 files.", "phase": "final_answer"})),
        turn_completed("child-1", "ct-1", "completed"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("subagent-lifecycle", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let items = subagent_items(&events);
    assert_eq!(items.len(), 3, "{events:#?}");
    assert!(
        items
            .iter()
            .all(|(_, t, i)| *t == turn && i.id.as_str() == "spawn-1:child-1")
    );
    assert!(items[0].0 && items[0].2.status == TurnItemStatus::Running);
    assert_eq!(
        subagent_fields(&items[0].2),
        ("child-1", "Count the files", None, None)
    );
    assert!(items[1].0 && subagent_fields(&items[1].2).2 == Some("ls -la"));
    assert!(!items[2].0 && items[2].2.status == TurnItemStatus::Completed);
    assert_eq!(items[2].2.ordinal, items[0].2.ordinal);
    assert_eq!(subagent_fields(&items[2].2).3, Some("There are 42 files."));
    assert!(!events.iter().any(|e| matches!(e,
        EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. }
            if item.id.as_str() == "c1" || item.id.as_str() == "spawn-1")));
    let updates: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                ..
            } => Some((turn_id.clone(), subagent_id.clone(), status.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(updates.len(), 3, "{events:#?}");
    assert!(
        updates
            .iter()
            .all(|(t, id, _)| t.as_deref() == Some(turn.as_str()) && id == "child-1")
    );
    assert_eq!(updates[2].2, TurnItemStatus::Completed);
    finish(h).await;
}

#[tokio::test]
async fn a_subagent_outliving_its_turn_ends_in_that_turn_and_never_blocks_the_next_start() {
    let t = load("codex-0.167.0/basic.json");
    let (thread, turn) = (recorded_thread(&t), recorded_turn(&t));
    let template = turn_start_template(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.extend([
        item_event(
            "item/started",
            &thread,
            &turn,
            spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
        ),
        item_event(
            "item/completed",
            &thread,
            &turn,
            spawn_call(
                "spawn-1",
                "completed",
                &thread,
                &["child-1"],
                json!({"child-1": {"status": "pendingInit", "message": null}}),
            ),
        ),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        child_active("child-1"),
        child_turn_started("child-1", "ct-1"),
    ]);
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.extend([
        item_event("item/completed", "child-1", "ct-1", json!({"type": "agentMessage", "id": "m1", "text": "Done counting.", "phase": "final_answer"})),
        turn_completed("child-1", "ct-1", "completed"),
        thread_idle(&thread),
        turn_completed(&thread, "turn-2", "completed"),
    ]);
    let mut h = start_syn("subagent-outlives-turn", entries).await;
    start_basic(&h).await;
    let mut seen = until(&mut h, is_finished).await;
    assert!(
        subagent_items(&seen).iter().all(|(live, _, _)| *live),
        "{seen:#?}"
    );
    while !seen.iter().any(|e| {
        matches!(
            e,
            EngineEvent::SubagentUpdate {
                status: TurnItemStatus::Running,
                ..
            }
        ) && subagent_items(std::slice::from_ref(e)).is_empty()
    }) {
        seen.push(next(&mut h).await);
    }
    let second = accepted(
        h.session
            .start_turn(
                input("goat-input-2", "Again"),
                &settings_for(RuntimeMode::ApprovalRequired, "run-2"),
            )
            .await,
    );
    assert_eq!(second, "turn-2");
    let events = until(&mut h, is_finished).await;
    let (live, origin, done) = subagent_items(&events)
        .last()
        .expect("the subagent ends")
        .clone();
    assert!(!live && origin == turn && done.status == TurnItemStatus::Completed);
    assert_eq!(subagent_fields(&done).3, Some("Done counting."));
    finish(h).await;
}

#[tokio::test]
async fn one_subagent_is_stopped_and_its_parent_turn_goes_on() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    entries.extend([
        item_event("item/started", &thread, &turn, spawn_call("spawn-1", "inProgress", &thread, &[], json!({}))),
        child_turn_started("child-1", "ct-1"),
        child_turn_started("child-2", "ct-2"),
        item_event("item/completed", &thread, &turn, spawn_call("spawn-1", "completed", &thread, &["child-1", "child-2"], json!({}))),
        expect_wild(json!({"id": 900, "method": "turn/interrupt", "params": {"threadId": "child-1", "turnId": "ct-1"}}), &["/id"]),
        ok(900, json!({})),
        turn_completed("child-1", "ct-1", "interrupted"),
        turn_completed("child-2", "ct-2", "completed"),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("subagent-stop-one", entries).await;
    start_basic(&h).await;
    until(&mut h, |e| matches!(e, EngineEvent::ItemStarted { item, .. } if item.id.as_str() == "spawn-1:child-2")).await;
    let not_working = |answer| matches!(answer, Err(goat2_engine_api::EngineError::Unavailable(_)));
    assert!(not_working(h.session.stop_subagent("child-9").await));
    h.session.stop_subagent("child-1").await.unwrap();
    let events = until(&mut h, is_finished).await;
    let reported = |id: &str| {
        events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::SubagentUpdate {
                    subagent_id,
                    status,
                    ..
                } if subagent_id == id && *status != TurnItemStatus::Running => {
                    Some(status.clone())
                }
                _ => None,
            })
            .next_back()
    };
    assert_eq!(
        reported("child-1"),
        Some(TurnItemStatus::Interrupted),
        "{events:#?}"
    );
    assert_eq!(
        reported("child-2"),
        Some(TurnItemStatus::Completed),
        "{events:#?}"
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert!(not_working(h.session.stop_subagent("child-1").await));
    finish(h).await;
}

#[tokio::test]
async fn stopping_a_turn_stops_its_subagents_and_their_late_turns() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let interrupt = |id: u64, th: &str, tu: &str| {
        expect_wild(
            json!({"id": id, "method": "turn/interrupt", "params": {"threadId": th, "turnId": tu}}),
            &["/id"],
        )
    };
    entries.extend([
        item_event(
            "item/started",
            &thread,
            &turn,
            spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
        ),
        child_turn_started("child-1", "ct-1"),
        item_event(
            "item/completed",
            &thread,
            &turn,
            spawn_call(
                "spawn-1",
                "completed",
                &thread,
                &["child-1", "child-2"],
                json!({}),
            ),
        ),
        interrupt(900, &thread, &turn),
        interrupt(901, "child-1", "ct-1"),
        ok(900, json!({})),
        ok(901, json!({})),
        turn_completed("child-1", "ct-1", "interrupted"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "interrupted"),
        child_turn_started("child-2", "ct-2"),
        interrupt(902, "child-2", "ct-2"),
        ok(902, json!({})),
        emit(
            json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
            "limitId": "codex", "primary": {"usedPercent": 5, "windowDurationMins": 300}}}}),
        ),
    ]);
    let mut h = start_syn("subagent-stop", entries).await;
    start_basic(&h).await;
    until(&mut h, |e| matches!(e, EngineEvent::ItemStarted { item, .. } if item.id.as_str() == "spawn-1:child-2")).await;
    h.session.interrupt(&turn).await.unwrap();
    let events = until(&mut h, is_finished).await;
    let ended: Vec<_> = subagent_items(&events)
        .into_iter()
        .filter(|(live, _, _)| !live)
        .map(|(_, t, i)| (t, i.id.as_str().to_string(), i.status))
        .collect();
    assert_eq!(
        ended,
        [
            (
                turn.clone(),
                "spawn-1:child-1".to_string(),
                TurnItemStatus::Interrupted
            ),
            (
                turn,
                "spawn-1:child-2".to_string(),
                TurnItemStatus::Interrupted
            ),
        ],
        "{events:#?}"
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    let after = until(&mut h, |e| matches!(e, EngineEvent::ProviderUsage { .. })).await;
    assert!(subagent_items(&after).is_empty(), "{after:#?}");
    finish(h).await;
}

/// Owner data rule 2026-12-01: finished command/tool carries output with session token redacted.
#[tokio::test]
async fn a_finished_command_and_tool_carry_their_output_without_the_session_token() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let token = "test-token-0123456789abcdef";
    for item in [
        json!({"type": "commandExecution", "id": "cmd", "command": "env", "status": "completed", "exitCode": 0,
            "aggregatedOutput": format!("GOAT_TOKEN={token}\nok\n")}),
        json!({"type": "mcpToolCall", "id": "mcp", "server": "s", "tool": "t", "status": "completed", "arguments": {},
            "result": {"content": [{"type": "text", "text": format!("said {token}")}]}}),
    ] {
        entries.push(item_event("item/completed", &thread, &turn, item));
    }
    entries.push(turn_completed(&thread, &turn, "completed"));
    let mut h = start_syn("tool-output-kept", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let items: Vec<Value> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(serde_json::to_value(item).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(items.len(), 2, "{events:#?}");
    assert_eq!(items[0]["output"], "GOAT_TOKEN=[redacted]\nok\n");
    assert!(items[0].get("outputOmitted").is_none());
    assert_eq!(
        items[1]["output"],
        json!([{"type": "text", "text": "said [redacted]"}])
    );
    assert!(items[1].get("outputOmitted").is_none());
    finish(h).await;
}

/// v1 approvalOwnerCodexTurn: native subagent approval routes to parent turn, uses its own thread's
/// session allowance, and becomes a session-level request when no GOAT turn runs.
#[tokio::test]
async fn a_subagents_approval_reaches_the_person_in_the_running_turn_or_the_session() {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    let approval = |id: u64, item: &str| {
        emit(
            json!({"id": id, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "child-1", "turnId": "ct-1", "itemId": item, "startedAtMs": 1, "command": "ls"}}),
        )
    };
    entries.extend([
        item_event(
            "item/started",
            &thread,
            &turn,
            spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
        ),
        item_event(
            "item/completed",
            &thread,
            &turn,
            spawn_call("spawn-1", "completed", &thread, &["child-1"], json!({})),
        ),
        child_turn_started("child-1", "ct-1"),
        approval(9, "c-9"),
        expect(json!({"id": 9, "result": {"decision": "acceptForSession"}})),
        approval(10, "c-10"),
        expect(json!({"id": 10, "result": {"decision": "acceptForSession"}})),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        emit(
            json!({"id": 11, "method": "item/fileChange/requestApproval", "params": {
            "threadId": "child-1", "turnId": "ct-1", "itemId": "fc-11"}}),
        ),
        expect(json!({"id": 11, "result": {"decision": "decline"}})),
        emit(
            json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
            "limitId": "codex", "primary": {"usedPercent": 5, "windowDurationMins": 300}}}}),
        ),
    ]);
    let mut h = start_syn("subagent-approvals", entries).await;
    start_basic(&h).await;
    let (turn_id, key, kind, _, _) = next_request(&mut h).await;
    assert_eq!((turn_id, kind), (turn, RequestKind::Approval));
    answer_req(&h, &key, RequestOutcome::AcceptForSession).await;
    let rest = until(&mut h, |e| {
        matches!(e, EngineEvent::SessionRequestOpened { .. })
    })
    .await;
    assert!(
        !rest
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
        "{rest:#?}"
    );
    assert!(
        rest.iter()
            .any(|e| matches!(e, EngineEvent::TurnFinished { .. }))
    );
    let Some(EngineEvent::SessionRequestOpened {
        key, kind, item, ..
    }) = rest.last().cloned()
    else {
        unreachable!()
    };
    assert!(kind == RequestKind::Approval && item.is_some());
    answer_req(&h, &key, RequestOutcome::Decline).await;
    until(&mut h, |e| matches!(e, EngineEvent::ProviderUsage { .. })).await;
    h.session.shutdown().await;
    let end = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(
        matches!(end.last(), Some(EngineEvent::Exited { reason }) if reason == "shut down by GOAT")
    );
}

#[tokio::test]
async fn config_read_emits_native_code_mode_detected_for_true_and_false() {
    for (config, expected) in [
        (
            json!({"model_reasoning_summary": "detailed", "features": {"code_mode": true}}),
            vec![(true, "codex_config_read".to_string())],
        ),
        (
            json!({"model_reasoning_summary": "detailed", "features": {"code_mode": false}}),
            vec![(false, "codex_config_read".to_string())],
        ),
        (json!({"model_reasoning_summary": "detailed"}), vec![]),
    ] {
        let mut h = start_ok(&basic_with_config(
            json!({"result": {"config": config}}),
            "detailed",
        ))
        .await;
        start_basic(&h).await;
        let events = until(&mut h, is_finished).await;
        let detected: Vec<(bool, String)> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::NativeCodeModeDetected {
                    has_native_code_mode,
                    source,
                } => Some((*has_native_code_mode, source.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(detected, expected, "{events:#?}");
        finish(h).await;
    }
}

#[tokio::test]
async fn image_view_completed_item_carries_raster_image_output_block() {
    let dir = tempfile::tempdir().unwrap();
    let png_path = dir.path().join("after-list.png");
    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&png_path, png_bytes).unwrap();
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    entries.extend([
        emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn,
            "item": {"type": "imageView", "id": "exec-view-1", "path": png_path.to_str().unwrap()}}})),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("image-view-output", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let view_item = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "exec-view-1" => {
                Some(item)
            }
            _ => None,
        })
        .expect("imageView completed item");
    let TurnItemBody::DynamicTool {
        tool_name,
        tool_summary,
        output: Some(output),
        output_omitted: None,
        ..
    } = &view_item.body
    else {
        panic!(
            "expected DynamicTool with raster image output, got {:?}",
            view_item.body
        );
    };
    assert_eq!(tool_name.as_deref(), Some("view_image"));
    assert_eq!(tool_summary.as_deref(), Some(png_path.to_str().unwrap()));
    let blocks = output.as_array().expect("image block array");
    assert_eq!(
        (blocks.len(), &blocks[0]["type"], &blocks[0]["mimeType"]),
        (1, &json!("image"), &json!("image/png"))
    );
    assert!(blocks[0]["data"].as_str().is_some_and(|s| !s.is_empty()));
    finish(h).await;
}

// ---- turns GOAT did not start: adoption and goal continuation (goat2_codex_orphan_turn) ----

fn foreign_started(thread: &str, turn: &str) -> Vec<Entry> {
    vec![
        emit(
            json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}}),
        ),
        emit(
            json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": turn, "items": [], "status": "inProgress", "error": null}}}),
        ),
    ]
}

fn agent_message(thread: &str, turn: &str, id: &str, text: &str) -> Entry {
    emit(
        json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn,
        "item": {"type": "agentMessage", "id": id, "text": text, "phase": "final_answer",
            "startedAtMs": 1795876944586_i64, "completedAtMs": 1795876944652_i64}}}),
    )
}

fn goal_updated(thread: &str, status: &str) -> Entry {
    emit(json!({"method": "thread/goal/updated", "params": {
        "threadId": thread, "turnId": null, "goal": goal_obj(thread, status)}}))
}

fn goal_pause(id: u64, thread: &str) -> Vec<Entry> {
    rpc(
        id,
        "thread/goal/set",
        json!({"threadId": thread, "origin": "user", "status": "paused"}),
        json!({"goal": goal_obj(thread, "paused")}),
    )
    .into()
}

fn startup_goal_read(thread: &str, id: u64) -> Entry {
    Entry::ExpectOutbound {
        label: Some("startup-goal-read".into()),
        frame: json!({"id":id, "method":"thread/goal/get", "params":{"threadId":thread}}),
        wildcards: Vec::new(),
    }
}

#[tokio::test]
async fn goal_start_read_publishes_an_existing_goal() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(
        &recording,
        |entry| matches!(entry, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    entries.extend([
        startup_goal_read(&thread, 901),
        ok(901, json!({"goal": {"objective":"Start", "status":"paused", "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0}})),
    ]);
    let mut h = start_syn("goal-start-read", entries).await;
    let seen = until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { .. })).await;
    assert!(
        matches!(seen.last(), Some(EngineEvent::GoalUpdated { goal: Some(goal) }) if goal.objective == "Start" && goal.status == goat2_contracts::ProviderGoalStatus::Paused)
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_resume_read_reconciles_present_and_absent_goals() {
    for present in [true, false] {
        let (mut entries, thread) = resume_prefix();
        let goal = if present {
            json!({"objective":"Restore", "status":"paused", "tokenBudget":null, "tokensUsed":4, "timeUsedSeconds":2})
        } else {
            Value::Null
        };
        entries.extend([
            startup_goal_read(&thread, 901),
            ok(901, json!({"goal": goal})),
        ]);
        let mut h = start_resume("goal-resume-reconcile", entries, &thread).await;
        let events = until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { .. })).await;
        assert!(
            matches!(events.last(), Some(EngineEvent::GoalUpdated { goal }) if goal.as_ref().map(|g| g.objective.as_str()) == present.then_some("Restore"))
        );
        finish(h).await;
    }
}

#[tokio::test]
async fn goal_resume_notification_wins_over_stale_goal_read() {
    let (mut entries, thread) = resume_prefix();
    entries.extend([
        startup_goal_read(&thread, 901),
        goal_updated(&thread, "active"),
        ok(901, json!({"goal": {"objective":"stale", "status":"paused", "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0}})),
    ]);
    entries.extend(goal_get(902, &thread, goal_obj(&thread, "active")));
    let mut h = start_resume("goal-resume-race", entries, &thread).await;
    let mut seen = until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { .. })).await;
    accepted(start_msg(&h, "goal-barrier", "/goal").await);
    seen.extend(until(&mut h, is_finished).await);
    h.session.shutdown().await;
    seen.extend(until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await);
    let goals: Vec<_> = seen
        .iter()
        .filter_map(|e| match e {
            EngineEvent::GoalUpdated { goal: Some(goal) } => Some(goal),
            _ => None,
        })
        .collect();
    assert!(
        !goals.is_empty()
            && goals.iter().all(|g| g.objective == "keep going"
                && g.status == goat2_contracts::ProviderGoalStatus::Active),
        "{goals:?}"
    );
}

#[tokio::test]
async fn goal_resume_unsupported_read_does_not_clear_a_notification() {
    let (mut entries, thread) = resume_prefix();
    entries.extend([
        startup_goal_read(&thread, 901),
        err(901, -32601, "Method not found"),
        goal_updated(&thread, "active"),
    ]);
    let mut h = start_resume("goal-resume-unsupported", entries, &thread).await;
    let mut seen = until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: Some(_) })
    })
    .await;
    h.session.shutdown().await;
    seen.extend(until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await);
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { goal: None }))
    );
}

#[tokio::test]
async fn goal_notifications_map_deduplicate_and_clear() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend([
        goal_updated(&thread, "usageLimited"),
        goal_updated(&thread, "usageLimited"),
        emit(json!({"method":"thread/goal/cleared", "params":{"threadId":thread}})),
        marker(1),
    ]);
    let mut h = start_syn("goal-project-notifications", entries).await;
    let events = until_marker(&mut h).await;
    let goals: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::GoalUpdated { goal } => Some(goal.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(goals.len(), 2);
    assert_eq!(
        goals[0].as_ref().unwrap().status,
        goat2_contracts::ProviderGoalStatus::UsageLimited
    );
    assert_eq!(goals[1], None);
    finish(h).await;
}

#[tokio::test]
async fn failed_goal_acknowledgment_retries_and_success_deduplicates() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend([goal_updated(&thread, "paused"), marker(1)]);
    for id in [3, 4] {
        entries.extend(goal_get(id, &thread, goal_obj(&thread, "paused")));
    }
    let mut h = start_syn("goal-ack-retry", entries).await;
    let goal = until_marker(&mut h)
        .await
        .into_iter()
        .find_map(|e| match e {
            EngineEvent::GoalUpdated { goal } => Some(goal),
            _ => None,
        })
        .expect("initial goal");
    h.session.goal_recorded(goal.clone(), false);
    accepted(start_msg(&h, "retry-goal", "/goal").await);
    let retry = until(&mut h, is_finished).await;
    assert!(
        retry
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { goal: v } if v == &goal))
    );
    h.session.goal_recorded(goal, true);
    accepted(start_msg(&h, "same-goal", "/goal").await);
    let unchanged = until(&mut h, is_finished).await;
    assert!(
        !unchanged
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { .. }))
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_show_returns_a_completed_message_without_starting_a_native_turn() {
    for present in [false, true] {
        let (mut entries, thread, _) = basic_prefix("thread/started");
        let goal = if present {
            goal_obj(&thread, "paused")
        } else {
            Value::Null
        };
        entries.extend(goal_get(3, &thread, goal));
        let mut h = start_syn("goal-show", entries).await;
        let turn = accepted(start_msg(&h, "goal-input", "/goal").await);
        let events = until(&mut h, is_finished).await;
        assert!(
            !present || events.iter().any(|e| matches!(e, EngineEvent::GoalUpdated { goal: Some(g) } if g.objective == "keep going"))
        );
        let messages: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::AssistantMessage { text, .. } => Some(text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            messages,
            [if present {
                "Goal paused: keep going"
            } else {
                "No goal is set."
            }]
        );
        assert!(
            matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == &turn)
        );
        finish(h).await;
    }
}

#[tokio::test]
async fn synthetic_goal_ids_follow_input_across_sessions_and_attempts() {
    let (prefix, thread, _) = basic_prefix("thread/started");
    let item_id = |events: &[EngineEvent]| {
        events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some(item.id.to_string()),
                _ => None,
            })
            .unwrap()
    };
    let mut first_entries = prefix.clone();
    first_entries.extend(goal_get(3, &thread, Value::Null));
    first_entries.extend(goal_get(4, &thread, Value::Null));
    let mut first = start_syn("goal-ids-first", first_entries).await;
    let first_turn = accepted(start_msg(&first, "input-one", "/goal").await);
    let first_item = item_id(&until(&mut first, is_finished).await);
    let second_turn = accepted(start_msg(&first, "input-two", "/goal").await);
    let second_item = item_id(&until(&mut first, is_finished).await);
    finish(first).await;

    let mut next_entries = prefix;
    next_entries.extend(goal_get(3, &thread, Value::Null));
    let mut next = start_syn("goal-ids-restart", next_entries).await;
    let restarted_turn = accepted(start_msg(&next, "input-two", "/goal").await);
    let restarted_item = item_id(&until(&mut next, is_finished).await);
    assert_ne!(
        (&first_turn, &first_item),
        (&restarted_turn, &restarted_item)
    );
    assert_eq!((second_turn, second_item), (restarted_turn, restarted_item));
    finish(next).await;
}

#[tokio::test]
async fn goal_show_rejects_malformed_or_unknown_status_goal_reads() {
    for (name, reply) in [
        ("malformed-goal", json!({})),
        (
            "unknown-goal-status",
            json!({"goal": {"objective": "keep going", "status": "invented"}}),
        ),
    ] {
        let (mut entries, thread, _) = basic_prefix("thread/started");
        entries.extend(rpc(
            3,
            "thread/goal/get",
            json!({"threadId": thread}),
            reply,
        ));
        let h = start_syn(name, entries).await;
        assert!(matches!(
            start_msg(&h, "goal-input", "/goal").await,
            TurnStartResult::Declined { .. }
        ));
        finish(h).await;
    }
}

#[tokio::test]
async fn goal_resume_without_a_goal_reports_none() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, Value::Null));
    let mut h = start_syn("resume-no-goal", entries).await;
    accepted(start_msg(&h, "goal-input", "/goal resume").await);
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "No goal is set."))));
    finish(h).await;
}

#[tokio::test]
async fn goal_set_does_not_mutate_while_an_unowned_turn_runs() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.extend(goal_get(3, &thread, Value::Null));
    let mut h = start_syn("goal-busy", entries).await;
    until_marker(&mut h).await;
    assert!(matches!(
        start_msg(&h, "goal-input", "/goal keep going").await,
        TurnStartResult::RefusedUnowned { .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_set_failure_after_clearing_old_goal_has_unknown_outcome() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(goal_get(
        3,
        &thread,
        json!({"objective": "old", "status": "paused"}),
    ));
    entries.extend(goal_clear(4, &thread));
    entries.extend(rpc_err(
        5,
        "thread/goal/set",
        json!({"threadId": thread, "objective": "new", "status": "paused"}),
        -32603,
        "set refused",
    ));
    let mut h = start_syn("goal-clear-then-refuse", entries).await;
    let result = start_msg(&h, "goal-input", "/goal new").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    let events = until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::GoalUpdated { goal: None })
    ));
    finish(h).await;
}

fn prepared_goal_prefix() -> (Vec<Entry>, String) {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, Value::Null));
    entries.extend(rpc(
        4,
        "thread/goal/set",
        json!({"threadId": thread, "objective": "new", "status": "paused"}),
        json!({"goal": {"status": "paused"}}),
    ));
    (entries, thread)
}

#[tokio::test]
async fn goal_stop_after_preparing_paused_goal_has_unknown_outcome() {
    let (mut entries, thread) = prepared_goal_prefix();
    entries.extend([
        expect(json!({"id": 5, "method": "config/read", "params": {"cwd": "ignored", "includeLayers": false}})),
        marker(1),
        expect(json!({"id": 6, "method": "thread/goal/get", "params": {"threadId": thread}})),
        ok(5, json!({"config": {}})),
        ok(6, json!({"goal": null})),
    ]);
    let mut h = start_syn("goal-stop-after-set", entries).await;
    let result = interrupt_on_marker(&mut h, "first", "/goal new").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(start_msg(&h, "second", "/goal").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_start_refused_after_preparing_paused_goal_has_unknown_outcome() {
    let (mut entries, _) = prepared_goal_prefix();
    entries.extend(shifted_basic_turn(
        2,
        Some(json!("This thread's goal is already set. Do not call create_goal. Start working on it now: new")),
        false,
    ));
    entries.push(err(6, -32603, "turn refused"));
    let h = start_syn("goal-turn-refused", entries).await;
    let result = start_msg(&h, "goat-input-1", "/goal new").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    finish(h).await;
}

/// What Codex was asked for one message: the goal it was told to keep, and the prompt's text.
async fn goal_and_prompt(inputs: Vec<EngineInput>, goal: Option<&str>, prompt: &str) {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    let shift = if let Some(objective) = goal {
        entries.extend(goal_get(3, &thread, Value::Null));
        entries.extend(rpc(
            4,
            "thread/goal/set",
            json!({"threadId": thread, "objective": objective, "status": "paused"}),
            json!({"goal": {"objective": objective, "status": "paused"}}),
        ));
        2
    } else {
        0
    };
    entries.extend(shifted_basic_turn(shift, Some(json!(prompt)), false));
    entries.push(err(4 + shift, -32603, "turn refused"));
    let h = start_syn("goal-and-prompt", entries).await;
    let result = h
        .session
        .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
        .await;
    assert!(
        !matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
    finish(h).await;
}

/// The host adds blocks after a message (a quote, window records). They reach the model with the
/// prompt, and the goal is only what the person typed.
#[tokio::test]
async fn a_goal_is_only_the_words_its_author_typed() {
    let mut inputs = input("goat-input-1", "/goal ship it");
    let added = "\n\n<remote_reports>\nThread a: €deploy done\n</remote_reports>";
    inputs[0].text.push_str(added);
    goal_and_prompt(
        inputs,
        Some("ship it"),
        &format!("This thread's goal is already set. Do not call create_goal. Start working on it now: ship it{added}"),
    )
    .await;
}

/// A report, another machine's message or a host note that starts with /goal sets no goal.
#[tokio::test]
async fn a_goal_command_nobody_vouches_for_is_an_ordinary_message() {
    let mut inputs = input("goat-input-1", "/goal ship it");
    inputs[0].authored_text = None;
    inputs[0].authored_range = None;
    goal_and_prompt(inputs, None, "/goal ship it").await;
}

#[tokio::test]
async fn goal_guard_refusal_after_preparing_paused_goal_has_unknown_outcome() {
    let (mut entries, thread) = prepared_goal_prefix();
    let set_answer = entries.pop().unwrap();
    entries.extend([
        emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})),
        set_answer,
        turns_list(5, &thread),
        ok(5, json!({"data": []})),
    ]);
    let h = start_syn("goal-guard-after-set", entries).await;
    let result = start_msg(&h, "goal-input", "/goal new").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_does_not_adopt_a_turn_that_starts_during_paused_set() {
    let (mut entries, thread) = prepared_goal_prefix();
    let set_answer = entries.pop().unwrap();
    entries.extend(foreign_started(&thread, "foreign-during-set"));
    entries.push(set_answer);
    entries.extend(goal_get(5, &thread, Value::Null));
    let mut h = start_syn("goal-foreign-during-set", entries).await;
    let result = start_msg(&h, "first", "/goal new").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(start_msg(&h, "second", "/goal").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_process_exit_classifies_mutation_state() {
    for phase in ["read", "mutation", "after"] {
        let (mut entries, thread, _) = basic_prefix("thread/started");
        entries.push(expect(
            json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        if phase != "read" {
            entries.extend([
                ok(3, json!({"goal": null})),
                expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "new", "status": "paused"}})),
            ]);
            if phase == "after" {
                entries.extend([
                    ok(4, json!({"goal": {"status": "paused"}})),
                    expect(json!({"id": 5, "method": "config/read", "params": {"cwd": "ignored", "includeLayers": false}})),
                ]);
            }
        }
        entries.push(Entry::RuntimeExit {
            status: goat2_engine_codex::transcript::ExitKind::Error,
            error: None,
        });
        let mut h = start_syn("goal-exit", entries).await;
        let result = start_msg(&h, "goal-input", "/goal new").await;
        if phase == "read" {
            assert!(
                matches!(result, TurnStartResult::Declined { .. }),
                "{phase}: {result:?}"
            );
        } else {
            assert!(
                matches!(result, TurnStartResult::Unknown { .. }),
                "{phase}: {result:?}"
            );
        }
        until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    }
}

#[tokio::test]
async fn goal_set_refuses_an_unnamed_busy_resumed_turn() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend(goal_get(50, &thread, Value::Null));
    let h = start_resume("goal-unknown-busy", entries, &thread).await;
    let result = start_msg(&h, "goal-input", "/goal work").await;
    assert!(
        matches!(result, TurnStartResult::RefusedUnowned { ref reason } if reason.contains("send /goal again when it ends")),
        "{result:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_set_refuses_a_stopped_turn_that_has_not_ended() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "foreign-goal"));
    entries.extend(goal_pause(3, &thread));
    entries.extend(turn_interrupt(4, &thread, "foreign-goal"));
    entries.push(marker(1));
    entries.extend(goal_get(5, &thread, Value::Null));
    let mut h = start_syn("goal-stopped-busy", entries).await;
    until_marker(&mut h).await;
    let result = start_msg(&h, "goal-input", "/goal work").await;
    assert!(
        matches!(result, TurnStartResult::RefusedUnowned { ref reason } if reason.contains("send /goal again when it ends")),
        "{result:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn stopping_during_goal_read_cancels_without_a_mutation() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend([
        expect(json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}})),
        marker(1),
        expect(json!({"id": 4, "method": "thread/goal/get", "params": {"threadId": thread}})),
        ok(3, json!({"goal": null})),
        ok(4, json!({"goal": null})),
    ]);
    let mut h = start_syn("stop-goal-read", entries).await;
    let result = interrupt_on_marker(&mut h, "first", "/goal objective").await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    accepted(start_msg(&h, "second", "/goal").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_during_goal_mutation_sends_nothing_further() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, Value::Null));
    entries.extend([
        expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "objective", "status": "paused"}})),
        marker(1),
        expect(json!({"id": 5, "method": "thread/goal/get", "params": {"threadId": thread}})),
        ok(4, json!({"goal": {"status": "paused"}})),
        ok(5, json!({"goal": null})),
    ]);
    let mut h = start_syn("stop-goal-mutation", entries).await;
    let result = interrupt_on_marker(&mut h, "first", "/goal objective").await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(start_msg(&h, "second", "/goal").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

fn pending_goal_activation_prefix() -> (Vec<Entry>, String, String) {
    let (mut entries, thread, turn) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, Value::Null));
    entries.extend(rpc(
        4,
        "thread/goal/set",
        json!({"threadId": thread, "objective": "keep going", "status": "paused"}),
        json!({"goal": {"status": "paused"}}),
    ));
    entries.extend(shifted_basic_turn(
        2,
        Some(json!("This thread's goal is already set. Do not call create_goal. Start working on it now: keep going")),
        true,
    ));
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    (entries, thread, turn)
}

#[tokio::test]
async fn stopped_pending_activation_refuses_a_new_goal_until_paused() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        marker(1),
    ]);
    entries.extend(goal_get(8, &thread, Value::Null));
    entries.extend([
        ok(7, json!({"goal": {"status": "active"}})),
        expect(json!({"id": 9, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}})),
        marker(2),
        expect(json!({"id": 10, "method": "thread/goal/get", "params": {"threadId": thread}})),
        ok(9, json!({"goal": {"status": "paused"}})),
        ok(10, json!({"goal": null})),
    ]);
    let mut h = start_syn("stopped-activation-new-goal", entries).await;
    let actual = accepted(start_msg(&h, "first", "/goal keep going").await);
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    until(&mut h, is_finished).await;
    for (bad, show) in [("second", "show"), ("third", "show-again")] {
        let result = start_msg(&h, bad, "/goal new").await;
        assert!(
            matches!(result, TurnStartResult::Declined { .. }),
            "{result:?}"
        );
        accepted(start_msg(&h, show, "/goal").await);
        until(&mut h, is_finished).await;
        if bad == "second" {
            until_marker(&mut h).await;
        }
    }
    finish(h).await;
}

#[tokio::test]
async fn stopped_old_activation_does_not_hold_a_new_ordinary_turn() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        marker(1),
    ]);
    let mut basic = shifted_basic_turn(5, Some(json!("hi")), true);
    if let Some(Entry::EmitInbound { frame, .. }) = basic.last_mut() {
        frame["result"]["turn"]["id"] = json!("ordinary-turn");
    }
    entries.extend(basic);
    entries.extend([
        ok(7, json!({"goal": {"status": "active"}})),
        expect(json!({"id": 10, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}})),
        marker(2),
        thread_idle(&thread),
        turn_completed(&thread, "ordinary-turn", "completed"),
        expect(json!({"id": 11, "method": "thread/goal/get", "params": {"threadId": thread}})),
        ok(10, json!({"goal": {"status": "paused"}})),
        ok(11, json!({"goal": null})),
    ]);
    let mut h = start_syn("stopped-activation-ordinary", entries).await;
    let actual = accepted(start_msg(&h, "goat-input-1", "/goal keep going").await);
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    until(&mut h, is_finished).await;
    assert_eq!(
        accepted(start_msg(&h, "ordinary", "hi").await),
        "ordinary-turn"
    );
    until_marker(&mut h).await;
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == "ordinary-turn")
    );
    accepted(start_msg(&h, "show", "/goal").await);
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_while_goal_activation_is_in_flight_pauses_it_after_the_answer() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.push(marker(1));
    entries.extend(turn_interrupt(8, &thread, &turn));
    entries.push(ok(7, json!({"goal": {"status": "active"}})));
    entries.extend(goal_pause(9, &thread));
    entries.extend([
        goal_updated(&thread, "paused"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "interrupted"),
    ]);
    let mut h = start_syn("stop-goal-activation", entries).await;
    let actual = accepted(start_msg(&h, "goat-input-1", "/goal keep going").await);
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn failed_activation_after_stop_only_writes_a_diagnostic() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.push(marker(1));
    entries.extend(turn_interrupt(8, &thread, &turn));
    entries.extend([
        err(7, -32603, "activation refused"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "interrupted"),
    ]);
    let (sink, diagnostics) = collecting();
    let mut h = start(
        &synthetic("stop-failed-goal-activation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| o.diagnostics = Some(sink),
    )
    .await;
    let actual = accepted(start_msg(&h, "goat-input-1", "/goal keep going").await);
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    assert!(!events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text.contains("Could not activate")))), "{events:#?}");
    assert!(
        diagnostics
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.what == "goal_activation")
    );
    finish(h).await;
}

#[tokio::test]
async fn stopping_before_turn_start_answer_never_activates_the_goal() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.pop();
    entries.extend(turn_interrupt(7, &thread, &turn));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "interrupted"),
    ]);
    let scratch = GateScratch::new("goal-stop-before-activation");
    let (ready, release) = (scratch.path("ready"), scratch.path("release"));
    let mut h = start(
        &synthetic("stop-before-goal-activation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.stop_grace = Duration::from_secs(10);
            o.env_set
                .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), "turn/start".into()));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_READY_PATH".into(),
                ready.clone().into_os_string(),
            ));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
                release.clone().into_os_string(),
            ));
        },
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let (result, stop) = tokio::join!(
        h.session
            .start_turn(input("goat-input-1", "/goal keep going"), &approval),
        async {
            wait_until("fake received turn/start", || ready.exists()).await;
            let result = h.session.interrupt("not-yet-known").await;
            std::fs::write(&release, b"release").unwrap();
            result
        }
    );
    stop.unwrap();
    accepted(result);
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_activation_failure_is_visible_to_the_run() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.extend([
        err(7, -32603, "activation refused"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("failed-goal-activation", entries).await;
    let actual = accepted(start_msg(&h, "goat-input-1", "/goal keep going").await);
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text.contains("Could not activate the goal")))), "{events:#?}");
    assert_eq!(actual, turn);
    finish(h).await;
}

#[tokio::test]
async fn goal_resume_starts_a_configured_turn_before_activation() {
    let (mut entries, thread, turn) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, goal_obj(&thread, "paused")));
    entries.extend(shifted_basic_turn(1, Some(json!([])), true));
    entries.extend(rpc(
        6,
        "thread/goal/set",
        json!({"threadId": thread, "status": "active"}),
        json!({"goal": {"status": "active"}}),
    ));
    entries.extend([
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    let mut h = start_syn("resume-goal", entries).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "/goal resume").await),
        turn
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_set_starts_a_configured_turn_then_activates_and_holds_it() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.extend([
        goal_updated(&thread, "paused"),
        marker(1),
        expect(json!({"id": 8, "method": "turn/steer", "params": {"threadId": thread, "expectedTurnId": turn, "clientUserMessageId": "goal-check", "input": [{"type": "text", "text": "continue", "text_elements": []}]}})),
        steer_taken(8, &turn),
        ok(7, json!({"goal": goal_obj(&thread, "active")})),
        expect(json!({"id": 9, "method": "turn/steer", "params": {"threadId": thread, "expectedTurnId": turn, "clientUserMessageId": "goal-after-active", "input": [{"type": "text", "text": "keep going", "text_elements": []}]}})),
        steer_taken(9, &turn),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(foreign_started(&thread, "goal-continuation"));
    entries.extend([
        agent_message(
            &thread,
            "goal-continuation",
            "goal-continuation-message",
            "continued",
        ),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "goal-continuation", "completed"),
    ]);
    let mut h = start_syn("goal-set", entries).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "/goal keep going").await),
        turn
    );
    let before_activation = until_marker(&mut h).await;
    assert!(
        !before_activation
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { .. })),
        "{before_activation:?}"
    );
    assert!(matches!(
        h.session
            .steer(&turn, input("goal-check", "continue"))
            .await,
        SteerResult::Accepted
    ));
    let mut events = until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { goal: Some(g) } if g.status == goat2_contracts::ProviderGoalStatus::Active)).await;
    assert!(matches!(
        h.session
            .steer(&turn, input("goal-after-active", "keep going"))
            .await,
        SteerResult::Accepted
    ));
    events.extend(until(&mut h, is_finished).await);
    assert!(events.iter().any(|e| matches!(e, EngineEvent::GoalUpdated { goal: Some(g) } if g.status == goat2_contracts::ProviderGoalStatus::Active)));
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "goal-continuation-message")), "{events:#?}");
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == &turn)
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_pause_and_clear_use_goal_rpcs() {
    for command in ["pause", "clear"] {
        let (mut entries, thread, _) = basic_prefix("thread/started");
        entries.extend(goal_get(3, &thread, goal_obj(&thread, "active")));
        if command == "pause" {
            entries.extend(rpc(
                4,
                "thread/goal/set",
                json!({"threadId": thread, "status": "paused"}),
                json!({"goal": goal_obj(&thread, "paused")}),
            ));
        } else {
            entries.extend(goal_clear(4, &thread));
        }
        let mut h = start_syn("goal-control", entries).await;
        let turn = accepted(start_msg(&h, "goal-input", &format!("/goal {command}")).await);
        let events = until(&mut h, is_finished).await;
        assert!(
            matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == &turn)
        );
        finish(h).await;
    }
}

fn turn_interrupt(id: u64, thread: &str, turn: &str) -> Vec<Entry> {
    rpc(
        id,
        "turn/interrupt",
        json!({"threadId": thread, "turnId": turn}),
        json!({}),
    )
    .into()
}

/// turn/steer a start sends into a running turn it adopts (input text "hi").
fn adopting_steer(rpc: u64, thread: &str, turn: &str, input_id: &str) -> Entry {
    expect(json!({"id": rpc, "method": "turn/steer", "params": {
        "threadId": thread, "expectedTurnId": turn, "clientUserMessageId": input_id,
        "input": [{"type": "text", "text": "hi", "text_elements": []}]}}))
}

fn steer_taken(rpc: u64, turn: &str) -> Entry {
    emit(json!({"id": rpc, "result": {"turnId": turn}}))
}

/// A frame that reaches the host as its own event (ProviderUsage), so a test knows Codex's
/// earlier frames were handled (frames are handled in order) without sleeping. While a start is
/// unanswered its turn's frames wait for the answer and the marker, which names no turn, does not.
fn marker(percent: u32) -> Entry {
    emit(
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
        "limitId": "codex", "planType": "pro",
        "primary": {"usedPercent": percent, "resetsAt": 1795953600, "windowDurationMins": 300}}}}),
    )
}

fn is_marker(e: &EngineEvent) -> bool {
    matches!(e, EngineEvent::ProviderUsage { .. })
}

async fn until_marker(h: &mut EngineHandle) -> Vec<EngineEvent> {
    until(h, is_marker).await
}

/// A start the driver sends into the running foreign turn and that adopts it.
async fn adopted_start(h: &mut EngineHandle, id: &str) {
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session
            .start_turn(input(id, "hi"), &settings(RuntimeMode::ApprovalRequired)),
    )
    .await
    .expect("the start settles instead of waiting forever");
    assert_eq!(accepted(result), "foreign-turn");
    let events = until(h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnStarted { run_id, turn }) if run_id.as_str() == "run-1" && turn.id == "foreign-turn"),
        "{events:#?}"
    );
}

fn turn_ids(events: &[EngineEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TurnStarted { turn, .. } => Some(("started".into(), turn.id.clone())),
            EngineEvent::ItemCompleted { turn_id, item, .. } => {
                Some((format!("item {}", item.id.as_str()), turn_id.clone()))
            }
            EngineEvent::TurnFinished { turn_id, outcome } => {
                Some((format!("finished {outcome:?}"), turn_id.clone()))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn start_onto_an_unowned_turn_steers_into_it_and_adopts_it() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        agent_message(&thread, "foreign-turn", "msg-before", "unseen"),
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        steer_taken(3, "foreign-turn"),
        agent_message(&thread, "foreign-turn", "msg-after", "seen"),
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "completed"),
    ]);
    let mut h = start_syn("unowned-adopted", entries).await;
    until_marker(&mut h).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "foreign-turn"
    );
    let events = until(&mut h, is_finished).await;
    assert_eq!(
        turn_ids(&events),
        [
            ("started".to_string(), "foreign-turn".to_string()),
            ("item msg-after".into(), "foreign-turn".into()),
            ("finished Done".into(), "foreign-turn".into()),
        ],
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn an_adopted_turn_stops_through_the_normal_interrupt() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        steer_taken(3, "foreign-turn"),
    ]);
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "interrupted"),
    ]);
    let mut h = start_syn("unowned-adopted-stopped", entries).await;
    until_marker(&mut h).await;
    adopted_start(&mut h, "goat-input-1").await;
    h.session.interrupt("foreign-turn").await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Interrupted }) if turn_id == "foreign-turn")
    );
    finish(h).await;
}

#[tokio::test]
async fn a_refused_adopting_steer_waits_for_that_turn_and_then_starts() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    let template = basic_turn_start_template(&thread);
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        err(3, -32600, "turn is compacting"),
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "completed"),
    ]);
    entries.extend(later_turn(&template, 5, &thread, "own-turn"));
    let mut h = start_syn("unowned-refused-waits", entries).await;
    until_marker(&mut h).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "own-turn"
    );
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

#[tokio::test]
async fn a_stop_while_a_start_waits_behind_a_refused_steer_interrupts_that_turn() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        err(3, -32600, "turn is compacting"),
        marker(2),
    ]);
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "interrupted"),
        marker(3),
    ]);
    let mut h = start_syn("unowned-refused-stopped", entries).await;
    until_marker(&mut h).await;
    let result = interrupt_on_marker(&mut h, "goat-input-1", "hi").await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn a_turn_that_ends_while_the_adopting_steer_is_out_still_ends_the_run() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        agent_message(&thread, "foreign-turn", "msg-after", "seen"),
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "completed"),
        steer_taken(3, "foreign-turn"),
    ]);
    let mut h = start(
        &synthetic("unowned-ends-during-steer", entries),
        RuntimeMode::ApprovalRequired,
        None,
        realtime,
    )
    .await;
    until_marker(&mut h).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "foreign-turn"
    );
    let events = until(&mut h, is_finished).await;
    assert_eq!(
        turn_ids(&events),
        [
            ("started".to_string(), "foreign-turn".to_string()),
            ("item msg-after".into(), "foreign-turn".into()),
            ("finished Done".into(), "foreign-turn".into()),
        ],
        "{events:#?}"
    );
    finish(h).await;
}

/// The recorded basic turn, up to its turn/started, with the goal set active first.
fn goal_turn_prefix() -> (Vec<Entry>, String, String) {
    let (mut entries, thread, turn) = basic_prefix("turn/started");
    entries.push(goal_updated(&thread, "active"));
    (entries, thread, turn)
}

async fn started_goal_turn(h: &mut EngineHandle) -> String {
    start_basic(h).await
}

#[tokio::test]
async fn a_goal_continuation_turn_joins_the_run_under_its_turn_id() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.extend([
        agent_message(&thread, &turn, "msg-1", "first"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(foreign_started(&thread, "goal-turn-2"));
    entries.extend([
        agent_message(&thread, "goal-turn-2", "msg-2", "second"),
        expect(json!({"id": 5, "method": "turn/steer", "params": {
            "threadId": thread, "expectedTurnId": "goal-turn-2", "clientUserMessageId": "goat-input-2",
            "input": [{"type": "text", "text": "more", "text_elements": []}]}})),
        steer_taken(5, "goal-turn-2"),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "goal-turn-2", "completed"),
    ]);
    let mut h = start_syn("goal-continuation", entries).await;
    let run_turn = started_goal_turn(&mut h).await;
    assert_eq!(run_turn, turn);
    let mut events = until(
        &mut h,
        |e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "msg-2"),
    )
    .await;
    assert!(matches!(
        h.session
            .steer(&run_turn, input("goat-input-2", "more"))
            .await,
        SteerResult::Accepted
    ));
    events.extend(until(&mut h, is_finished).await);
    assert_eq!(
        turn_ids(&events),
        [
            ("started".to_string(), turn.clone()),
            ("item msg-1".into(), turn.clone()),
            ("item msg-2".into(), turn.clone()),
            ("finished Done".into(), turn),
        ],
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn steer_between_goal_turns_waits_for_the_continuation() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        marker(1),
    ]);
    let mut started = foreign_started(&thread, "goal-turn-2");
    if let Entry::EmitInbound { after_ms, .. } = &mut started[0] {
        *after_ms = Some(600);
    }
    entries.extend(started);
    entries.extend([
        expect(json!({"id": 5, "method": "turn/steer", "params": {
            "threadId": thread, "expectedTurnId": "goal-turn-2", "clientUserMessageId": "goat-input-2",
            "input": [{"type": "text", "text": "more", "text_elements": []}]}})),
        steer_taken(5, "goal-turn-2"),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "goal-turn-2", "completed"),
    ]);
    let mut h = start_syn("goal-steer-between-turns", entries).await;
    let run_turn = started_goal_turn(&mut h).await;
    until_marker(&mut h).await;
    assert!(matches!(
        h.session
            .steer(&run_turn, input("goat-input-2", "more"))
            .await,
        SteerResult::Accepted
    ));
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn a_goal_continuation_that_never_comes_pauses_the_goal_and_ends_the_run() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(goal_pause(5, &thread));
    entries.extend([goal_updated(&thread, "paused"), marker(1)]);
    let mut h = start(
        &synthetic("goal-continuation-expired", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.goal_continuation_grace = Duration::from_millis(300);
        },
    )
    .await;
    let run_turn = started_goal_turn(&mut h).await;
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == run_turn)
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_a_run_with_an_active_goal_pauses_the_goal_before_the_interrupt() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(marker(1));
    entries.extend(goal_pause(5, &thread));
    entries.extend(turn_interrupt(6, &thread, &turn));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "interrupted"),
    ]);
    let mut h = start_syn("goal-stop", entries).await;
    let run_turn = started_goal_turn(&mut h).await;
    until_marker(&mut h).await;
    h.session.interrupt(&run_turn).await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn a_goal_turn_codex_starts_after_a_resume_is_paused_and_stopped_and_the_next_start_runs() {
    let (mut entries, thread) = resume_prefix();
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "goal-turn"));
    entries.extend(goal_pause(50, &thread));
    entries.extend(turn_interrupt(51, &thread, "goal-turn"));
    entries.extend([
        goal_updated(&thread, "paused"),
        thread_idle(&thread),
        turn_completed(&thread, "goal-turn", "interrupted"),
        marker(1),
    ]);
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        52,
        &thread,
        "own-turn",
    ));
    let mut h = start_resume("resume-goal-orphan", entries, &thread).await;
    let before = until_marker(&mut h).await;
    assert!(
        !before.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { .. } | EngineEvent::TurnFinished { .. }
        )),
        "{before:#?}"
    );
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "own-turn"
    );
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

// ---- review round 1 (goat2_codex_orphan_turn): stale listed turns and late children ----

fn basic_turn_start_template(thread: &str) -> Value {
    let mut template = turn_start_template(&load("codex-0.167.0/basic.json"));
    template["params"]["threadId"] = json!(thread);
    template
}

fn stale_listed(id: u64) -> Entry {
    ok(
        id,
        json!({"data": [{"id": "stale-turn", "items": [], "status": "inProgress", "error": null}]}),
    )
}

#[tokio::test]
async fn a_steer_into_a_stale_listed_turn_goes_into_the_turn_codex_names() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        stale_listed(50),
        adopting_steer(51, &thread, "stale-turn", "goat-input-1"),
        err(
            51,
            -32600,
            "expected active turn id stale-turn but found foreign-turn",
        ),
        adopting_steer(52, &thread, "foreign-turn", "goat-input-1"),
        steer_taken(52, "foreign-turn"),
    ]);
    let mut h = start_resume("stale-listed-mismatch", entries, &thread).await;
    adopted_start(&mut h, "goat-input-1").await;
    finish(h).await;
}

#[tokio::test]
async fn a_start_waiting_on_a_turn_that_never_ends_reads_codex_status_and_starts() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        stale_listed(50),
        adopting_steer(51, &thread, "stale-turn", "goat-input-1"),
        err(51, -32600, "no active turn to steer"),
    ]);
    entries.extend(rpc(
        52,
        "thread/read",
        json!({"threadId": thread, "includeTurns": false}),
        json!({"thread": {"id": thread, "status": {"type": "idle"}}}),
    ));
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        53,
        &thread,
        "own-turn",
    ));
    let mut h = start(
        &synthetic("stale-listed-recheck", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |o| {
            o.foreign_turn_recheck = Duration::from_millis(300);
        },
    )
    .await;
    let result = tokio::time::timeout(Duration::from_secs(10), start_msg(&h, "goat-input-1", "hi"))
        .await
        .expect("the start settles instead of waiting forever");
    assert_eq!(accepted(result), "own-turn");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

#[tokio::test]
async fn subagents_of_a_goal_continuation_turn_report_under_the_run_even_after_it_moved_on() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
    ]);
    entries.extend(foreign_started(&thread, "goal-b"));
    entries.extend([
        item_event("item/started", &thread, "goal-b", spawn_call("spawn-1", "inProgress", &thread, &[], json!({}))),
        item_event("item/completed", &thread, "goal-b", spawn_call("spawn-1", "completed", &thread, &["child-1", "child-2"], json!({"child-1": {"status": "pendingInit", "message": null}, "child-2": {"status": "pendingInit", "message": null}}))),
        thread_idle(&thread),
        turn_completed(&thread, "goal-b", "completed"),
    ]);
    entries.extend(foreign_started(&thread, "goal-c"));
    entries.extend([
        child_active("child-1"),
        child_turn_started("child-1", "ct-1"),
        item_event(
            "item/completed",
            "child-1",
            "ct-1",
            json!({"type": "agentMessage", "id": "m1", "text": "one", "phase": "final_answer"}),
        ),
        turn_completed("child-1", "ct-1", "completed"),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "goal-c", "completed"),
        child_active("child-2"),
        child_turn_started("child-2", "ct-2"),
        item_event(
            "item/completed",
            "child-2",
            "ct-2",
            json!({"type": "agentMessage", "id": "m2", "text": "two", "phase": "final_answer"}),
        ),
        turn_completed("child-2", "ct-2", "completed"),
        marker(1),
    ]);
    let mut h = start_syn("goal-continuation-children", entries).await;
    let run_turn = started_goal_turn(&mut h).await;
    let mut events = until(&mut h, is_finished).await;
    events.extend(until_marker(&mut h).await);
    let finished: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TurnFinished { turn_id, .. } => Some(turn_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(finished, std::slice::from_ref(&run_turn), "{events:#?}");
    let items = subagent_items(&events);
    assert!(
        !items.is_empty() && items.iter().all(|(_, origin, _)| *origin == run_turn),
        "{items:#?}"
    );
    let done: Vec<_> = items
        .iter()
        .filter(|(live, _, _)| !live)
        .filter_map(|(_, _, item)| subagent_fields(item).3)
        .collect();
    assert!(done.contains(&"one") && done.contains(&"two"), "{items:#?}");
    assert!(!events.iter().any(
        |e| matches!(e, EngineEvent::SubagentUpdate { turn_id: Some(t), .. } if *t != run_turn)
    ));
    finish(h).await;
}

// ---- review round 2 (goat2_codex_orphan_turn) ----

fn assert_hold_cleared(
    holds: &[(
        goat2_contracts::RunId,
        Option<goat2_contracts::RunStartHold>,
    )],
    run_id: &str,
    reason: goat2_contracts::RunStartHoldReason,
    native_turn: &str,
) {
    assert_eq!(
        holds,
        &[
            (
                goat2_contracts::RunId::new(run_id),
                Some(goat2_contracts::RunStartHold {
                    run_id: goat2_contracts::RunId::new(run_id),
                    reason,
                    native_turn_id: Some(native_turn.into()),
                })
            ),
            (goat2_contracts::RunId::new(run_id), None),
        ]
    );
}

#[tokio::test]
async fn a_start_waiting_on_a_turn_codex_cannot_report_is_declined_after_three_failed_reads() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        stale_listed(50),
        adopting_steer(51, &thread, "stale-turn", "goat-input-1"),
        err(51, -32600, "no active turn to steer"),
    ]);
    for id in 52..55 {
        entries.extend(rpc_err(
            id,
            "thread/read",
            json!({"threadId": thread, "includeTurns": false}),
            -32603,
            "read failed",
        ));
    }
    let mut h = start(
        &synthetic("stale-listed-unreadable", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |o| {
            o.foreign_turn_recheck = Duration::from_millis(100);
        },
    )
    .await;
    let result = tokio::time::timeout(Duration::from_secs(10), start_msg(&h, "goat-input-1", "hi"))
        .await
        .expect("the start settles instead of waiting forever");
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    let mut holds = Vec::new();
    for _ in 0..2 {
        let EngineEvent::StartHoldChanged { run_id, hold } = next(&mut h).await else {
            panic!("expected StartHoldChanged");
        };
        holds.push((run_id, hold));
    }
    assert_hold_cleared(
        &holds,
        "run-1",
        goat2_contracts::RunStartHoldReason::UnownedTurn,
        "stale-turn",
    );
    finish(h).await;
}

#[tokio::test]
async fn a_stop_while_the_adopting_steer_is_out_interrupts_the_turn_codex_names() {
    let (mut entries, thread) = busy_resume_prefix();
    entries.extend([
        turns_list(50, &thread),
        stale_listed(50),
        adopting_steer(51, &thread, "stale-turn", "goat-input-1"),
        marker(1),
        emit_after(json!({"id": 51, "error": {"code": -32600, "message": "expected active turn id stale-turn but found foreign-turn"}}), 1000),
    ]);
    entries.extend(turn_interrupt(52, &thread, "foreign-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "interrupted"),
        marker(2),
    ]);
    let mut h = start(
        &synthetic("stop-during-adopting-mismatch", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        realtime,
    )
    .await;
    let result = interrupt_on_marker(&mut h, "goat-input-1", "hi").await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn start_hold_changed_emits_unowned_turn_and_clears_on_start_and_interrupt() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        err(3, -32600, "turn is compacting"),
    ]);
    entries.extend(rpc(
        4,
        "thread/read",
        json!({"threadId": thread, "includeTurns": false}),
        json!({"thread": {"id": thread, "status": {"type": "active", "activeFlags": []}}}),
    ));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "completed"),
    ]);
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        5,
        &thread,
        "own-turn",
    ));
    let mut h = start(
        &synthetic("start-hold-unowned-clear", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.foreign_turn_recheck = Duration::from_millis(50);
        },
    )
    .await;
    until_marker(&mut h).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "own-turn"
    );
    let before_started = until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    let holds: Vec<_> = before_started
        .iter()
        .filter_map(|e| match e {
            EngineEvent::StartHoldChanged { run_id, hold } => Some((run_id.clone(), hold.clone())),
            _ => None,
        })
        .collect();
    assert_hold_cleared(
        &holds,
        "run-1",
        goat2_contracts::RunStartHoldReason::UnownedTurn,
        "foreign-turn",
    );
    finish(h).await;

    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        err(3, -32600, "turn is compacting"),
    ]);
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "interrupted"),
        marker(2),
    ]);
    let mut h = start_syn("start-hold-interrupt-clear", entries).await;
    until_marker(&mut h).await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let mut seen_holds = Vec::new();
    let (result, ()) = tokio::join!(
        session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            for want_some in [true, false] {
                loop {
                    let ev = tokio::time::timeout(Duration::from_secs(10), events.recv())
                        .await
                        .expect("hold event")
                        .expect("open");
                    if let EngineEvent::StartHoldChanged { run_id, hold } = ev {
                        let matched = hold.is_some() == want_some;
                        seen_holds.push((run_id, hold));
                        if matched {
                            break;
                        }
                    }
                }
                if want_some {
                    session.interrupt("any").await.unwrap();
                }
            }
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    assert_hold_cleared(
        &seen_holds,
        "run-1",
        goat2_contracts::RunStartHoldReason::UnownedTurn,
        "foreign-turn",
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn start_hold_changed_emits_restart_survivor_for_stopped_turn_and_clears() {
    let (mut entries, thread) = resume_prefix();
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "survivor-turn"));
    entries.extend(goal_pause(50, &thread));
    entries.extend(turn_interrupt(51, &thread, "survivor-turn"));
    entries.extend([goal_updated(&thread, "paused"), marker(1)]);
    entries.extend(turn_interrupt(52, &thread, "survivor-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "survivor-turn", "interrupted"),
    ]);
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        53,
        &thread,
        "own-turn",
    ));
    let mut h = start_resume("start-hold-restart-survivor", entries, &thread).await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings_for(RuntimeMode::ApprovalRequired, "run-survivor"),
        )
        .await;
    assert_eq!(accepted(result), "own-turn");
    let before_started = until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    let holds: Vec<_> = before_started
        .iter()
        .filter_map(|e| match e {
            EngineEvent::StartHoldChanged { run_id, hold } => Some((run_id.clone(), hold.clone())),
            _ => None,
        })
        .collect();
    assert_hold_cleared(
        &holds,
        "run-survivor",
        goat2_contracts::RunStartHoldReason::RestartSurvivor,
        "survivor-turn",
    );
    finish(h).await;
}

#[tokio::test]
async fn stop_held_turn_interrupts_only_named_unowned_turn_and_starts_held_message() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.extend([
        marker(1),
        adopting_steer(3, &thread, "foreign-turn", "goat-input-1"),
        err(3, -32600, "turn is compacting"),
    ]);
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "interrupted"),
    ]);
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        5,
        &thread,
        "own-turn",
    ));
    let mut h = start(
        &synthetic("stop-held-turn-starts-held-message", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.foreign_turn_recheck = Duration::from_secs(60);
        },
    )
    .await;
    until_marker(&mut h).await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let mut seen_holds = Vec::new();
    let (result, (wrong_outcome, match_outcome)) = tokio::join!(
        session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            loop {
                let ev = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("hold")
                    .expect("open");
                if let EngineEvent::StartHoldChanged { run_id, hold } = ev {
                    let is_some = hold.is_some();
                    seen_holds.push((run_id, hold));
                    if is_some {
                        break;
                    }
                }
            }
            let wrong = session.stop_held_turn("other-turn").await.unwrap();
            let matched = session.stop_held_turn("foreign-turn").await.unwrap();
            loop {
                match tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("TurnStarted")
                    .expect("open")
                {
                    EngineEvent::StartHoldChanged { run_id, hold } => {
                        seen_holds.push((run_id, hold))
                    }
                    EngineEvent::TurnStarted { .. } => break,
                    _ => {}
                }
            }
            (wrong, matched)
        }
    );
    assert_eq!(wrong_outcome, goat2_contracts::StopHeldTurnOutcome::None);
    assert_eq!(
        match_outcome,
        goat2_contracts::StopHeldTurnOutcome::Stopping
    );
    assert_eq!(accepted(result), "own-turn");
    assert_hold_cleared(
        &seen_holds,
        "run-1",
        goat2_contracts::RunStartHoldReason::UnownedTurn,
        "foreign-turn",
    );
    assert_eq!(
        h.session.stop_held_turn("own-turn").await.unwrap(),
        goat2_contracts::StopHeldTurnOutcome::None
    );
    finish(h).await;
}

// ---- P0-01.8: the memory send gate at the real turn/start (and adopting turn/steer) write ----

/// A scratch folder under ~/.cache/goat2/scratch (AGENTS.md), removed when dropped.
struct GateScratch(std::path::PathBuf);

impl GateScratch {
    fn new(name: &str) -> Self {
        let root = test_home().join(".cache/goat2/scratch/engine-codex-send-gate");
        let dir = root.join(format!(
            "{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for GateScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What happened around a gate, in order: "acquired", "refused", "dropped" (the permit), "wrote
/// <method>" (the transport handed a turn/start or turn/steer to the tap), and the test's own
/// marks.
type GateLog = Arc<std::sync::Mutex<Vec<String>>>;

fn gate_log() -> GateLog {
    Arc::new(std::sync::Mutex::new(Vec::new()))
}

fn logged(log: &GateLog) -> Vec<String> {
    log.lock().unwrap().clone()
}

fn mark(log: &GateLog, what: &str) {
    log.lock().unwrap().push(what.to_string());
}

struct DropMark(GateLog);

impl Drop for DropMark {
    fn drop(&mut self) {
        mark(&self.0, "dropped");
    }
}

/// A gate with a fixed answer whose permit records its drop.
struct RecordingGate {
    allow: bool,
    log: GateLog,
}

#[async_trait::async_trait]
impl goat2_engine_api::SendGate for RecordingGate {
    async fn acquire(&self) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
        mark(&self.log, "acquired");
        if self.allow {
            Ok(goat2_engine_api::SendPermit::new(DropMark(
                self.log.clone(),
            )))
        } else {
            mark(&self.log, "refused");
            Err(goat2_engine_api::SendRefused)
        }
    }
}

fn recording_gate(allow: bool, log: &GateLog) -> Option<Arc<dyn goat2_engine_api::SendGate>> {
    Some(Arc::new(RecordingGate {
        allow,
        log: log.clone(),
    }))
}

/// The host's fence in small (goat2-host-memory send_fence): a gated write holds it shared and
/// is refused once memory is off; a memory pause holds it exclusively, bounded.
struct FenceGate {
    memory_on: Arc<tokio::sync::RwLock<bool>>,
    log: GateLog,
}

struct FencePermit {
    _guard: tokio::sync::OwnedRwLockReadGuard<bool>,
    _mark: DropMark,
}

#[async_trait::async_trait]
impl goat2_engine_api::SendGate for FenceGate {
    async fn acquire(&self) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
        let guard = Arc::clone(&self.memory_on).read_owned().await;
        if !*guard {
            mark(&self.log, "refused");
            return Err(goat2_engine_api::SendRefused);
        }
        mark(&self.log, "acquired");
        Ok(goat2_engine_api::SendPermit::new(FencePermit {
            _guard: guard,
            _mark: DropMark(self.log.clone()),
        }))
    }
}

/// Records turn/start and turn/steer as the transport hands them to its tap.
fn tap_turn_writes(o: &mut CodexEngineOptions, log: &GateLog) {
    let log = log.clone();
    o.tap = Some(Arc::new(move |direction, frame| {
        let method = frame.get("method").and_then(Value::as_str);
        if direction == goat2_engine_codex::transport::Direction::Outbound
            && let Some(method @ ("turn/start" | "turn/steer")) = method
        {
            mark(&log, &format!("wrote {method}"));
        }
    }));
}

/// The fake child appends every line it reads from its stdin to the log file.
fn log_child_stdin(o: &mut CodexEngineOptions, log: &std::path::Path) {
    o.env_set.push((
        "GOAT2_FAKE_CODEX_STDIN_LOG".into(),
        log.as_os_str().to_owned(),
    ));
}

/// The lines the fake child read from its stdin, in order, with their methods.
fn child_read(log: &std::path::Path) -> Vec<(String, Value)> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let frame: Value = serde_json::from_str(l).unwrap();
            let method = frame["method"].as_str().unwrap_or("").to_string();
            (method, frame)
        })
        .collect()
}

fn child_read_methods(log: &std::path::Path, wanted: &str) -> Vec<Value> {
    child_read(log)
        .into_iter()
        .filter(|(method, _)| method == wanted)
        .map(|(_, frame)| frame)
        .collect()
}

/// Bounded poll (10 s) until ready() holds; fails naming what it waited for.
async fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let limit = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            tokio::time::Instant::now() < limit,
            "timed out waiting: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn refused() -> TurnStartResult {
    TurnStartResult::Declined {
        reason: goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN.into(),
    }
}

/// The recorded config/read and its answer, renumbered to rpc id.
fn extra_config_read(recording: &Transcript, rpc: u64) -> (usize, Vec<Entry>) {
    let read = recording
        .entries
        .iter()
        .position(|e| method_of(e) == Some("config/read"))
        .unwrap();
    let mut extra = recording.entries[read..read + 2].to_vec();
    for entry in &mut extra {
        if let Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } = entry {
            frame["id"] = json!(rpc);
        }
    }
    (read, extra)
}

#[tokio::test]
async fn a_refused_gate_writes_no_turn_start_and_a_later_turn_still_runs() {
    // basic.json with one more config/read before the recorded one: the refused start reads the
    // setting, then the later start reads it again before its turn/start.
    let recording = load("codex-0.167.0/basic.json");
    let (read, extra) = extra_config_read(&recording, 900);
    let mut entries = recording.entries.clone();
    entries.splice(read..read, extra);
    let scratch = GateScratch::new("refused");
    let stdin_log = scratch.path("stdin.jsonl");
    let log = gate_log();
    let mut h = start(
        &synthetic("gate-refused-then-allowed", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            log_child_stdin(o, &stdin_log);
            tap_turn_writes(o, &log);
        },
    )
    .await;
    let settings = settings(RuntimeMode::ApprovalRequired);
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn_gated(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings,
            recording_gate(false, &log),
        ),
    )
    .await
    .expect("the refused start settles");
    assert_eq!(result, refused());
    assert_eq!(logged(&log), ["acquired", "refused"]);
    // The same input again (the host requeues it), allowed this time: it runs normally.
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn_gated(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings,
            recording_gate(true, &log),
        ),
    )
    .await
    .expect("the allowed start settles");
    accepted(result);
    until(&mut h, is_finished).await;
    // What the child really read: the session's route read, two setting reads, then one
    // turn/start.
    let read: Vec<String> = child_read(&stdin_log)
        .into_iter()
        .map(|(method, _)| method)
        .filter(|m| matches!(m.as_str(), "config/read" | "turn/start"))
        .collect();
    assert_eq!(
        read,
        ["config/read", "config/read", "config/read", "turn/start"]
    );
    assert_eq!(
        logged(&log),
        [
            "acquired",
            "refused",
            "acquired",
            "wrote turn/start",
            "dropped"
        ]
    );
    finish(h).await;
}

#[tokio::test]
async fn an_allowed_gate_holds_its_permit_across_the_write_and_drops_it_before_the_answer() {
    let scratch = GateScratch::new("allowed");
    let stdin_log = scratch.path("stdin.jsonl");
    let ready = scratch.path("ready");
    let release = scratch.path("release");
    let log = gate_log();
    let mut h = start(
        &load("codex-0.167.0/basic.json"),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            log_child_stdin(o, &stdin_log);
            tap_turn_writes(o, &log);
            o.env_set
                .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), "turn/start".into()));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_READY_PATH".into(),
                ready.clone().into_os_string(),
            ));
            o.env_set.push((
                "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
                release.clone().into_os_string(),
            ));
        },
    )
    .await;
    let settings = settings(RuntimeMode::ApprovalRequired);
    let mut turn = Box::pin(h.session.start_turn_gated(
        input("goat-input-1", "Reply with exactly: GOAT2-OK"),
        &settings,
        recording_gate(true, &log),
    ));
    // The child received turn/start; it answers only once the release marker exists.
    tokio::select! {
        result = &mut turn => panic!("answered before the child got turn/start: {result:?}"),
        _ = wait_until("the child reads turn/start", || ready.exists()) => {}
    }
    assert_eq!(child_read_methods(&stdin_log, "turn/start").len(), 1);
    // The permit is gone while the answer is still held back: it covered the write and its
    // flush, never the wait for the reply.
    tokio::select! {
        result = &mut turn => panic!("answered before release: {result:?}"),
        _ = wait_until("the permit drops before the answer", || logged(&log).iter().any(|e| e == "dropped")) => {}
    }
    assert!(!release.exists());
    assert_eq!(logged(&log), ["acquired", "wrote turn/start", "dropped"]);
    std::fs::write(&release, b"release\n").unwrap();
    accepted(
        tokio::time::timeout(Duration::from_secs(10), turn)
            .await
            .expect("answered after release"),
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn a_refused_gate_keeps_the_adopting_steer_unwritten() {
    // As a_foreign_turn_seen_while_the_setting_is_read_takes_the_start_as_a_steer, with the first
    // start refused at the steer's write and the second allowed.
    let scratch = GateScratch::new("adopting");
    let stdin_log = scratch.path("stdin.jsonl");
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("config/read"));
    let read_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}}})));
    entries.push(emit(json!({"id": read_id, "result": {"config": {}}})));
    entries.push(adopting_steer(60, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(60, "foreign-turn"));
    let log = gate_log();
    let mut h = start(
        &synthetic("gate-adopting-steer", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            log_child_stdin(o, &stdin_log);
            tap_turn_writes(o, &log);
        },
    )
    .await;
    let settings = settings(RuntimeMode::ApprovalRequired);
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn_gated(
            input("goat-input-1", "hi"),
            &settings,
            recording_gate(false, &log),
        ),
    )
    .await
    .expect("the refused start settles");
    assert_eq!(result, refused());
    assert_eq!(logged(&log), ["acquired", "refused"]);
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn_gated(
            input("goat-input-1", "hi"),
            &settings,
            recording_gate(true, &log),
        ),
    )
    .await
    .expect("the allowed start settles");
    assert_eq!(accepted(result), "foreign-turn");
    let events = until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnStarted { turn, .. }) if turn.id == "foreign-turn"),
        "{events:#?}"
    );
    assert_eq!(child_read_methods(&stdin_log, "turn/steer").len(), 1);
    assert!(child_read_methods(&stdin_log, "turn/start").is_empty());
    assert_eq!(
        logged(&log),
        [
            "acquired",
            "refused",
            "acquired",
            "wrote turn/steer",
            "dropped"
        ]
    );
    finish(h).await;
}

#[tokio::test]
async fn a_memory_pause_waits_for_a_slow_gated_write_then_refuses_the_next_turn() {
    let scratch = GateScratch::new("slow-write");
    let stdin_log = scratch.path("stdin.jsonl");
    let holding = scratch.path("holding");
    let release = scratch.path("release");
    // A turn/start far larger than a pipe's buffer: while the child does not read, its write
    // blocks with the permit held.
    let big = "x".repeat(1 << 20);
    let mut t = load("codex-0.167.0/basic.json");
    for entry in &mut t.entries {
        if let Entry::ExpectOutbound {
            frame, wildcards, ..
        } = entry
            && frame["method"] == "turn/start"
        {
            wildcards.push("/params/input".into());
        }
    }
    // The next start reads the setting, then is refused at its turn/start.
    let (_, again) = extra_config_read(&t, 901);
    t.entries.extend(again);
    let log = gate_log();
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        log_child_stdin(o, &stdin_log);
        tap_turn_writes(o, &log);
        o.env_set.push((
            "GOAT2_FAKE_CODEX_HOLD_BEFORE_METHOD".into(),
            "turn/start".into(),
        ));
        o.env_set.push((
            "GOAT2_FAKE_CODEX_HOLD_PATH".into(),
            holding.clone().into_os_string(),
        ));
        o.env_set.push((
            "GOAT2_FAKE_CODEX_HOLD_RELEASE_PATH".into(),
            release.clone().into_os_string(),
        ));
    })
    .await;
    let memory_on = Arc::new(tokio::sync::RwLock::new(true));
    let gate: Arc<dyn goat2_engine_api::SendGate> = Arc::new(FenceGate {
        memory_on: Arc::clone(&memory_on),
        log: log.clone(),
    });
    let settings = settings(RuntimeMode::ApprovalRequired);
    let mut turn = Box::pin(h.session.start_turn_gated(
        input("goat-input-1", &big),
        &settings,
        Some(Arc::clone(&gate)),
    ));
    // The child stopped reading before turn/start, and the writer holds the permit.
    tokio::select! {
        result = &mut turn => panic!("answered while the child does not read: {result:?}"),
        _ = wait_until("the child holds and the writer has its permit", || holding.exists() && logged(&log).iter().any(|e| e == "acquired")) => {}
    }
    // Memory off (the exclusive side, bounded like SEND_FENCE_PAUSE_BOUND) while the write is
    // stuck in the pipe.
    let pause_log = log.clone();
    let pause_fence = Arc::clone(&memory_on);
    let pause = tokio::spawn(async move {
        mark(&pause_log, "pause requested");
        let mut on = tokio::time::timeout(Duration::from_secs(10), pause_fence.write_owned())
            .await
            .expect("the pause gets the fence once the write ends (no deadlock)");
        *on = false;
        mark(&pause_log, "paused");
    });
    tokio::select! {
        result = &mut turn => panic!("answered while the child does not read: {result:?}"),
        _ = wait_until("the pause is requested", || logged(&log).iter().any(|e| e == "pause requested")) => {}
    }
    assert!(!logged(&log).iter().any(|e| e == "paused"));
    std::fs::write(&release, b"release\n").unwrap();
    let (result, paused) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(10), &mut turn),
        tokio::time::timeout(Duration::from_secs(10), pause)
    );
    paused.expect("the pause ends in time").unwrap();
    accepted(result.expect("the admitted turn is answered"));
    drop(turn);
    // The write admitted before the pause finished first; the pause waited for its permit.
    assert_eq!(
        logged(&log),
        [
            "acquired",
            "wrote turn/start",
            "pause requested",
            "dropped",
            "paused"
        ]
    );
    until(&mut h, is_finished).await;
    let starts = child_read_methods(&stdin_log, "turn/start");
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0]["params"]["input"][0]["text"]
            .as_str()
            .map(str::len),
        Some(big.len())
    );
    // Memory is off now: the next turn's write is refused and no turn/start reaches the child.
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session
            .start_turn_gated(input("goat-input-2", "again"), &settings, Some(gate)),
    )
    .await
    .expect("the refused start settles");
    assert_eq!(result, refused());
    assert_eq!(child_read_methods(&stdin_log, "turn/start").len(), 1);
    // The session's route read and one setting read per start.
    assert_eq!(child_read_methods(&stdin_log, "config/read").len(), 3);
    finish(h).await;
}

async fn run_recorded_steer(t: &Transcript) -> (String, Vec<EngineEvent>) {
    let mut h = start(t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(
                input(
                    "goat-input-1",
                    "Run the shell command `sleep 6` exactly once, then reply with exactly: DONE",
                ),
                &settings(RuntimeMode::AutoAcceptEdits),
            )
            .await,
    );
    assert_eq!(
        h.session
            .steer(
                &turn,
                input(
                    "goat-input-2",
                    "After that, reply with exactly: DONE STEERED"
                )
            )
            .await,
        SteerResult::Accepted
    );
    let events = until(&mut h, is_finished).await;
    finish(h).await;
    (turn, events)
}

fn steer_ids(events: &[EngineEvent], turn: &str, want_completed: bool) -> Vec<Vec<InputId>> {
    events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status,
            } if turn_id == turn && matches!(status, SteerStatus::Completed) == want_completed => {
                Some(input_ids.clone())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn accepted_steer_emits_steer_updated_completed_on_user_message_item() {
    let t = load("codex-0.167.0/steer.json");
    let (turn, events) = run_recorded_steer(&t).await;
    assert_eq!(
        steer_ids(&events, &turn, true),
        vec![vec![InputId::new("goat-input-2")]],
        "{events:?}"
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));

    let (thread, recorded_turn_id) = (recorded_thread(&t), recorded_turn(&t));
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_rpc_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].as_u64().unwrap(),
        _ => unreachable!(),
    };
    entries.push(ok(steer_rpc_id, json!({"turnId": recorded_turn_id})));
    entries.push(emit_after(json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": recorded_turn_id, "items": [], "status": "completed", "error": null}}}), 50));
    let (turn, events) = run_recorded_steer(&synthetic("steer-unread-codex", entries)).await;
    assert!(steer_ids(&events, &turn, true).is_empty(), "{events:?}");
    assert_eq!(
        steer_ids(&events, &turn, false),
        vec![vec![InputId::new("goat-input-2")]],
        "{events:?}"
    );
}

#[tokio::test]
async fn turn_completed_racing_in_flight_steer_defers_turn_finished_until_steer_answered() {
    let t = load("codex-0.167.0/steer.json");
    let (thread, recorded_turn_id) = (recorded_thread(&t), recorded_turn(&t));
    let prefix = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_rpc_id = match prefix.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].as_u64().unwrap(),
        _ => unreachable!(),
    };
    for consumed in [false, true] {
        let mut entries = prefix.clone();
        if consumed {
            entries.push(emit(json!({"method": "item/completed", "params": {
                "threadId": thread, "turnId": recorded_turn_id,
                "item": {"type": "userMessage", "id": "u-2", "clientId": "goat-input-2",
                    "content": [{"type": "text", "text": "After that, reply with exactly: DONE STEERED"}]}}})));
        }
        entries.extend([
            turn_completed(&thread, &recorded_turn_id, "completed"),
            emit_after(
                json!({"id": steer_rpc_id, "result": {"turnId": recorded_turn_id}}),
                50,
            ),
        ]);
        let (turn, events) = run_recorded_steer(&synthetic("steer-race-codex", entries)).await;
        assert_eq!(
            steer_ids(&events, &turn, consumed),
            vec![vec![InputId::new("goat-input-2")]],
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn direct_goal_control_resume_activates_without_turn_start_and_adopts_codex_goal_turn() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(rpc(
        3,
        "thread/goal/set",
        json!({"threadId": thread, "origin": "user", "status": "active"}),
        json!({"goal": goal_obj(&thread, "active")}),
    ));
    entries.extend([
        goal_updated(&thread, "active"),
        emit_after(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-goal-turn-1", "items": [], "status": "inProgress", "error": null}}}), 50),
        agent_message(&thread, "codex-goal-turn-1", "msg-1", "Resumed work."),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "codex-goal-turn-1", "completed"),
    ]);
    let mut h = start_syn("direct-goal-resume", entries).await;
    let run_id = goat2_contracts::RunId::new("run-goal-resume-1");
    let outcome = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(run_id.clone()),
        )
        .await
        .expect("direct goal resume");
    assert!(!outcome.cleared);
    assert!(matches!(
        outcome.goal.as_ref().map(|g| &g.status),
        Some(
            goat2_contracts::ProviderGoalStatus::Active
                | goat2_contracts::ProviderGoalStatus::Complete
        )
    ));
    let host_turn = outcome.resumed_turn_id.expect("resumed_turn_id");
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::TurnStarted { run_id: r, turn } if *r == run_id && turn.id == host_turn)));
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { turn_id, item, .. } if *turn_id == host_turn && matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "Resumed work."))));
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == host_turn)
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_control_pause_and_clear_call_goal_rpcs_without_synthetic_assistant_turns() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend([goal_updated(&thread, "active"), marker(1)]);
    entries.extend(goal_pause(3, &thread));
    entries.extend(rpc(
        4,
        "thread/goal/clear",
        json!({"threadId": thread, "origin": "user"}),
        json!({"cleared": true}),
    ));
    entries.push(marker(2));
    let mut h = start_syn("direct-goal-pause-clear", entries).await;
    until_marker(&mut h).await;
    let paused = h
        .session
        .goal_control(goat2_contracts::GoalControlAction::Pause, None)
        .await
        .expect("direct pause");
    assert!(
        !paused.cleared
            && paused.resumed_turn_id.is_none()
            && paused.goal.as_ref().map(|g| g.status.clone())
                == Some(goat2_contracts::ProviderGoalStatus::Paused)
    );
    let cleared = h
        .session
        .goal_control(goat2_contracts::GoalControlAction::Clear, None)
        .await
        .expect("direct clear");
    assert!(cleared.cleared && cleared.goal.is_none() && cleared.resumed_turn_id.is_none());
    let mut events = until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    let marker_2 = |e: &EngineEvent| matches!(e, EngineEvent::ProviderUsage { usage } if usage.windows.iter().any(|w| w.used_percent == 2.0));
    if !events.iter().any(marker_2) {
        events.extend(until(&mut h, marker_2).await);
    }
    assert!(
        !events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { .. }
                | EngineEvent::ItemCompleted { .. }
                | EngineEvent::TurnFinished { .. }
        )),
        "{events:#?}"
    );
    assert!(events.iter().any(|e| matches!(e, EngineEvent::GoalUpdated { goal: Some(g) } if g.status == goat2_contracts::ProviderGoalStatus::Paused)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { goal: None }))
    );
    finish(h).await;
}

#[tokio::test]
async fn stopping_active_goal_turn_bounds_pause_to_500ms_then_sends_turn_interrupt() {
    // ChatGPT.app parity: when thread/goal/set paused stalls, interrupt proceeds after ~500 ms
    // instead of waiting 10 s.
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(marker(1));
    // Expect thread/goal/set paused with origin:"user", but intentionally do NOT reply to id 5!
    entries.push(expect(
        json!({"id": 5, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}}),
    ));
    entries.extend(turn_interrupt(6, &thread, &turn));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));

    let mut h = start(
        &synthetic("goal-stop-pause-timeout", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let run_turn = started_goal_turn(&mut h).await;
    until_marker(&mut h).await;
    let started = std::time::Instant::now();
    h.session.interrupt(&run_turn).await.unwrap();
    let events = tokio::time::timeout(Duration::from_secs(4), until(&mut h, is_finished))
        .await
        .expect("interrupt must not hang past the 500 ms pause bound");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(450) && elapsed < Duration::from_secs(4),
        "expected ~500 ms pause timeout before interrupt, got {elapsed:?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Interrupted,
                ..
            })
        ),
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_resume_reports_a_turn_adopted_in_the_drain_even_when_the_goal_answers_paused()
{
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend([
        expect(json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}})),
        emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-adopted-1", "items": [], "status": "inProgress", "error": null}}})),
        emit_after(json!({"id": 3, "result": {"goal": goal_obj(&thread, "paused")}}), 30),
        turn_completed(&thread, "codex-adopted-1", "completed"),
    ]);
    let mut h = start_syn("direct-goal-resume-adopted-paused", entries).await;
    let run = goat2_contracts::RunId::new("run-goal-adopted-paused");
    let resumed = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(run.clone()),
        )
        .await
        .expect("resume")
        .resumed_turn_id
        .expect("adopted turn");
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::TurnStarted { run_id, turn } if run_id == &run && turn.id == resumed)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::TurnFinished { turn_id, .. } if turn_id == &resumed))
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_control_resume_preserves_drained_non_active_goal_without_wedging_run() {
    let (prefix, thread, _) = basic_prefix("thread/started");
    let mut entries = prefix.clone();
    entries.extend([
        expect(json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}})),
        goal_updated(&thread, "paused"),
        emit_after(json!({"id": 3, "result": {"goal": goal_obj(&thread, "active")}}), 30),
    ]);
    let mut h = start_syn("direct-goal-resume-drained-paused", entries).await;
    let outcome = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(goat2_contracts::RunId::new("run-goal-drained-paused")),
        )
        .await
        .expect("resume");
    assert_eq!(outcome.resumed_turn_id, None);
    assert_eq!(
        outcome.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );
    let events = until(&mut h, |e| matches!(e, EngineEvent::GoalUpdated { goal: Some(g) } if g.status == goat2_contracts::ProviderGoalStatus::Paused)).await;
    assert!(!events.iter().any(|e| matches!(
        e,
        EngineEvent::TurnStarted { .. } | EngineEvent::TurnFinished { .. }
    )));
    finish(h).await;

    let mut fast_entries = prefix;
    fast_entries.extend([
        expect(json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}})),
        goal_updated(&thread, "active"),
        emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-fast-goal-1", "items": [], "status": "inProgress", "error": null}}})),
        agent_message(&thread, "codex-fast-goal-1", "msg-fast-1", "Fast goal finished."),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, "codex-fast-goal-1", "completed"),
        emit_after(json!({"id": 3, "result": {"goal": goal_obj(&thread, "active")}}), 40),
    ]);
    let mut h = start_syn("direct-goal-resume-fast-settled", fast_entries).await;
    let run_id = goat2_contracts::RunId::new("run-goal-fast-settled");
    let outcome = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(run_id.clone()),
        )
        .await
        .expect("fast-settled resume");
    assert_eq!(
        outcome.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Complete)
    );
    let host_turn = outcome.resumed_turn_id.expect("fast-settled turn");
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::TurnStarted { run_id: r, turn } if *r == run_id && turn.id == host_turn)));
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == host_turn)
    );
    finish(h).await;
}

#[tokio::test]
async fn usage_limit_failed_turn_emits_usage_limited_with_reset_at_before_turn_finished() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let (turn_id, thread_id) = (recorded_turn(&t), recorded_thread(&t));
    entries.insert(complete_pos, emit(json!({"method": "account/rateLimits/updated", "params": {
        "rateLimits": {"primary": {"usedPercent": 100.0, "windowDurationMins": 300, "resetsAt": 1_900_000_000_i64}, "secondary": null}}})));
    entries[complete_pos + 1] = emit(
        json!({"method": "turn/completed", "params": {"threadId": thread_id,
        "turn": {"id": turn_id, "items": [], "status": "failed",
            "error": {"message": "You have reached your Codex usage limit.", "codexErrorInfo": "usageLimitExceeded"}}}}),
    );
    let mut h = start_syn("usage-limit-failed", entries).await;
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    let ul_pos = events.iter().position(|e| matches!(e, EngineEvent::UsageLimited { turn_id: Some(t), message, reset_at: Some(r) } if *t == turn_id && message.contains("usage limit") && r.ends_with('Z'))).unwrap_or_else(|| panic!("{events:#?}"));
    let fin_pos = events
        .iter()
        .position(|e| {
            matches!(
                e,
                EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Failed { .. },
                    ..
                }
            )
        })
        .expect("TurnFinished(Failed)");
    assert!(ul_pos < fin_pos);
    finish(h).await;
}

async fn failed_turn_events(name: &str, retries: Vec<Value>, error: Value) -> Vec<EngineEvent> {
    failed_turn_events_in(name, retries, error, None).await
}

async fn failed_turn_events_in(
    name: &str,
    retries: Vec<Value>,
    error: Value,
    instance_tz: Option<&str>,
) -> Vec<EngineEvent> {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let (turn_id, thread_id) = (recorded_turn(&t), recorded_thread(&t));
    entries[complete_pos] = emit(json!({"method": "turn/completed", "params": {
        "threadId": thread_id, "turn": {"id": turn_id, "items": [], "status": "failed", "error": error}}}));
    for retry in retries.into_iter().rev() {
        entries.insert(
            complete_pos,
            emit(json!({"method": "error", "params": {
            "threadId": thread_id, "turnId": turn_id, "willRetry": true, "error": retry}})),
        );
    }
    let instance = instance_tz.map(|tz| {
        let mut target = default_target("codex");
        target.launch = Some(goat2_engine_api::LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: [("TZ".to_owned(), tz.to_owned())].into_iter().collect(),
        });
        target
    });
    let mut h = CodexEngineFactory::new(options(&synthetic(name, entries)))
        .start(spec(RuntimeMode::ApprovalRequired, None).with_instance(instance))
        .await
        .expect("start against the fake codex");
    start_basic(&h).await;
    let events = until(&mut h, is_finished).await;
    finish(h).await;
    events
}

/// goat-si/goat#5084: a rate limit (`rateLimitExceeded`, any HTTP 429, a 429 retry exhaustion)
/// is never a usage limit: Codex's retries show as provider-error retries and the failed turn
/// fails like any other, with no `UsageLimited` (so the host opens no usage-limit request).
#[tokio::test]
async fn a_rate_limit_is_never_reported_as_a_usage_limit() {
    let rate_limited = json!({
        "message": "Reconnecting... 1/5",
        "additionalDetails": "Rate limit reached. Please try again in 6.48s.",
        "codexErrorInfo": "rateLimitExceeded"
    });
    let http_429 = json!({
        "message": "Reconnecting... 2/5",
        "codexErrorInfo": {"responseStreamConnectionFailed": {"httpStatusCode": 429}}
    });
    for (name, retries, terminal) in [
        (
            "rate-limit-terminal",
            vec![],
            json!({"message": "rate_limit_exceeded", "codexErrorInfo": "rateLimitExceeded"}),
        ),
        (
            "rate-limit-exhausted-429",
            vec![rate_limited.clone(), http_429.clone()],
            json!({
                "message": "exceeded retry limit, last status: 429 Too Many Requests",
                "codexErrorInfo": {"responseTooManyFailedAttempts": {"httpStatusCode": 429}}
            }),
        ),
        (
            "rate-limit-http-429",
            vec![http_429.clone()],
            json!({
                "message": "unexpected status 429 Too Many Requests",
                "codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 429}}
            }),
        ),
    ] {
        let expected_retries = retries.len();
        let events = failed_turn_events(name, retries, terminal).await;
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, EngineEvent::UsageLimited { .. })),
            "{name}: {events:#?}"
        );
        let retries: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ProviderRetry { failure, retry, .. } => {
                    Some((failure.class.clone(), retry.retry_delay_ms))
                }
                _ => None,
            })
            .collect();
        assert_eq!(retries.len(), expected_retries, "{name}");
        assert!(
            retries
                .iter()
                .all(|(class, _)| *class == goat2_contracts::ProviderFailureClass::ProviderError),
            "{name}: {retries:?}"
        );
        if expected_retries == 2 {
            assert_eq!(retries[0].1, Some(6_480), "{name}: the wait the text names");
        }
        assert!(
            matches!(
                events.last(),
                Some(EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Failed { .. },
                    ..
                })
            ),
            "{name}: {events:#?}"
        );
    }
}

/// goat-si/goat#5084: with no rate-limit snapshot (a proxy stripped it), a usage limit takes its
/// reset from the time Codex writes into its error text, on the retry and on the failed turn,
/// read in the zone the provider instance's launch gives the Codex process.
#[tokio::test]
async fn a_usage_limit_without_a_snapshot_takes_its_reset_from_the_error_text() {
    let text = "You've hit your usage limit. Try again at Dec 1st, 2030 12:05 AM.";
    let events = failed_turn_events_in(
        "usage-limit-text-reset",
        vec![json!({
            "message": "Reconnecting... 1/5",
            "additionalDetails": text,
            "codexErrorInfo": "usageLimitExceeded"
        })],
        json!({"message": text, "codexErrorInfo": "usageLimitExceeded"}),
        Some("Asia/Dhaka"),
    )
    .await;
    let resets: Vec<Option<String>> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::UsageLimited { reset_at, .. } => Some(reset_at.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(resets.len(), 2, "{events:#?}");
    for reset in &resets {
        // 12:05 AM on Dec 1st in Dhaka (UTC+6), plus the minute Codex drops.
        assert_eq!(reset.as_deref(), Some("2030-11-30T18:06:00.000Z"));
    }
    let retry_reset = events.iter().find_map(|e| match e {
        EngineEvent::ProviderRetry { failure, .. } => Some(failure.reset_at.clone()),
        _ => None,
    });
    assert_eq!(retry_reset, Some(Some(resets[0].clone())));
}

#[tokio::test]
async fn new_thread_prewarm_is_single_use_and_never_resumes() {
    let recording = load("codex-0.167.0/basic.json");
    let mut opts = options(&recording);
    let starts = std::path::PathBuf::from(&opts.env_set[0].1).with_extension("starts");
    opts.env_set.push((
        "GOAT2_FAKE_CODEX_STARTS".into(),
        starts.clone().into_os_string(),
    ));
    let factory = CodexEngineFactory::new(opts);
    let new = spec(RuntimeMode::ApprovalRequired, None);
    assert!(
        factory
            .prewarm_new_thread(&spec(RuntimeMode::ApprovalRequired, Some("old")))
            .is_none()
    );
    let warm = factory
        .prewarm_new_thread(&new)
        .expect("new thread should prewarm");
    assert!(
        factory.prewarm_new_thread(&new).is_none(),
        "pool must be bounded"
    );
    let session = warm.start(new).await.expect("start with warm process");
    let started = std::fs::read_to_string(&starts).unwrap();
    assert_eq!(
        started.lines().count(),
        1,
        "warm start should not spawn twice"
    );
    #[cfg(unix)]
    assert_eq!(
        session.session.process_group_id(),
        Some(started.trim().parse().unwrap())
    );
    finish(session).await;
    std::fs::remove_file(starts).unwrap();
}

#[path = "engine/persistence.rs"]
mod persistence;

#[path = "engine/steer_and_archive.rs"]
mod steer_and_archive;

#[cfg(unix)]
#[tokio::test]
async fn broken_path_shim_falls_back_before_initialize_even_if_version_works() {
    let scratch = GateScratch::new("path-fallback");
    let first = scratch.path("first");
    let second = scratch.path("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    test_script::write_script(
        &first.join("codex"),
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo 'codex-cli 0.178.0'; exit 0; fi
echo 'Error: Missing optional dependency @openai/codex-darwin-arm64' >&2
echo 'Node.js v26.12.1' >&2
exit 1
"#,
    );
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-fake-codex"), second.join("codex"))
        .unwrap();
    let transcript = load("codex-0.167.0/basic.json");
    let handle = start(&transcript, RuntimeMode::ApprovalRequired, None, |o| {
        o.program = "codex".into();
        o.env_set.push((
            "PATH".into(),
            std::env::join_paths([first, second]).unwrap(),
        ));
    })
    .await;
    assert_eq!(handle.engine_ref.id, recorded_thread(&transcript));
    finish(handle).await;
}

#[path = "engine/session_fidelity.rs"]
mod session_fidelity;

#[cfg(unix)]
#[path = "engine/native_skills.rs"]
mod native_skills;

#[path = "engine/regressions.rs"]
mod regressions;
