//! The driver (goat2-engine-api implementation) against goat2-fake-codex replaying recordings
//! made through the driver itself, plus synthetic variants built from them.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ApprovalDecision, ContentStreamKind, EngineConfig, EngineDriver, EngineItemLocator, EngineRef,
    InputId, ModelSelection, ProviderFailureClass, ProviderInstanceId, RequestKind, RequestOutcome,
    RuntimeMode, ThreadId, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, RequestAnswer, SessionSpec,
    SteerResult, SteerStatus, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::transport::TransportConfig;
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, write_temp};

/// The user's home for scratch folders: `HOME`, then `USERPROFILE` (Windows usually has no
/// `HOME`), the order goat2-host-service `config::home_dir` uses.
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
async fn gated_turn_waits_for_permission_and_refuses_without_a_write() {
    let recording = load("codex-0.167.0/basic.json");
    let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = Arc::clone(&frames);
    let h = start(&recording, RuntimeMode::ApprovalRequired, None, |o| {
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
        allow: false,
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
        assert_eq!(
            turn.await,
            TurnStartResult::Declined {
                reason: goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN.into()
            }
        );
    }
    assert!(
        !frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f["method"] == "turn/start")
    );
    finish(h).await;
}

#[tokio::test]
async fn gated_turn_writes_after_permission() {
    let recording = load("codex-0.167.0/basic.json");
    let mut h = start(&recording, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let gate = Arc::new(HeldGate {
        entered: Default::default(),
        release: Default::default(),
        allow: true,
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
        gate.release.notify_one();
        accepted(turn.await);
    }
    until(&mut h, is_finished).await;
    finish(h).await;
}

const MODEL: &str = "gpt-6-luna";

fn selection() -> ModelSelection {
    serde_json::from_value(json!({"instanceId": "codex", "model": MODEL, "options": [{"id": "reasoningEffort", "value": "low"}]})).unwrap()
}

fn spec(mode: RuntimeMode, resume: Option<&str>) -> SessionSpec {
    SessionSpec {
        resume: resume.map(|id| EngineRef {
            driver: EngineDriver::Codex,
            id: id.into(),
        }),
        ..SessionSpec::new(
            ThreadId::new("goat-thread-1"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("codex"),
                model_selection: selection(),
                runtime_mode: mode,
                cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:3873/mcp".into(),
                bearer_token: "test-token-0123456789abcdef".into(),
            },
        )
    }
}

fn settings(mode: RuntimeMode) -> TurnSettings {
    settings_for(mode, "run-1")
}

fn settings_for(mode: RuntimeMode, run: &str) -> TurnSettings {
    TurnSettings {
        run_id: Some(goat2_contracts::RunId::new(run)),
        ..TurnSettings::new(selection(), mode)
    }
}

/// A message a person typed, as the host hands it over.
fn input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: Some(text.into()),
        authored_range: Some(0..text.len()),
        source_range: Some(0..text.len()),
        native_skills: None,
        kind: goat2_engine_api::classify_input(&goat2_contracts::EngineDriver::Codex, text, false),
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

fn options(transcript: &Transcript) -> CodexEngineOptions {
    let path = write_temp(transcript);
    CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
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

async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
        .await
        .expect("an engine event in time")
        .expect("events open")
}

/// Collect events until `stop` matches (inclusive). Fails on an unexpected Exited.
async fn until(handle: &mut EngineHandle, stop: impl Fn(&EngineEvent) -> bool) -> Vec<EngineEvent> {
    let mut seen = Vec::new();
    loop {
        let event = next(handle).await;
        let done = stop(&event);
        if let EngineEvent::Exited { reason } = &event
            && !done
        {
            panic!("engine exited early: {reason}\nevents so far: {seen:#?}");
        }
        seen.push(event);
        if done {
            return seen;
        }
    }
}

fn is_finished(e: &EngineEvent) -> bool {
    matches!(e, EngineEvent::TurnFinished { .. })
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

fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    }
}

fn entries_until(t: &Transcript, inclusive: impl Fn(&Entry) -> bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for e in &t.entries {
        out.push(e.clone());
        if inclusive(e) {
            return out;
        }
    }
    panic!("marker not found in {}", t.scenario)
}

fn method_of(e: &Entry) -> Option<&str> {
    match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
            frame.get("method").and_then(Value::as_str)
        }
        Entry::RuntimeExit { .. } => None,
    }
}

fn emit(frame: Value) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: None,
    }
}

fn expect(frame: Value) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: Vec::new(),
    }
}

fn synthetic(name: &str, entries: Vec<Entry>) -> Transcript {
    let mut t = Transcript::new(name);
    t.entries = entries;
    t
}

fn recorded_turn(t: &Transcript) -> String {
    t.entries
        .iter()
        .find_map(|e| match e {
            Entry::EmitInbound { frame, .. }
                if frame.get("method") == Some(&json!("turn/started")) =>
            {
                frame
                    .pointer("/params/turn/id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }
            _ => None,
        })
        .unwrap()
}

fn recorded_thread(t: &Transcript) -> String {
    t.entries
        .iter()
        .find_map(|e| match e {
            Entry::EmitInbound { frame, .. } => frame
                .pointer("/result/thread/id")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .unwrap()
}

fn turn_completed(thread: &str, turn: &str, status: &str) -> Entry {
    emit(
        json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "items": [], "status": status, "error": null}}}),
    )
}

fn compact_prefix() -> (Vec<Entry>, String) {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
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
        let mut h = start(
            &synthetic("compact", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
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
async fn compact_refusal_does_not_start_an_ordinary_turn() {
    let (mut entries, _) = compact_prefix();
    entries.push(emit(
        json!({"id":3,"error":{"code":-32600,"message":"compaction refused"}}),
    ));
    let h = start(
        &synthetic("compact-refused", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    assert_eq!(
        h.session
            .start_turn(
                input("compact-input", "/compact"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::Declined {
            reason: "compaction refused".into()
        }
    );
    finish(h).await;
}

#[tokio::test]
async fn compact_with_arguments_is_refused_without_sending_a_turn() {
    let recording = load("codex-0.167.0/basic.json");
    let entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    let h = start(
        &synthetic("compact-extra", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    assert_eq!(
        h.session
            .start_turn(
                input("compact-input", "/compact keep details"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::Declined {
            reason: "Codex compaction does not support additional instructions.".into()
        }
    );
    finish(h).await;
}

#[tokio::test]
async fn compact_with_context_only_is_sent_as_a_normal_turn() {
    let rendered = "/compact\n\n<context>selected tab</context>";
    let mut recording = load("codex-0.167.0/basic.json");
    for entry in &mut recording.entries {
        if let Entry::ExpectOutbound { frame, .. } = entry
            && frame["method"] == "turn/start"
        {
            frame["params"]["input"][0]["text"] = json!(rendered);
        }
    }
    let mut h = start(&recording, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let mut inputs = input("goat-input-1", rendered);
    inputs[0].kind = goat2_engine_api::classify_input(&EngineDriver::Codex, "/compact", true);
    accepted(
        h.session
            .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn compact_with_leading_whitespace_is_sent_as_literal_text() {
    let mut recording = load("codex-0.167.0/basic.json");
    for entry in &mut recording.entries {
        if let Entry::ExpectOutbound { frame, .. } = entry
            && frame["method"] == "turn/start"
        {
            frame["params"]["input"][0]["text"] = json!("  /compact");
        }
    }
    let mut h = start(&recording, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let _ = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "  /compact"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn compact_stop_interrupts_its_owned_native_turn() {
    let (mut entries, thread) = compact_prefix();
    entries.push(emit(json!({"id":3,"result":{}})));
    entries.push(compact_started(&thread));
    entries.push(expect(json!({"id":4,"method":"turn/interrupt","params":{"threadId":thread,"turnId":"compact-turn"}})));
    entries.push(emit(json!({"id":4,"result":{}})));
    entries.push(turn_completed(&thread, "compact-turn", "interrupted"));
    let mut h = start(
        &synthetic("compact-stop", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let turn = accepted(
        h.session
            .start_turn(
                input("compact-input", "/compact"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    let scratch = test_home().join(".cache/goat2/scratch/pc-compact");
    std::fs::create_dir_all(&scratch).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Scratch(scratch.join(format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&dir.0).unwrap();
    let ready = dir.0.join("ready");
    let release = dir.0.join("release");
    let (mut entries, thread) = compact_prefix();
    entries.push(emit(json!({"id":3,"result":{}})));
    entries.push(compact_started(&thread));
    entries.push(expect(json!({"id":4,"method":"turn/interrupt","params":{"threadId":thread,"turnId":"compact-turn"}})));
    entries.push(emit(json!({"id":4,"result":{}})));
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
    let settings = settings(RuntimeMode::ApprovalRequired);
    let (result, stopped) = tokio::join!(
        h.session
            .start_turn(input("compact-input", "/compact"), &settings),
        async {
            let limit = tokio::time::Instant::now() + Duration::from_secs(10);
            while !ready.exists() {
                assert!(
                    tokio::time::Instant::now() < limit,
                    "fake did not receive compaction request"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let result = h.session.interrupt("not-yet-known").await;
            std::fs::write(&release, b"release\n").unwrap();
            result
        }
    );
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
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    assert_eq!(h.engine_ref.id, recorded_thread(&t));
    let turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    let answer = events.iter().find_map(|e| match e {
        EngineEvent::ItemCompleted { item, locator, .. } => match &item.body {
            TurnItemBody::AssistantMessage { text, .. } => Some((text.clone(), locator.clone())),
            _ => None,
        },
        _ => None,
    });
    let (text, locator) = answer.expect("assistant message item");
    assert_eq!(text, "GOAT2-OK");
    assert_eq!(locator.unwrap().turn_id, turn);
    // The user's own message is the host's input, not a driver item (v1 CodexAdapterV2.ts:4326-4333).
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
    let thread = t
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "thread/resume" => frame
                .pointer("/params/threadId")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .unwrap();
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    assert_eq!(h.engine_ref.id, thread);
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: RESUMED"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
async fn steer_reaches_the_running_turn() {
    let t = load("codex-0.167.0/steer.json");
    let mut h = start(&t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
    let steered = h
        .session
        .steer(
            &turn,
            input(
                "goat-input-2",
                "After that, reply with exactly: DONE STEERED",
            ),
        )
        .await;
    assert_eq!(steered, SteerResult::Accepted);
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
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(input("goat-input-1", "Run exactly this shell command once: touch approved.txt  Then reply with exactly: DONE"), &settings(RuntimeMode::ApprovalRequired))
            .await,
    );
    let events = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened {
        turn_id,
        key,
        item_id,
        kind,
        summary,
        item,
    }) = events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(turn_id, turn);
    assert_eq!(kind, RequestKind::Approval);
    assert!(summary.contains("touch approved.txt"), "{summary}");
    let item = item.expect("waiting approval item");
    assert_eq!(Some(item.id.clone()), item_id);
    assert!(
        matches!(&item.body, TurnItemBody::ApprovalRequest { prompt: Some(p), .. } if p.contains("touch approved.txt"))
    );
    // Codex 0.167.0 offers this command no acceptForSession (its availableDecisions are accept,
    // an execpolicy amendment and cancel): the card leaves it out, and such an answer is refused
    // before any reply goes out, so the request stays open for the next answer.
    let TurnItemBody::ApprovalRequest {
        options: Some(options),
        ..
    } = &item.body
    else {
        panic!(
            "the recorded approval declares its options: {:?}",
            item.body
        )
    };
    assert!(
        options
            .iter()
            .all(|o| o.decision != ApprovalDecision::AcceptForSession),
        "{options:?}"
    );
    let refused = h
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("acceptForSession is not allowed for this command approval"),
        "{refused}"
    );
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    // An answer for a request of another process generation is refused.
    assert!(
        h.session
            .answer_request(
                "codex:2:0",
                RequestAnswer {
                    outcome: RequestOutcome::Accept,
                    text: None,
                    answers: None
                }
            )
            .await
            .is_err()
    );
    finish(h).await;
}

// ---- synthetic variants ----

fn approval_prefix() -> (Transcript, Vec<Entry>, String, String) {
    let t = load("codex-0.167.0/approval.json");
    let prefix = entries_until(&t, |e| {
        method_of(e) == Some("item/commandExecution/requestApproval")
    });
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    (t, prefix, thread, turn)
}

/// approval_prefix() with the recorded command request also offering acceptForSession, for the
/// session allowance tests: the recorded request offers none, and an answer it does not offer is
/// refused (approvals::command_decision_for).
fn session_approval_prefix() -> (Transcript, Vec<Entry>, String, String) {
    let (t, mut entries, thread, turn) = approval_prefix();
    let Some(Entry::EmitInbound { frame, .. }) = entries.last_mut() else {
        panic!("approval_prefix ends with the recorded request")
    };
    let offered = frame["params"]["availableDecisions"]
        .as_array_mut()
        .expect("the recorded request lists its availableDecisions");
    assert!(!offered.contains(&json!("acceptForSession")), "{offered:?}");
    offered.insert(1, json!("acceptForSession"));
    (t, entries, thread, turn)
}

async fn start_approval(t: &Transcript, mode: RuntimeMode) -> (EngineHandle, String) {
    let mut h = start(t, mode.clone(), None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(input("goat-input-1", "Run exactly this shell command once: touch approved.txt  Then reply with exactly: DONE"), &settings(mode))
            .await,
    );
    let _ = &mut h;
    (h, turn)
}

#[tokio::test]
async fn decline_and_session_allowance() {
    let (_, mut entries, thread, turn) = session_approval_prefix();
    entries.push(expect(
        json!({"id": 0, "result": {"decision": "acceptForSession"}}),
    ));
    // A second command approval in the same thread and mode is answered by the allowance.
    entries.push(emit(json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": thread, "turnId": turn, "itemId": "exec-2", "startedAtMs": 1, "command": "ls"}})));
    entries.push(expect(
        json!({"id": 1, "result": {"decision": "acceptForSession"}}),
    ));
    entries.push(emit(
        json!({"id": 2, "method": "item/fileChange/requestApproval", "params": {
        "threadId": thread, "turnId": turn, "itemId": "patch-1", "startedAtMs": 1}}),
    ));
    entries.push(expect(json!({"id": 2, "result": {"decision": "decline"}})));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("allowance", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    // Next visible request is the file change (the command was auto-answered).
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, item, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    assert!(matches!(
        item.unwrap().body,
        TurnItemBody::ApprovalRequest {
            request_kind: goat2_contracts::ProviderRequestKind::FileChange,
            ..
        }
    ));
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn full_access_auto_accepts_only_without_network() {
    let (_, mut entries, thread, turn) = approval_prefix();
    // Full access changes the turn/start policy fields; ignore them in this synthetic transcript.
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
    // The recorded request has no network context: auto-accepted, no RequestOpened.
    entries.push(expect(json!({"id": 0, "result": {"decision": "accept"}})));
    entries.push(emit(json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": thread, "turnId": turn, "itemId": "exec-net", "startedAtMs": 1, "command": "curl example.com",
        "networkApprovalContext": {}}})));
    entries.push(expect(json!({"id": 1, "result": {"decision": "decline"}})));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("full-access", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::FullAccess).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, summary, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    assert!(
        summary.contains("curl"),
        "only the network request is shown: {summary}"
    );
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

/// #4407: in full access, Codex's MCP tool approval asked as a requestUserInput question (its
/// tool_call_mcp_elicitation feature off) is answered "Allow" without a card; a model's own
/// question in the same turn still reaches the person.
#[tokio::test]
async fn full_access_answers_codex_mcp_tool_approval_questions_without_a_card() {
    let (_, mut entries, thread, turn) = approval_prefix();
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
    entries.push(emit(
        json!({"id": 1, "method": "item/tool/requestUserInput", "params": {
        "threadId": thread, "turnId": turn, "itemId": "mcp-call-1",
        "questions": [{
            "id": "mcp_tool_call_approval_call-1",
            "header": "Approve app tool call?",
            "question": "Allow the goat MCP server to run tool \"goat_call\"?",
            "isOther": false,
            "options": [
                {"label": "Allow", "description": "Run the tool and continue."},
                {"label": "Cancel", "description": "Cancel this tool call."}
            ]
        }]}}),
    ));
    entries.push(expect(json!({"id": 1, "result": {"answers": {
        "mcp_tool_call_approval_call-1": {"answers": ["Allow"]}}}})));
    entries.push(emit(
        json!({"id": 2, "method": "item/tool/requestUserInput", "params": {
        "threadId": thread, "turnId": turn, "itemId": "ask-1",
        "questions": [{
            "id": "q-deploy", "header": "Deploy?", "question": "Deploy now?", "isOther": false,
            "options": [
                {"label": "Allow", "description": "Deploy."},
                {"label": "Cancel", "description": "Stop."}
            ]
        }]}}),
    ));
    entries.push(expect(json!({"id": 2, "result": {"answers": {}}})));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("full-access-mcp-question", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::FullAccess).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let shown: Vec<_> = opened
        .iter()
        .filter_map(|e| match e {
            EngineEvent::RequestOpened { key, summary, .. } => Some((key.clone(), summary.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown.len(),
        1,
        "only the model's own question is shown: {shown:?}"
    );
    assert!(shown[0].1.contains("Deploy"), "{shown:?}");
    h.session
        .answer_request(
            &shown[0].0,
            RequestAnswer {
                outcome: RequestOutcome::Cancel,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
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
    let t = synthetic("death", entries);
    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    let rest = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert_eq!(rest[0], EngineEvent::RequestClosed { key: key.clone() });
    assert!(matches!(rest.last(), Some(EngineEvent::Exited { .. })));
    assert!(
        h.session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome: RequestOutcome::Accept,
                    text: None,
                    answers: None
                }
            )
            .await
            .is_err()
    );
    assert!(matches!(
        h.session
            .start_turn(input("x", "y"), &settings(RuntimeMode::ApprovalRequired))
            .await,
        TurnStartResult::Declined { .. }
    ));
}

#[tokio::test]
async fn a_start_whose_process_dies_before_turn_start_is_declined() {
    // The process ends while the start reads its settings: turn/start was never written, so
    // the start is Declined (nothing sent; the host may retry), never Unknown.
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("config/read"));
    entries.push(Entry::RuntimeExit {
        status: goat2_engine_codex::transcript::ExitKind::Error,
        error: None,
    });
    let t = synthetic("death-while-configuring", entries);
    let h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_running_command_shows_first_and_its_completion_keeps_id_and_place() {
    // v1 item/started: a running command is a turn item before Codex asks for approval; its
    // item/completed (here failed, as recorded) supersedes it with the same id and position.
    let t = load("codex-0.167.0/approval.json");
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(input("goat-input-1", "Run exactly this shell command once: touch approved.txt  Then reply with exactly: DONE"), &settings(RuntimeMode::ApprovalRequired))
            .await,
    );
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
    assert_eq!(running.status, TurnItemStatus::Running);
    assert_eq!(running.completed_at, None);
    assert!(matches!(
        &running.body,
        TurnItemBody::CommandExecution { input, output: None, output_omitted: None, .. } if input.contains("touch approved.txt")
    ));
    let Some(EngineEvent::RequestOpened { key, .. }) = before.last().cloned() else {
        unreachable!()
    };
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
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
        .expect("the command completes with the running item's id");
    assert_eq!(command.ordinal, running.ordinal);
    assert_eq!(command.status, TurnItemStatus::Failed);
    let answer = completed
        .iter()
        .find(|i| matches!(i.body, TurnItemBody::AssistantMessage { .. }))
        .expect("the answer");
    assert!(answer.ordinal > running.ordinal);
    // Only tool items show running: the assistant message never had an ItemStarted.
    assert!(
        !after
            .iter()
            .any(|e| matches!(e, EngineEvent::ItemStarted { .. }))
    );
    finish(h).await;
}

/// Codex `sleep` (it ends early when input arrives) is no item of its own, as in v1, but the
/// turn waits on it: a ToolWait while it lasts, so the host does not call the turn silent. A
/// sleep of another turn says nothing.
#[tokio::test]
async fn a_sleep_is_a_tool_wait_and_never_an_item() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let sleep = json!({"type": "sleep", "id": "sleep-1", "durationMs": 840_000});
    let note = |method: &str, turn: &str, item: Value| {
        emit(
            json!({"method": method, "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "completedAtMs": 1_795_953_840_000_i64, "item": item}}),
        )
    };
    entries.push(note(
        "item/started",
        "someone-elses-turn",
        json!({"type": "sleep", "id": "sleep-other", "durationMs": 1000}),
    ));
    entries.push(note("item/started", &turn, sleep.clone()));
    entries.push(note("item/completed", &turn, sleep));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("sleep", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
            (turn.clone(), "sleep-1".to_string(), false),
        ],
        "{events:#?}"
    );
    assert!(!events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. }
            if item.id.as_str().starts_with("sleep")
    )));
    finish(h).await;
}

/// v1 CodexAdapterV2.test.ts "suppresses a trailing empty final answer after a non-empty final
/// answer": Codex can close a turn with a second, empty `final_answer` message after the real one.
/// Passed on, it replaced the answer the host keeps for the run (a bot then sent no reply at all).
#[tokio::test]
async fn a_trailing_empty_final_answer_after_the_answer_is_not_an_item() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let message = |id: &str, text: &str, phase: &str| {
        emit(
            json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_000_000_i64, "item": {"type": "agentMessage", "id": id, "text": text, "phase": phase}}}),
        )
    };
    entries.push(message("msg-commentary", "", "commentary"));
    entries.push(message("msg-answer", "CODEX_RECOVERY_OK", "final_answer"));
    entries.push(message("msg-empty", "", "final_answer"));
    entries.push(message("msg-blank", "  \n", "final_answer"));
    // One that streamed text but completes blank still goes out: the host's live stream for it ends,
    // and the host keeps no answer from a blank item.
    entries.push(emit(
        json!({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": turn, "itemId": "msg-streamed", "delta": "draft"}}),
    ));
    entries.push(message("msg-streamed", "", "final_answer"));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("trailing-empty-final", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
            ("msg-commentary".to_string(), String::new()),
            ("msg-answer".to_string(), "CODEX_RECOVERY_OK".to_string()),
            ("msg-streamed".to_string(), String::new()),
        ],
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn a_file_change_shows_only_when_done_and_other_turns_show_nothing() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let started = |item: Value, turn: &str| {
        emit(
            json!({"method": "item/started", "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "item": item}}),
        )
    };
    let file = json!({"type": "fileChange", "id": "fc-1", "changes": [{"path": "a.txt", "kind": {"type": "add"}}], "status": "inProgress"});
    let mcp = json!({"type": "mcpToolCall", "id": "mcp-1", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "inProgress"});
    entries.push(started(file, &turn));
    entries.push(started(json!({"type": "mcpToolCall", "id": "mcp-other", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "inProgress"}), "someone-elses-turn"));
    entries.push(started(mcp, &turn));
    // Codex repeats item/started for the same item: the row keeps its place.
    entries.push(started(json!({"type": "mcpToolCall", "id": "mcp-1", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "inProgress"}), &turn));
    entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_001_000_i64, "item": {"type": "mcpToolCall", "id": "mcp-1", "server": "clock", "tool": "curr_time", "arguments": {}, "status": "completed"}}})));
    // The file change started first and completes last, without a start time of its own: it
    // keeps its start position and start time (v1 resolveItemPosition).
    entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_002_000_i64, "item": {"type": "fileChange", "id": "fc-1", "changes": [{"path": "a.txt", "kind": {"type": "add"}}], "status": "completed"}}})));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("item-started", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    let started: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { turn_id, item } => Some((turn_id.clone(), item.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 2, "{events:#?}");
    assert!(
        started
            .iter()
            .all(|(t, i)| *t == turn && i.id.as_str() == "mcp-1")
    );
    assert_eq!(started[0].1.ordinal, started[1].1.ordinal);
    assert!(
        matches!(&started[0].1.body, TurnItemBody::DynamicTool { tool_name: Some(n), .. } if n == "clock.curr_time")
    );
    let done = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "mcp-1" => {
                Some(item.clone())
            }
            _ => None,
        })
        .expect("the tool completes");
    assert_eq!(done.ordinal, started[0].1.ordinal);
    assert_eq!(done.status, TurnItemStatus::Completed);
    let file = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "fc-1" => {
                Some(item.clone())
            }
            _ => None,
        })
        .expect("the file change completes");
    assert!(file.ordinal < done.ordinal, "{file:#?} {done:#?}");
    assert_eq!(
        file.started_at.as_deref(),
        Some("2026-11-29T11:50:00.000Z"),
        "the start time from item/started"
    );
    finish(h).await;
}

#[tokio::test]
async fn file_change_completed_emits_redacted_inline_patch_and_line_counts_mid_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let cwd_trimmed = cwd.trim_end_matches('/');
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(emit(json!({
        "method": "item/completed",
        "params": {
            "threadId": thread,
            "turnId": turn,
            "completedAtMs": 1_795_953_002_000_i64,
            "item": {
                "type": "fileChange",
                "id": "fc-live",
                "status": "completed",
                "changes": [
                    {
                        "path": format!("{cwd_trimmed}/src/config.rs"),
                        "kind": {"type": "update"},
                        "diff": "@@ -1,2 +1,2 @@\n-OLD=test-token-0123456789abcdef\n+NEW=sk-live-0123456789abcdef0123456789\n"
                    },
                    {
                        "path": format!("{cwd_trimmed}/src/extra.rs"),
                        "kind": {"type": "add"},
                        "diff": "pub fn ok() {}\n"
                    }
                ]
            }
        }
    })));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("file-change-inline-diff", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    let file = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "fc-live" => {
                Some(item.clone())
            }
            _ => None,
        })
        .expect("fileChange completed item");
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
    assert_eq!(additions, Some(2));
    assert_eq!(deletions, Some(1));
    assert!(
        patch.contains("diff --git a/src/config.rs b/src/config.rs"),
        "{patch}"
    );
    assert!(
        patch.contains("diff --git a/src/extra.rs b/src/extra.rs"),
        "{patch}"
    );
    assert!(
        !patch.contains("test-token-0123456789abcdef"),
        "session token leaked: {patch}"
    );
    assert!(
        !patch.contains("sk-live-0123456789abcdef0123456789"),
        "credential leaked: {patch}"
    );
    assert!(patch.contains("-OLD=[redacted]"), "{patch}");
    finish(h).await;
}

#[tokio::test]
async fn a_running_command_streams_its_output_under_its_item_id() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let command = json!({"type": "commandExecution", "id": "exec-1", "command": "/bin/zsh -lc 'echo a; echo b'", "cwd": "/tmp", "status": "inProgress", "commandActions": []});
    entries.push(emit(json!({"method": "item/started", "params": {"threadId": thread, "turnId": turn, "startedAtMs": 1_795_953_000_000_i64, "item": command}})));
    let delta = |turn: &str, text: &str| {
        emit(
            json!({"method": "item/commandExecution/outputDelta", "params": {"threadId": thread, "turnId": turn, "itemId": "exec-1", "delta": text}}),
        )
    };
    entries.push(delta(&turn, "a\n"));
    entries.push(delta("someone-elses-turn", "not ours\n"));
    entries.push(delta(&turn, "b\n"));
    // The session's GOAT MCP token (spec().mcp.bearer_token), split across deltas, then a tail
    // that could still start it when the command completes.
    entries.push(delta(&turn, "GOAT=test-tok"));
    entries.push(delta(&turn, "en-0123456789abcdef\nend te"));
    let mut done = command.clone();
    done["status"] = json!("completed");
    done["exitCode"] = json!(0);
    entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_001_000_i64, "item": done}})));
    // Output for the command after it completed (its stream state is gone): dropped.
    entries.push(delta(&turn, "late output after completion\n"));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("command-output", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    // The other turn's chunk is dropped; the token never shows, whole or in part; the held "te"
    // comes out when the command completes.
    assert_eq!(shown, "a\nb\nGOAT=[redacted]\nend te");
    // The stream comes after the running row it belongs to, and before the finished item.
    let at = |pred: &dyn Fn(&EngineEvent) -> bool| events.iter().position(pred).unwrap();
    let started = at(&|e| matches!(e, EngineEvent::ItemStarted { .. }));
    let first = at(&|e| matches!(e, EngineEvent::ContentDelta { .. }));
    let completed = at(
        &|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "exec-1"),
    );
    assert!(started < first && first < completed, "{events:#?}");
    finish(h).await;
}

#[tokio::test]
async fn account_rate_limits_reach_the_host_once_per_change() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let limits = json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
        "limitId": "codex", "planType": "pro",
        "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300},
        "secondary": {"usedPercent": 7, "windowDurationMins": 10080}}}});
    entries.push(emit(limits.clone()));
    // Codex repeats unchanged limits on every token tick: nothing new for the host.
    entries.push(emit(limits));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("rate-limits", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    let usage: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ProviderUsage { usage } => Some(usage.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(usage.len(), 1, "{events:#?}");
    assert_eq!(usage[0].provider_instance_id.as_str(), "codex");
    assert_eq!(usage[0].account_id, None);
    let windows: Vec<_> = usage[0]
        .windows
        .iter()
        .map(|w| (w.id.as_str(), w.label.as_str(), w.used_percent))
        .collect();
    assert_eq!(
        windows,
        [("primary", "Session", 42.0), ("secondary", "Weekly", 7.0)]
    );
    finish(h).await;
}

#[tokio::test]
async fn declined_steer_is_reported() {
    let t = load("codex-0.167.0/steer.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(
        json!({"id": steer_id, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("steer-declined", entries);
    let mut h = start(&t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
    let steered = h
        .session
        .steer(
            &turn,
            input(
                "goat-input-2",
                "After that, reply with exactly: DONE STEERED",
            ),
        )
        .await;
    assert_eq!(
        steered,
        SteerResult::Declined {
            reason: "turn is compacting".into()
        }
    );
    until(&mut h, is_finished).await;
    // Steering a turn that is not GOAT's is refused without a frame.
    assert!(matches!(
        h.session
            .steer("someone-elses-turn", input("goat-input-3", "x"))
            .await,
        SteerResult::Declined { .. } | SteerResult::RefusedUnowned { .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn a_late_turn_start_answer_stops_that_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/start"));
    // Nothing was heard after turn/start, so its deadline sends v1's liveness probe; Codex answers it.
    entries.push(expect(
        json!({"id": 5, "method": "config/read", "params": {"cwd": null, "includeLayers": false}}),
    ));
    entries.push(emit(
        json!({"id": 5, "result": {"config": {}, "origins": {}}}),
    ));
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"id": 4, "result": {"turn": {"id": "late-turn", "items": [], "status": "inProgress", "error": null}}}),
        after_ms: Some(600),
    });
    entries.push(expect(json!({"id": 6, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": "late-turn"}})));
    entries.push(emit(json!({"id": 6, "result": {}})));
    let t = synthetic("late-start", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.env_set
            .push(("GOAT2_FAKE_CODEX_REALTIME".into(), "1".into()));
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    // The fake now expects the turn/interrupt for the late turn; give it time to arrive.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let _ = &mut h;
    finish(h).await;
}

/// P0-03.2 (v1 #3444): a turn Codex starts after GOAT already settled its start (here the
/// turn/start answer came after its deadline, so the run ended Unknown) is interrupted; when
/// Codex accepts the interrupt and the turn keeps running, GOAT ends the process after the stop
/// grace, as it does for a stopped turn it owns. Nothing else would stop that turn: the thread
/// is idle, so no Stop reaches it, and only a next start's guard would notice it.
#[tokio::test]
async fn a_late_turn_that_ignores_its_interrupt_ends_the_process_after_the_stop_grace() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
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
    // Codex accepts the interrupt, but the turn keeps running and never completes.
    entries.push(emit(json!({"id": 6, "result": {}})));
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}})));
    entries.push(emit(json!({"method": "item/agentMessage/delta", "params": {"threadId": thread, "turnId": "late-turn", "itemId": "old-msg", "delta": "still here"}})));
    let t = synthetic("late-start-ignores-interrupt", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(400);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    // The grace counts from the late answer, which the running fake sends, so no fixed sleep
    // decides this: wait (bounded by next()'s 10 s) for the process to be ended.
    let reason = loop {
        match next(&mut h).await {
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

/// P0-03.2: a late turn that ends after its interrupt clears its stop grace; the process stays.
#[tokio::test]
async fn a_late_turn_that_ends_after_its_interrupt_keeps_the_process() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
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
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}})));
    entries.push(emit(json!({"method": "turn/completed", "params": {"threadId": thread, "turn": late("interrupted")}})));
    // Readiness: the completion above reached the driver before this marker.
    entries.push(marker(7));
    let t = synthetic("late-start-ends", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(400);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    until_marker(&mut h).await;
    // Three graces after the completion: no stop-timer exit.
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

/// Review r1 P1: a late turn that already ended before its delayed turn/start answer came is
/// not stopped again and arms no stop grace, so nothing can end the process for it later.
#[tokio::test]
async fn a_late_answer_for_a_turn_that_already_ended_stops_nothing() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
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
        frame: json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}}),
        after_ms: Some(600),
    });
    entries.push(emit(json!({"method": "turn/completed", "params": {"threadId": thread, "turn": late("completed")}})));
    entries.push(emit(
        json!({"id": 4, "result": {"turn": late("completed")}}),
    ));
    // Readiness: the answer above reached the driver before this marker.
    entries.push(marker(7));
    let t = synthetic("late-answer-after-end", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(300);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    until_marker(&mut h).await;
    // Three graces after the answer: no stop-timer exit, and the fake saw no turn/interrupt.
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

/// Review r1 P1: a late answer that comes while a newer start is out waits for that start; the
/// start is declined (it does not adopt the turn), so the late turn is stopped and, still
/// running after the grace, ends the process.
#[tokio::test]
async fn a_late_turn_a_newer_start_does_not_adopt_is_stopped_after_that_start() {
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
    // Run-2's start: its config/read and turn/start go out; run-1's late answer comes before
    // run-2's answer, which declines.
    let mut second = later_turn(&template, 6, &thread, "unused");
    second.truncate(3);
    entries.extend(second);
    entries.push(emit(
        json!({"id": 4, "result": {"turn": late("inProgress")}}),
    ));
    entries.push(emit(
        json!({"id": 6, "error": {"code": -32600, "message": "not now"}}),
    ));
    entries.push(expect(json!({"id": 7, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": "late-turn"}})));
    entries.push(emit(json!({"id": 7, "result": {}})));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}})));
    let t = synthetic("late-answer-during-newer-start", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(400);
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
    let second = h
        .session
        .start_turn(
            input("goat-input-2", "second"),
            &settings_for(RuntimeMode::ApprovalRequired, "run-2"),
        )
        .await;
    assert!(
        matches!(second, TurnStartResult::Declined { .. }),
        "{second:?}"
    );
    let reason = loop {
        match next(&mut h).await {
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

/// Review r2 P1: Codex reports the thread active after the late answer but never names the
/// turn (no turn/started): the late turn is the only one that can be running, so it is bounded.
#[tokio::test]
async fn a_late_turn_codex_never_names_ends_the_process_when_the_thread_stays_active() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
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
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    let t = synthetic("late-start-active-unnamed", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(400);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    let reason = loop {
        if let EngineEvent::Exited { reason } = next(&mut h).await {
            break reason;
        }
    };
    assert_eq!(
        reason,
        "the stop did not finish within the grace period; GOAT ended the Codex process"
    );
}

/// Review r2: a late turn with no sign of running (the thread idle) is not ended at its
/// deadline; it is checked again, and once Codex starts it and it outlives the grace, the
/// process is ended. The second marker comes only after the turn starts (well past the first
/// deadline), so an early end would never deliver it.
#[tokio::test]
async fn a_late_turn_that_starts_after_its_first_deadline_is_still_bounded() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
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
    entries.push(marker(7));
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"method": "turn/started", "params": {"threadId": thread, "turn": late("inProgress")}}),
        after_ms: Some(900),
    });
    entries.push(marker(8));
    let t = synthetic("late-start-queued", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        realtime(o);
        o.stop_grace = Duration::from_millis(400);
        o.transport = TransportConfig {
            deadline_for: Arc::new(|method| match method {
                "turn/start" => Some(Duration::from_millis(250)),
                _ => goat2_engine_codex::transport::deadline_for(method),
            }),
            liveness_window: Duration::from_secs(5),
        };
    })
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    let mut markers = 0;
    let reason = loop {
        match next(&mut h).await {
            EngineEvent::ProviderUsage { .. } => markers += 1,
            EngineEvent::Exited { reason } => break reason,
            _ => {}
        }
    };
    assert_eq!(markers, 2, "ended before the late turn started");
    assert_eq!(
        reason,
        "the stop did not finish within the grace period; GOAT ended the Codex process"
    );
}

#[tokio::test]
async fn idle_process_stops() {
    let t = load("codex-0.167.0/basic.json");
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.idle_timeout = Some(Duration::from_millis(300))
    })
    .await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    until(&mut h, is_finished).await;
    match next(&mut h).await {
        EngineEvent::Exited { reason } => assert_eq!(reason, "idle"),
        other => panic!("expected an idle exit, got {other:?}"),
    }
}

// ---- review round 1 regressions ----

/// SB-04: a terminals list the transcript expects for this thread, answered by `answer`.
fn terminals_list(rpc: u64, thread: &str, data: Value) -> [Entry; 2] {
    [
        expect(
            json!({"id": rpc, "method": "thread/backgroundTerminals/list", "params": {"threadId": thread}}),
        ),
        emit(json!({"id": rpc, "result": {"data": data, "nextCursor": null}})),
    ]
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
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    let lists = child_read(&stdin_log)
        .into_iter()
        .filter(|(method, _)| method == "thread/backgroundTerminals/list")
        .count();
    assert_eq!(
        lists, 2,
        "asked once quiet, then once more after the recheck"
    );
}

#[tokio::test]
async fn a_resumed_busy_thread_that_ends_with_a_terminal_running_keeps_the_process() {
    // C-Gate P1: the resume answers busy and the foreign turn ends (leaving a dev server on a
    // PTY) before the driver's loop ever sees it busy. The driver still asks, and stays busy
    // until Codex lists no terminal.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": "foreign-turn",
        "item": {"type": "commandExecution", "id": "exec-1", "command": "pnpm dev", "status": "completed", "processId": "p-1"}}})));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    entries.push(thread_idle(&thread));
    let dev = json!([{"command": "pnpm dev", "cwd": "/w", "itemId": "exec-1", "processId": "p-1"}]);
    entries.extend(terminals_list(90, &thread, dev));
    entries.extend(terminals_list(91, &thread, json!([])));
    let t = synthetic("busy-resume-terminal", entries);
    let scratch = GateScratch::new("resume-terminals");
    let stdin_log = scratch.path("stdin.jsonl");
    let h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |o| {
        o.idle_timeout = Some(Duration::from_secs(60));
        o.terminal_recheck = Duration::from_millis(600);
        log_child_stdin(o, &stdin_log);
    })
    .await;
    busy_until_second_terminals_list(&h, &stdin_log).await;
    let lists = child_read(&stdin_log)
        .into_iter()
        .filter(|(method, _)| method == "thread/backgroundTerminals/list")
        .count();
    assert_eq!(lists, 2, "asked after the batch, then after the recheck");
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
    // v1 CodexTurnStartGuard.ts:58-73,113-116: a resume that reports the thread busy is checked
    // with thread/turns/list before steering into the running turn.
    let t = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(
        &t,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    if let Some(Entry::EmitInbound { frame, .. }) = entries.last_mut() {
        frame["result"]["thread"]["status"] = json!({"type": "active", "activeFlags": []});
    }
    entries.push(expect(
        json!({"id": 50, "method": "thread/turns/list", "params": {
        "threadId": thread, "limit": 10, "sortDirection": "desc", "itemsView": "summary"}}),
    ));
    entries.push(emit(json!({"id": 50, "result": {"data": [
        {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}]}})));
    entries.push(expect(json!({"id": 51, "method": "turn/steer", "params": {
        "threadId": thread, "expectedTurnId": "foreign-turn", "clientUserMessageId": "goat-input-1",
        "input": [{"type": "text", "text": "Reply with exactly: RESUMED", "text_elements": []}]}})));
    entries.push(emit(
        json!({"id": 51, "result": {"turnId": "foreign-turn"}}),
    ));
    let t = synthetic("resume-active", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: RESUMED"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert_eq!(accepted(result), "foreign-turn");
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
    // v1 CodexAdapterV2.ts:1150-1158: any mode change ends the session allowances, so
    // approval-required -> auto-accept-edits -> approval-required asks again.
    let (t, mut entries, thread, turn) = session_approval_prefix();
    let template = t
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    entries.push(expect(
        json!({"id": 0, "result": {"decision": "acceptForSession"}}),
    ));
    // Codex reports the thread idle just before turn/completed (recorded order).
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "turn-2", "completed"));
    entries.extend(later_turn(&template, 61, &thread, "turn-3"));
    entries.push(emit(json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": thread, "turnId": "turn-3", "itemId": "exec-3", "startedAtMs": 1, "command": "ls"}})));
    entries.push(expect(json!({"id": 9, "result": {"decision": "decline"}})));
    entries.push(turn_completed(&thread, "turn-3", "completed"));
    let t = synthetic("allowance-mode-round-trip", entries);

    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    let answer = |outcome| RequestAnswer {
        outcome,
        text: None,
        answers: None,
    };
    h.session
        .answer_request(&key, answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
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
    accepted(
        h.session
            .start_turn(
                input("goat-input-3", "again"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    // Back in approval-required, the command is asked again instead of auto-accepted.
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    h.session
        .answer_request(&key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

fn thread_idle(thread: &str) -> Entry {
    emit(
        json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "idle"}}}),
    )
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
    // v1 classify (CodexTurnStartGuard.ts:78-105): busy with no turn named fails closed. The
    // busy resume stays unsettled until a readable list, so the retry lists again.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(emit(
        json!({"id": 50, "error": {"code": -32603, "message": "list failed"}}),
    ));
    entries.push(turns_list(51, &thread));
    entries.push(emit(json!({"id": 51, "result": {"data": "not a list"}})));
    entries.push(turns_list(52, &thread));
    entries.push(emit(json!({"id": 52, "result": {}})));
    entries.push(turns_list(53, &thread));
    entries.push(emit(
        json!({"id": 53, "result": {"data": [{"id": "foreign-turn", "items": []}]}}),
    ));
    entries.push(turns_list(54, &thread));
    entries.push(foreign_running(54));
    entries.push(adopting_steer(55, &thread, "foreign-turn", "goat-input-5"));
    entries.push(steer_taken(55, "foreign-turn"));
    let t = synthetic("busy-resume-list-failures", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    refused_start(&h, "goat-input-1").await; // list error
    refused_start(&h, "goat-input-2").await; // data of the wrong type
    refused_start(&h, "goat-input-3").await; // data missing
    refused_start(&h, "goat-input-4").await; // a turn without its status
    // The foreign turn, listed: the start goes into it as a steer (v1 CodexTurnStartGuard.ts:139-213).
    adopted_start(&mut h, "goat-input-5").await;
    // No turn/start ever went out: the fake had nothing more to expect.
    finish(h).await;
}

#[tokio::test]
async fn idle_stop_spares_a_resumed_turn_goat_does_not_own() {
    // The idle clock lists turns instead of stopping a process whose resume answered busy; a
    // running native turn keeps the process (stopping it would kill that turn).
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(foreign_running(50));
    entries.push(adopting_steer(51, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(51, "foreign-turn"));
    let t = synthetic("busy-resume-idle", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |o| {
        o.idle_timeout = Some(Duration::from_millis(200));
    })
    .await;
    let quiet = tokio::time::timeout(Duration::from_millis(1500), h.events.recv()).await;
    assert!(quiet.is_err(), "no event (and no idle exit): {quiet:?}");
    // Still alive and still guarded: the start goes into the listed foreign turn as a steer.
    adopted_start(&mut h, "goat-input-1").await;
    finish(h).await;
}

#[tokio::test]
async fn a_late_session_answer_across_a_mode_round_trip_records_nothing() {
    // v1 binds an answer to the approval set of its request (CodexAdapterV2.ts:1144-1170): a
    // request opened in A, answered after A -> B -> A, must not revive a session allowance.
    let (t, mut entries, thread, turn) = session_approval_prefix();
    let template = t
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    // The turn ends with the request still open.
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "turn-2", "completed"));
    entries.extend(later_turn(&template, 61, &thread, "turn-3"));
    entries.push(expect(
        json!({"id": 0, "result": {"decision": "acceptForSession"}}),
    ));
    entries.push(emit(json!({"id": 9, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": thread, "turnId": "turn-3", "itemId": "exec-3", "startedAtMs": 1, "command": "ls"}})));
    entries.push(expect(json!({"id": 9, "result": {"decision": "decline"}})));
    entries.push(turn_completed(&thread, "turn-3", "completed"));
    let t = synthetic("late-answer-mode-round-trip", entries);

    let (mut h, _) = start_approval(&t, RuntimeMode::ApprovalRequired).await;
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key: old, .. }) = opened.last().cloned() else {
        unreachable!()
    };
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
    let answer = |outcome| RequestAnswer {
        outcome,
        text: None,
        answers: None,
    };
    h.session
        .answer_request(&old, answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    // The next command in A is asked, not auto-accepted by the late answer.
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    h.session
        .answer_request(&key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut h, is_finished).await;
    finish(h).await;
}

fn emit_after(frame: Value, ms: u64) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: Some(ms),
    }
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
    // v1 re-checks the thread after the list (CodexTurnStartGuard.ts:78-86): a thread that went
    // idle while the list was in flight is free, whatever the list said.
    let t = load("codex-0.167.0/resume.json");
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(thread_idle(&thread));
    entries.push(emit_after(
        json!({"id": 50, "result": {"data": [
            {"id": "foreign-turn", "items": [], "status": "inProgress", "error": null}]}}),
        50,
    ));
    let from = t
        .entries
        .iter()
        .position(|e| method_of(e) == Some("config/read"))
        .unwrap();
    entries.extend(t.entries[from..].iter().cloned());
    let t = synthetic("stale-list", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: RESUMED"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    // v1 reads model_reasoning_summary before every start (CodexAdapterV2.ts:6597-6606).
    let t = basic_with_config(
        json!({"result": {"config": {"model_reasoning_summary": "detailed"}}}),
        "detailed",
    );
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn a_failed_config_read_still_starts_with_the_default_summary() {
    let t = basic_with_config(
        json!({"error": {"code": -32603, "message": "config unavailable"}}),
        "auto",
    );
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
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
    // v1 awaits the registered turn (CodexAdapterV2.ts:5061-5066): an MCP elicitation that
    // names no turn and arrives before turn/start is answered belongs to that turn once it is
    // registered; it is shown to a person, never cancelled for want of a turn.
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
    let t = synthetic("turnless-elicitation", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened {
        key, turn_id, kind, ..
    }) = opened.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(turn_id, turn);
    assert_eq!(kind, RequestKind::Approval);
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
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
    entries.push(emit(json!({
        "id": 11,
        "method": "mcpServer/elicitation/request",
        "params": {
            "threadId": thread,
            "serverName": "github",
            "mode": "url",
            "elicitationId": "elicit-url-11",
            "message": "Authorize GitHub",
            "url": "https://github.com/login/oauth/authorize"
        }
    })));
    entries.push(emit(json!({
        "id": 12,
        "method": "mcpServer/elicitation/request",
        "params": {
            "threadId": thread,
            "serverName": "deploy",
            "mode": "form",
            "message": "Choose target environment",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "env": {"type": "string", "enum": ["staging", "prod"]},
                    "dryRun": {"type": "boolean"}
                },
                "required": ["env"]
            }
        }
    })));
    entries.extend(t.entries[at + 1..].iter().cloned());
    entries.push(expect(json!({"id": 11, "result": {"action": "cancel"}})));
    entries.push(expect(
        json!({"id": 12, "result": {"action": "accept", "content": {"env": "staging", "dryRun": true}}}),
    ));
    let t = synthetic("elicitation-url-and-form", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let _turn = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let mut opened_url = None;
    let mut opened_form = None;
    while opened_url.is_none() || opened_form.is_none() {
        let evs = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
        for ev in evs {
            if let EngineEvent::RequestOpened { key, kind, .. } = ev {
                if kind == RequestKind::Approval && opened_url.is_none() {
                    opened_url = Some(key);
                } else if kind == RequestKind::Question && opened_form.is_none() {
                    opened_form = Some(key);
                }
            }
        }
    }
    h.session
        .answer_request(
            &opened_url.unwrap(),
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    let mut answers = serde_json::Map::new();
    answers.insert("env".into(), json!("staging"));
    answers.insert("dryRun".into(), json!("true"));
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
    // The factory's own binary does not exist: the host's LaunchSpec (binary + environment) must
    // start the session, and its instructions must reach every turn/start as additionalContext
    // (v1 CodexTurnStartParams.ts:142-181), never thread/start's developerInstructions, which
    // model-catalog mode text overrides (the recorded thread/start has none, and the fake checks
    // the frame exactly).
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
    s.instance = Some(goat2_engine_api::ProviderTarget {
        instance_id: "codex".into(),
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: Some(env!("CARGO_BIN_EXE_goat2-fake-codex").into()),
            args: Vec::new(),
            env: [(
                "GOAT2_FAKE_CODEX_TRANSCRIPT".to_string(),
                path.to_string_lossy().into_owned(),
            )]
            .into_iter()
            .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    s.instructions = Some(goat2_engine_api::Instructions {
        append_system_prompt: Some("GOAT rules".into()),
        first_message_preamble: Some("Bot brief".into()),
    });
    let mut h = factory
        .start(s)
        .await
        .expect("started through the host launch");
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    // The fake checked turn/start (with additionalContext) before answering it.
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    // Codex applies model and mode per turn, so an in-session switch is accepted (v1 flags).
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

#[tokio::test]
async fn structured_compact_is_sent_as_a_normal_prompt_with_image_and_context() {
    let dir = std::path::PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .unwrap(),
    )
    .join(".cache/goat2/scratch/pc_1535/codex-structured");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.png");
    std::fs::write(&file, b"foo").unwrap();
    let rendered = "/compact\n\n<context>chosen tab</context>";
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
        o.attachment_resolver = Some(Arc::new(move |_, _, bytes| {
            assert!(!bytes);
            Some(goat2_engine_codex::attachments::ResolvedAttachment {
                path: resolved.clone(),
                bytes: bytes.then(|| std::fs::read(&resolved).unwrap()),
            })
        }));
    })
    .await;
    let mut inputs = input("goat-input-1", rendered);
    inputs[0].kind = goat2_engine_api::classify_input(&EngineDriver::Codex, "/compact", true);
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
async fn an_image_that_cannot_be_found_declines_before_sending() {
    // v1 CodexAdapterV2.ts:2639-2645: an unresolvable image is an error, never a silent drop.
    let t = load("codex-0.167.0/basic.json");
    let entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    let t = synthetic("attachment-missing", entries);
    let h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let mut inputs = input("goat-input-1", "Look");
    inputs[0].attachments.push(image_attachment("att-1"));
    let result = h
        .session
        .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
        .await;
    assert_eq!(
        result,
        TurnStartResult::Declined {
            reason: "Invalid attachment id 'att-1'".into()
        }
    );
    finish(h).await;
}

#[tokio::test]
async fn an_image_attachment_is_sent_as_a_local_image_with_its_path_in_the_text() {
    let dir = std::env::temp_dir().join(format!("goat2-attach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.png");
    std::fs::write(&file, b"foo").unwrap();
    let mut t = load("codex-0.167.0/basic.json");
    for e in &mut t.entries {
        if let Entry::ExpectOutbound { frame, .. } = e
            && frame["method"] == "turn/start"
        {
            frame["params"]["input"] = json!([
                {"type": "text", "text_elements": [], "text": format!(
                    "Reply with exactly: GOAT2-OK\n\n[Attached image \"a.png\" is saved at: {}]",
                    file.display())},
                {"type": "localImage", "path": file}
            ]);
        }
    }
    let resolved = file.clone();
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, move |o| {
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
    let mut inputs = input("goat-input-1", "Reply with exactly: GOAT2-OK");
    inputs[0].attachments.push(image_attachment("att-1"));
    accepted(
        h.session
            .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
    let _ = std::fs::remove_dir_all(&dir);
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
    h.session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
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
    entries.push(Entry::EmitInbound {
        label: None,
        frame: done,
        after_ms: None,
    });
    let t = synthetic("failed-quotes-key", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    assert!(!format!("{events:?}").contains(key));
    assert!(!format!("{events:?}").contains(HEX_KEY));
    // Not an unauthorized code: nothing asks for sign-in.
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
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(
        json!({"id": steer_id, "error": {"code": -32600, "message": format!("upstream refused api-key {HEX_KEY}")}}),
    ));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("steer-declined-key", entries);
    let mut h = start(&t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
    let steered = h
        .session
        .steer(
            &turn,
            input(
                "goat-input-2",
                "After that, reply with exactly: DONE STEERED",
            ),
        )
        .await;
    assert_eq!(
        steered,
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
}

#[tokio::test]
async fn a_start_stopped_before_its_answer_is_never_announced_even_if_started_first() {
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
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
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
        entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_001_000_i64, "item": item}})));
    }
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("tool-call-token", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
/// before the first turn (lane E2's usage freshness). The read is written before anything the
/// actor sends; its answer reaches the host as a session-level ProviderUsage.
#[tokio::test]
async fn a_session_reads_its_accounts_limits_as_it_opens() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 99, "method": "account/rateLimits/read"}),
    ));
    entries.push(emit(json!({"id": 99, "result": {"rateLimits": {
        "limitId": "codex", "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 1_795_960_000}}}})));
    let t = synthetic("usage-read", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let events = until(&mut h, |e| matches!(e, EngineEvent::ProviderUsage { .. })).await;
    let Some(EngineEvent::ProviderUsage { usage }) = events.last() else {
        panic!("{events:#?}");
    };
    assert_eq!(usage.windows.len(), 1, "{usage:?}");
    assert_eq!(usage.windows[0].used_percent, 42.0);
    finish(h).await;
}

/// The session's route read as a recording expects it.
fn route_read(id: u64) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": id, "method": "config/read", "params": {"cwd": "/w"}}),
        wildcards: vec!["/params/cwd".into()],
    }
}

/// A session open whose limits Codex reports as used up: the route read, then the account's
/// limits (a read answer and an update) before the route answer, so a driver that does not wait
/// for the route would report them first.
fn exhausted_open(config: Value) -> Transcript {
    exhausted_open_answering(json!({"id": 98, "result": {"config": config, "origins": {}}}))
}

fn exhausted_open_answering(route_answer: Value) -> Transcript {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.push(route_read(98));
    entries.push(expect(
        json!({"id": 99, "method": "account/rateLimits/read"}),
    ));
    let used_up = json!({"limitId": "codex",
        "primary": {"usedPercent": 100, "windowDurationMins": 10080, "resetsAt": 1_795_960_000}});
    entries.push(emit(json!({"id": 99, "result": {"rateLimits": used_up}})));
    entries.push(emit(
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": used_up}}),
    ));
    entries.push(emit(route_answer));
    synthetic("usage-route", entries)
}

/// The first rate limits a session reports (whether as a routed reading), and that it reports
/// nothing after them.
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

/// OpenCodex (or any endpoint that is not OpenAI's) serves the session from its own accounts:
/// the Codex sign-in's limits never become the instance's, and what the host held for them is
/// replaced by an unavailable reading naming the route (owner report 2026-12-08: a "weekly limit
/// used up" banner on a thread ocx served).
#[tokio::test]
async fn a_session_routed_away_from_openai_never_reports_the_sign_ins_limits() {
    let t = exhausted_open(json!({"openai_base_url": "http://127.0.0.1:10100/v1"}));
    let h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let (routed, usage) = only_usage(h).await;
    assert!(routed, "{usage:?}");
    assert_eq!(
        usage.status,
        Some(goat2_contracts::ProviderUsageStatus::Unavailable),
        "{usage:?}"
    );
    assert!(usage.windows.is_empty(), "{usage:?}");
    let detail = usage.status_detail.unwrap_or_default();
    assert!(detail.contains("http://127.0.0.1:10100"), "{detail}");
}

/// A custom model provider routes away from OpenAI too, and OPENAI_BASE_URL in the session's
/// environment routes Codex's built-in provider when the config sets no endpoint.
#[tokio::test]
async fn a_custom_provider_or_openai_base_url_env_routes_the_session() {
    let custom = exhausted_open(json!({
        "model_provider": "gateway",
        "model_providers": {"gateway": {"name": "Gateway", "base_url": "https://gw.example/v1"}}
    }));
    let h = start(&custom, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let (routed, usage) = only_usage(h).await;
    assert!(routed, "{usage:?}");
    assert!(usage.windows.is_empty(), "{usage:?}");
    assert!(
        usage
            .status_detail
            .unwrap_or_default()
            .contains("https://gw.example"),
        "custom provider"
    );

    let env = exhausted_open(json!({}));
    let h = start(&env, RuntimeMode::ApprovalRequired, None, |o| {
        o.env_set
            .push(("OPENAI_BASE_URL".into(), "http://127.0.0.1:10100/v1".into()));
    })
    .await;
    let (routed, usage) = only_usage(h).await;
    assert!(routed, "{usage:?}");
    assert!(usage.windows.is_empty(), "{usage:?}");
    assert!(
        usage
            .status_detail
            .unwrap_or_default()
            .contains("http://127.0.0.1:10100"),
        "env route"
    );
}

/// Codex's own service (no endpoint, or OpenAI's set explicitly, which wins over the env) keeps
/// the sign-in's limits: they gate the session, so the banner may show them.
#[tokio::test]
async fn a_session_on_openai_reports_the_sign_ins_limits_once_the_route_is_known() {
    a_session_on_openai().await;
}

/// A route read Codex refuses decides nothing: the sign-in's limits are not reported, and what the
/// host held is replaced by an unavailable reading (no banner for limits that may not apply).
#[tokio::test]
async fn an_unreadable_route_reports_no_sign_in_limits() {
    let t = exhausted_open_answering(
        json!({"id": 98, "error": {"code": -32603, "message": "config unavailable"}}),
    );
    let h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let (routed, usage) = only_usage(h).await;
    assert!(!routed, "{usage:?}");
    assert_eq!(
        usage.status,
        Some(goat2_contracts::ProviderUsageStatus::Unavailable),
        "{usage:?}"
    );
    assert!(usage.windows.is_empty(), "{usage:?}");
}

async fn a_session_on_openai() {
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
        assert!(!routed, "{config}: {usage:?}");
        assert_eq!(usage.status, None, "{config}: {usage:?}");
        assert_eq!(usage.windows.len(), 1, "{config}: {usage:?}");
        assert_eq!(usage.windows[0].used_percent, 100.0, "{config}");
    }
}

/// Codex `error` with `willRetry` for the owned turn reaches the host as
/// `EngineEvent::ProviderRetry` with the cause and attempt (P0 "A turn waits forever when the model
/// never answers"; v1 CodexAdapterV2.ts:4121); one for another turn is not the run's.
#[tokio::test]
async fn a_retry_error_notification_emits_provider_retry() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let turn_id = recorded_turn(&t);
    let thread_id = recorded_thread(&t);
    let retry = |turn: &str, message: &str| {
        emit(json!({
            "method": "error",
            "params": {
                "threadId": thread_id,
                "turnId": turn,
                "willRetry": true,
                "error": {
                    "message": message,
                    "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}}
                }
            }
        }))
    };
    entries.insert(complete_pos, retry(&turn_id, "Reconnecting... 2/5"));
    entries.insert(complete_pos, retry("another-turn", "Reconnecting... 1/5"));
    entries.insert(complete_pos, retry(&turn_id, "Reconnecting... 1/5"));
    let t = synthetic("provider-retry", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let started = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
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
            (
                turn_id.clone(),
                ProviderFailureClass::TransportError,
                2,
                Some(5)
            ),
        ]
    );
    finish(h).await;
}

/// Codex `thread/tokenUsage/updated` notifications for the owned turn reach the host as
/// `EngineEvent::TokenUsage` with both current context fill (`last`) and thread totals (`total`).
#[tokio::test]
async fn token_usage_updated_notification_emits_engine_token_usage() {
    let t = load("codex-0.167.0/basic.json");
    let mut entries = t.entries.clone();
    let complete_pos = entries
        .iter()
        .position(|e| method_of(e) == Some("turn/completed"))
        .expect("turn/completed");
    let turn_id = recorded_turn(&t);
    let thread_id = recorded_thread(&t);
    entries.insert(
        complete_pos,
        emit(json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": thread_id,
                "turnId": turn_id,
                "tokenUsage": {
                    "total": {
                        "totalTokens": 4200,
                        "inputTokens": 4000,
                        "cachedInputTokens": 1500,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": 200,
                        "reasoningOutputTokens": 40
                    },
                    "last": {
                        "totalTokens": 2100,
                        "inputTokens": 2000,
                        "cachedInputTokens": 1000,
                        "cacheWriteInputTokens": 0,
                        "outputTokens": 100,
                        "reasoningOutputTokens": 20
                    },
                    "modelContextWindow": 258400
                }
            }
        })),
    );
    let t = synthetic("token-usage", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let started = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let events = until(&mut h, is_finished).await;
    let usage = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::TokenUsage { turn_id: t, usage } => Some((t.as_deref(), usage)),
            _ => None,
        })
        .expect("EngineEvent::TokenUsage emitted");
    assert_eq!(usage.0, Some(turn_id.as_str()));
    assert_eq!(usage.1.used_tokens, 2100);
    assert_eq!(usage.1.total_processed_tokens, Some(4200));
    assert_eq!(usage.1.max_tokens, Some(258400));
    assert_eq!(usage.1.cached_input_tokens, Some(1500));
    assert_eq!(usage.1.last_cached_input_tokens, Some(1000));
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
    // v1 registerSubagentThreads / reportSubagentProgress / the child's final answer as result
    // (CodexAdapterV2.ts:2011-2025, 2515-2545, 4825-4840 @916b5ccc1b2).
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(item_event(
        "item/started",
        &thread,
        &turn,
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    // The child's own thread and turn start before the spawn call completes.
    entries.push(child_active("child-1"));
    entries.push(child_turn_started("child-1", "ct-1"));
    entries.push(item_event(
        "item/completed",
        &thread,
        &turn,
        spawn_call(
            "spawn-1",
            "completed",
            &thread,
            &["child-1"],
            json!({"child-1": {"status": "running", "message": null}}),
        ),
    ));
    entries.push(item_event("item/started", "child-1", "ct-1", json!({"type": "commandExecution", "id": "c1", "command": "ls -la", "status": "inProgress"})));
    entries.push(item_event("item/completed", "child-1", "ct-1", json!({"type": "agentMessage", "id": "m1", "text": "There are 42 files.", "phase": "final_answer"})));
    entries.push(turn_completed("child-1", "ct-1", "completed"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("subagent-lifecycle", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    let items = subagent_items(&events);
    assert_eq!(items.len(), 3, "{events:#?}");
    assert!(
        items
            .iter()
            .all(|(_, t, i)| *t == turn && i.id.as_str() == "spawn-1:child-1")
    );
    let (live, _, first) = &items[0];
    assert!(*live);
    assert_eq!(first.status, TurnItemStatus::Running);
    assert_eq!(
        subagent_fields(first),
        ("child-1", "Count the files", None, None)
    );
    let (live, _, working) = &items[1];
    assert!(*live);
    assert_eq!(subagent_fields(working).2, Some("ls -la"));
    let (live, _, done) = &items[2];
    assert!(!*live);
    assert_eq!(done.status, TurnItemStatus::Completed);
    assert_eq!(
        done.ordinal, first.ordinal,
        "the row keeps the spawn call's place"
    );
    assert_eq!(subagent_fields(done).3, Some("There are 42 files."));
    // The child's command and the spawn call are no items of their own.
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
    // A child's turn and status are not this thread's: the next GOAT start goes out while the
    // child still works (before, its turn/started counted as a turn GOAT did not start and the
    // start was refused), and the child's end is stored in the turn that spawned it.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let template = t
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(item_event(
        "item/started",
        &thread,
        &turn,
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    entries.push(item_event(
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
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.push(child_active("child-1"));
    entries.push(child_turn_started("child-1", "ct-1"));
    entries.extend(later_turn(&template, 60, &thread, "turn-2"));
    entries.push(item_event("item/completed", "child-1", "ct-1", json!({"type": "agentMessage", "id": "m1", "text": "Done counting.", "phase": "final_answer"})));
    entries.push(turn_completed("child-1", "ct-1", "completed"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "turn-2", "completed"));
    let t = synthetic("subagent-outlives-turn", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let first = until(&mut h, is_finished).await;
    let items = subagent_items(&first);
    assert!(items.iter().all(|(live, _, _)| *live), "{first:#?}");
    // Wait until the child's turn is running, then start the next GOAT turn.
    let mut seen = first;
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
    let items = subagent_items(&events);
    let (live, origin, done) = items.last().expect("the subagent ends").clone();
    assert!(!live, "{events:#?}");
    assert_eq!(origin, turn, "stored in the turn that spawned it");
    assert_eq!(done.status, TurnItemStatus::Completed);
    assert_eq!(subagent_fields(&done).3, Some("Done counting."));
    finish(h).await;
}

#[tokio::test]
async fn one_subagent_is_stopped_and_its_parent_turn_goes_on() {
    let t = load("codex-0.167.0/basic.json");
    let (thread, turn) = (recorded_thread(&t), recorded_turn(&t));
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let receivers = ["child-1", "child-2"];
    entries.push(item_event(
        "item/started",
        &thread,
        &turn,
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    entries.push(child_turn_started("child-1", "ct-1"));
    entries.push(child_turn_started("child-2", "ct-2"));
    entries.push(item_event(
        "item/completed",
        &thread,
        &turn,
        spawn_call("spawn-1", "completed", &thread, &receivers, json!({})),
    ));
    entries.push(Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": 900, "method": "turn/interrupt", "params": {"threadId": "child-1", "turnId": "ct-1"}}),
        wildcards: vec!["/id".into()],
    });
    entries.push(emit(json!({"id": 900, "result": {}})));
    entries.push(turn_completed("child-1", "ct-1", "interrupted"));
    entries.push(turn_completed("child-2", "ct-2", "completed"));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("subagent-stop-one", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    until(&mut h, |e| matches!(e, EngineEvent::ItemStarted { item, .. } if item.id.as_str() == "spawn-1:child-2")).await;
    let not_working = |answer| matches!(answer, Err(goat2_engine_api::EngineError::Unavailable(_)));
    assert!(not_working(h.session.stop_subagent("child-9").await));
    h.session.stop_subagent("child-1").await.unwrap();
    let events = until(&mut h, is_finished).await;
    let reported = |id: &str| {
        let mut ends = events.iter().filter_map(|event| match event {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                ..
            } if subagent_id == id && *status != TurnItemStatus::Running => Some(status.clone()),
            _ => None,
        });
        ends.next_back()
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
    // v1 Stop (codexSubagents.ts, #1636 #1643): the turn's running child turns are interrupted
    // with it, a child that ran no turn yet ends interrupted with the turn, and a child turn
    // that starts after the Stop is interrupted.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let interrupt = |id: u64, thread: &str, turn: &str| Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": id, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": turn}}),
        wildcards: vec!["/id".into()],
    };
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(item_event(
        "item/started",
        &thread,
        &turn,
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    entries.push(child_turn_started("child-1", "ct-1"));
    entries.push(item_event(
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
    ));
    entries.push(interrupt(900, &thread, &turn));
    entries.push(interrupt(901, "child-1", "ct-1"));
    entries.push(emit(json!({"id": 900, "result": {}})));
    entries.push(emit(json!({"id": 901, "result": {}})));
    entries.push(turn_completed("child-1", "ct-1", "interrupted"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    entries.push(child_turn_started("child-2", "ct-2"));
    entries.push(interrupt(902, "child-2", "ct-2"));
    entries.push(emit(json!({"id": 902, "result": {}})));
    // Seen only once the late interrupt went out.
    entries.push(emit(
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
        "limitId": "codex", "primary": {"usedPercent": 5, "windowDurationMins": 300}}}}),
    ));
    let t = synthetic("subagent-stop", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
                turn.clone(),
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
    assert!(
        subagent_items(&after).is_empty(),
        "the late turn is stopped, not shown: {after:#?}"
    );
    finish(h).await;
}

/// Owner data rule 2026-12-01: a finished command or tool carries its output while the session
/// lives (the host keeps it in the thread's blobs), after the live output rule: the session's
/// GOAT MCP token never shows in it.
#[tokio::test]
async fn a_finished_command_and_tool_carry_their_output_without_the_session_token() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    let token = "test-token-0123456789abcdef";
    for item in [
        json!({"type": "commandExecution", "id": "cmd", "command": "env", "status": "completed", "exitCode": 0,
            "aggregatedOutput": format!("GOAT_TOKEN={token}\nok\n")}),
        json!({"type": "mcpToolCall", "id": "mcp", "server": "s", "tool": "t", "status": "completed", "arguments": {},
            "result": {"content": [{"type": "text", "text": format!("said {token}")}]}}),
    ] {
        entries.push(emit(json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "completedAtMs": 1_795_953_001_000_i64, "item": item}})));
    }
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic("tool-output-kept", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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

/// v1 approvalOwnerCodexTurn (CodexAdapterV2.ts:485-498, 3590) @ 916b5ccc1b2: a native subagent's
/// approval shows in the GOAT turn its work runs under, its session allowance is its own thread's
/// (v1 sessionAllowance by native thread id, :1160-1171), and once no GOAT turn runs it is a
/// session-level request instead of Codex's "no active turn context" error (audit #14).
#[tokio::test]
async fn a_subagents_approval_reaches_the_person_in_the_running_turn_or_the_session() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(item_event(
        "item/started",
        &thread,
        &turn,
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    entries.push(item_event(
        "item/completed",
        &thread,
        &turn,
        spawn_call("spawn-1", "completed", &thread, &["child-1"], json!({})),
    ));
    entries.push(child_turn_started("child-1", "ct-1"));
    let approval = |id: u64, item: &str| {
        emit(
            json!({"id": id, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "child-1", "turnId": "ct-1", "itemId": item, "startedAtMs": 1, "command": "ls"}}),
        )
    };
    entries.push(approval(9, "c-9"));
    entries.push(expect(
        json!({"id": 9, "result": {"decision": "acceptForSession"}}),
    ));
    // The child's own session allowance answers its next command at once.
    entries.push(approval(10, "c-10"));
    entries.push(expect(
        json!({"id": 10, "result": {"decision": "acceptForSession"}}),
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    // No GOAT turn runs now: the child's file change is a session-level request.
    entries.push(emit(
        json!({"id": 11, "method": "item/fileChange/requestApproval", "params": {
        "threadId": "child-1", "turnId": "ct-1", "itemId": "fc-11"}}),
    ));
    entries.push(expect(json!({"id": 11, "result": {"decision": "decline"}})));
    // Sent only once the fake saw that answer.
    entries.push(emit(
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
        "limitId": "codex", "primary": {"usedPercent": 5, "windowDurationMins": 300}}}}),
    ));
    let t = synthetic("subagent-approvals", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let opened = until(&mut h, |e| matches!(e, EngineEvent::RequestOpened { .. })).await;
    let Some(EngineEvent::RequestOpened {
        turn_id, key, kind, ..
    }) = opened.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(
        turn_id, turn,
        "shown in the GOAT turn the subagent works under"
    );
    assert_eq!(kind, RequestKind::Approval);
    let answer = |outcome| RequestAnswer {
        outcome,
        text: None,
        answers: None,
    };
    h.session
        .answer_request(&key, answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    let rest = until(&mut h, |e| {
        matches!(e, EngineEvent::SessionRequestOpened { .. })
    })
    .await;
    assert!(
        !rest
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
        "the second command was answered by the child's allowance: {rest:#?}"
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
    assert_eq!(kind, RequestKind::Approval);
    assert!(item.is_some());
    h.session
        .answer_request(&key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut h, |e| matches!(e, EngineEvent::ProviderUsage { .. })).await;
    // The working subagent ends with the process before Exited (src/subagents.rs end_all).
    h.session.shutdown().await;
    let end = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(
        matches!(end.last(), Some(EngineEvent::Exited { reason }) if reason == "shut down by GOAT")
    );
}

#[tokio::test]
async fn config_read_emits_native_code_mode_detected_for_true_and_false() {
    for flag in [true, false] {
        let t = basic_with_config(
            json!({"result": {"config": {"model_reasoning_summary": "detailed", "features": {"code_mode": flag}}}}),
            "detailed",
        );
        let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
        accepted(
            h.session
                .start_turn(
                    input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                    &settings(RuntimeMode::ApprovalRequired),
                )
                .await,
        );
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
        assert_eq!(
            detected,
            vec![(flag, "codex_config_read".to_string())],
            "flag={flag}, events={events:#?}"
        );
        finish(h).await;
    }

    // Absent features.code_mode does not emit NativeCodeModeDetected so the host static table
    // default applies cleanly.
    let t = basic_with_config(
        json!({"result": {"config": {"model_reasoning_summary": "detailed"}}}),
        "detailed",
    );
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::NativeCodeModeDetected { .. })),
        "unexpected NativeCodeModeDetected when features.code_mode is absent: {events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn image_view_completed_item_carries_raster_image_output_block() {
    let dir =
        std::env::temp_dir().join(format!("goat2-codex-engine-imgview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png_path = dir.join("after-list.png");
    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&png_path, png_bytes).unwrap();

    let recorded = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recorded);
    let turn = recorded_turn(&recorded);
    let mut entries = entries_until(&recorded, |e| method_of(e) == Some("turn/started"));
    entries.push(emit(json!({"method": "item/completed", "params": {
        "threadId": thread,
        "turnId": turn,
        "item": {
            "type": "imageView",
            "id": "exec-view-1",
            "path": png_path.to_str().unwrap(),
        }
    }})));
    entries.push(emit(json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "items": [], "status": "completed", "error": null}}})));

    let mut h = start(
        &synthetic("image-view-output", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["type"], "image");
    assert_eq!(blocks[0]["mimeType"], "image/png");
    assert!(blocks[0]["data"].as_str().is_some_and(|s| !s.is_empty()));
    finish(h).await;
    let _ = std::fs::remove_dir_all(&dir);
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
    emit(
        json!({"method": "thread/goal/updated", "params": {"threadId": thread, "turnId": null,
        "goal": {"threadId": thread, "objective": "keep going", "status": status, "tokenBudget": null,
            "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1}}}),
    )
}

fn goal_pause(rpc: u64, thread: &str) -> Vec<Entry> {
    vec![
        expect(
            json!({"id": rpc, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}}),
        ),
        emit(
            json!({"id": rpc, "result": {"goal": {"threadId": thread, "objective": "keep going", "status": "paused",
            "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 2}}}),
        ),
    ]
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
    entries.push(startup_goal_read(&thread, 901));
    entries.push(emit(json!({"id":901,"result":{"goal":{"objective":"Start", "status":"paused", "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0}}})));
    let mut h = start(
        &synthetic("goal-start-read", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let seen = until(&mut h, |event| {
        matches!(event, EngineEvent::GoalUpdated { .. })
    })
    .await;
    assert!(
        matches!(seen.last(), Some(EngineEvent::GoalUpdated { goal: Some(goal) }) if goal.objective == "Start" && goal.status == goat2_contracts::ProviderGoalStatus::Paused)
    );
    h.session.shutdown().await;
    until(&mut h, |event| matches!(event, EngineEvent::Exited { .. })).await;
}

#[tokio::test]
async fn goal_resume_read_reconciles_present_and_absent_goals() {
    for present in [true, false] {
        let recording = load("codex-0.167.0/resume.json");
        let thread = recorded_thread(&recording);
        let mut entries = entries_until(
            &recording,
            |entry| matches!(entry, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
        );
        entries.push(startup_goal_read(&thread, 901));
        let goal = if present {
            json!({"objective":"Restore", "status":"paused", "tokenBudget":null, "tokensUsed":4, "timeUsedSeconds":2})
        } else {
            Value::Null
        };
        entries.push(emit(json!({"id":901, "result":{"goal":goal}})));
        let mut h = start(
            &synthetic("goal-resume-reconcile", entries),
            RuntimeMode::ApprovalRequired,
            Some(&thread),
            |_| {},
        )
        .await;
        let events = until(&mut h, |event| {
            matches!(event, EngineEvent::GoalUpdated { .. })
        })
        .await;
        assert!(
            matches!(events.last(), Some(EngineEvent::GoalUpdated { goal }) if goal.as_ref().map(|g| g.objective.as_str()) == present.then_some("Restore"))
        );
        h.session.shutdown().await;
        until(&mut h, |event| matches!(event, EngineEvent::Exited { .. })).await;
    }
}

#[tokio::test]
async fn goal_resume_notification_wins_over_stale_goal_read() {
    let recording = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(
        &recording,
        |entry| matches!(entry, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    entries.push(startup_goal_read(&thread, 901));
    entries.push(goal_updated(&thread, "active"));
    entries.push(emit(json!({"id":901, "result":{"goal":{"objective":"stale", "status":"paused", "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0}}})));
    entries.push(expect(
        json!({"id":902, "method":"thread/goal/get", "params":{"threadId":thread}}),
    ));
    entries.push(emit(json!({"id":902, "result":{"goal":{"objective":"keep going", "status":"active", "tokenBudget":null, "tokensUsed":0, "timeUsedSeconds":0}}})));
    let mut h = start(
        &synthetic("goal-resume-race", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |_| {},
    )
    .await;
    let mut seen = until(&mut h, |event| {
        matches!(event, EngineEvent::GoalUpdated { .. })
    })
    .await;
    accepted(
        h.session
            .start_turn(
                input("goal-barrier", "/goal"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    seen.extend(until(&mut h, is_finished).await);
    h.session.shutdown().await;
    seen.extend(until(&mut h, |event| matches!(event, EngineEvent::Exited { .. })).await);
    let goals: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            EngineEvent::GoalUpdated { goal: Some(goal) } => Some(goal),
            _ => None,
        })
        .collect();
    assert!(!goals.is_empty());
    assert!(
        goals.iter().all(|goal| goal.objective == "keep going"
            && goal.status == goat2_contracts::ProviderGoalStatus::Active),
        "{goals:?}"
    );
}

#[tokio::test]
async fn goal_resume_unsupported_read_does_not_clear_a_notification() {
    let recording = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(
        &recording,
        |entry| matches!(entry, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    entries.push(startup_goal_read(&thread, 901));
    entries.push(emit(
        json!({"id":901, "error":{"code":-32601,"message":"Method not found"}}),
    ));
    entries.push(goal_updated(&thread, "active"));
    let mut h = start(
        &synthetic("goal-resume-unsupported", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |_| {},
    )
    .await;
    let mut seen = until(&mut h, |event| {
        matches!(event, EngineEvent::GoalUpdated { goal: Some(_) })
    })
    .await;
    h.session.shutdown().await;
    seen.extend(until(&mut h, |event| matches!(event, EngineEvent::Exited { .. })).await);
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, EngineEvent::GoalUpdated { goal: None }))
    );
}

#[tokio::test]
async fn goal_notifications_map_deduplicate_and_clear() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(goal_updated(&thread, "usageLimited"));
    entries.push(goal_updated(&thread, "usageLimited"));
    entries.push(emit(
        json!({"method":"thread/goal/cleared", "params":{"threadId":thread}}),
    ));
    entries.push(marker(1));
    let mut h = start(
        &synthetic("goal-project-notifications", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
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
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(marker(1));
    for rpc in [3, 4] {
        entries.push(expect(
            json!({"id":rpc,"method":"thread/goal/get","params":{"threadId":thread}}),
        ));
        entries.push(emit(json!({"id":rpc,"result":{"goal":{"objective":"keep going","status":"paused","tokenBudget":null,"tokensUsed":0,"timeUsedSeconds":0}}})));
    }
    let mut h = start(
        &synthetic("goal-ack-retry", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let first = until_marker(&mut h).await;
    let goal = first
        .iter()
        .find_map(|event| match event {
            EngineEvent::GoalUpdated { goal } => Some(goal.clone()),
            _ => None,
        })
        .expect("initial goal");
    h.session.goal_recorded(goal.clone(), false);
    accepted(
        h.session
            .start_turn(
                input("retry-goal", "/goal"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let retry = until(&mut h, is_finished).await;
    assert!(
        retry.iter().any(
            |event| matches!(event, EngineEvent::GoalUpdated { goal: value } if value == &goal)
        )
    );
    h.session.goal_recorded(goal, true);
    accepted(
        h.session
            .start_turn(
                input("same-goal", "/goal"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let unchanged = until(&mut h, is_finished).await;
    assert!(
        !unchanged
            .iter()
            .any(|event| matches!(event, EngineEvent::GoalUpdated { .. }))
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_show_returns_a_completed_message_without_starting_a_native_turn() {
    for present in [false, true] {
        let recording = load("codex-0.167.0/basic.json");
        let thread = recorded_thread(&recording);
        let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
        entries.push(expect(
            json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        let goal = if present {
            json!({"threadId": thread, "objective": "keep going", "status": "paused", "tokenBudget": null,
                "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1})
        } else {
            Value::Null
        };
        entries.push(emit(json!({"id": 3, "result": {"goal": goal}})));
        let mut h = start(
            &synthetic("goal-show", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let turn = accepted(
            h.session
                .start_turn(
                    input("goal-input", "/goal"),
                    &settings(RuntimeMode::ApprovalRequired),
                )
                .await,
        );
        let events = until(&mut h, is_finished).await;
        assert!(events.iter().any(|event| matches!(event,
            EngineEvent::GoalUpdated { goal: Some(goal) } if present && goal.objective == "keep going"
        )) || !present, "a goal read must publish the provider goal");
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
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let prefix = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    let mut first_entries = prefix.clone();
    for id in [3, 4] {
        first_entries.push(expect(
            json!({"id": id, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        first_entries.push(emit(json!({"id": id, "result": {"goal": null}})));
    }
    let mut first = start(
        &synthetic("goal-ids-first", first_entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let first_turn = accepted(
        first
            .session
            .start_turn(input("input-one", "/goal"), &approval)
            .await,
    );
    let first_events = until(&mut first, is_finished).await;
    let first_item = first_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.id.to_string()),
            _ => None,
        })
        .unwrap();
    let second_turn = accepted(
        first
            .session
            .start_turn(input("input-two", "/goal"), &approval)
            .await,
    );
    let second_events = until(&mut first, is_finished).await;
    let second_item = second_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.id.to_string()),
            _ => None,
        })
        .unwrap();
    finish(first).await;
    let mut next_entries = prefix;
    next_entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    next_entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    let mut next = start(
        &synthetic("goal-ids-restart", next_entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let restarted_turn = accepted(
        next.session
            .start_turn(input("input-two", "/goal"), &approval)
            .await,
    );
    let restarted_events = until(&mut next, is_finished).await;
    let restarted_item = restarted_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.id.to_string()),
            _ => None,
        })
        .unwrap();
    assert_ne!(first_turn, restarted_turn);
    assert_ne!(first_item, restarted_item);
    assert_eq!(second_turn, restarted_turn);
    assert_eq!(second_item, restarted_item);
    finish(next).await;
}

#[tokio::test]
async fn goal_show_rejects_a_malformed_goal_read() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {}})));
    let h = start(
        &synthetic("malformed-goal", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    assert!(matches!(
        h.session
            .start_turn(
                input("goal-input", "/goal"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::Declined { .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_show_rejects_an_unknown_status() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(
        json!({"id": 3, "result": {"goal": {"objective": "keep going", "status": "invented"}}}),
    ));
    let h = start(
        &synthetic("unknown-goal-status", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    assert!(matches!(
        h.session
            .start_turn(
                input("goal-input", "/goal"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::Declined { .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_resume_without_a_goal_reports_none() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("resume-no-goal", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    accepted(
        h.session
            .start_turn(
                input("goal-input", "/goal resume"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|event| matches!(event, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "No goal is set."))));
    finish(h).await;
}

#[tokio::test]
async fn goal_set_does_not_mutate_while_an_unowned_turn_runs() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("goal-busy", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until_marker(&mut h).await;
    assert!(matches!(
        h.session
            .start_turn(
                input("goal-input", "/goal keep going"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::RefusedUnowned { .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn goal_set_failure_after_clearing_old_goal_has_unknown_outcome() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(
        json!({"id": 3, "result": {"goal": {"objective": "old", "status": "paused"}}}),
    ));
    entries.push(expect(
        json!({"id": 4, "method": "thread/goal/clear", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 4, "result": {"cleared": true}})));
    entries.push(expect(json!({"id": 5, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "new", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 5, "error": {"code": -32603, "message": "set refused"}}),
    ));
    let mut h = start(
        &synthetic("goal-clear-then-refuse", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let result = h
        .session
        .start_turn(
            input("goal-input", "/goal new"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    let events = until(&mut h, |event| {
        matches!(event, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::GoalUpdated { goal: None })
    ));
    finish(h).await;
}

fn prepared_goal_prefix() -> (Vec<Entry>, String) {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "new", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    (entries, thread)
}

#[tokio::test]
async fn goal_stop_after_preparing_paused_goal_has_unknown_outcome() {
    let (mut entries, thread) = prepared_goal_prefix();
    entries.push(expect(json!({"id": 5, "method": "config/read", "params": {"cwd": "ignored", "includeLayers": false}})));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 6, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 5, "result": {"config": {}}})));
    entries.push(emit(json!({"id": 6, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("goal-stop-after-set", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let (result, ()) = tokio::join!(
        session.start_turn(input("first", "/goal new"), &approval),
        async {
            loop {
                if matches!(
                    tokio::time::timeout(Duration::from_secs(10), events.recv())
                        .await
                        .expect("marker"),
                    Some(EngineEvent::ProviderUsage { .. })
                ) {
                    break;
                }
            }
            session.interrupt("any").await.unwrap();
        }
    );
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("second", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_start_refused_after_preparing_paused_goal_has_unknown_outcome() {
    let recording = load("codex-0.167.0/basic.json");
    let (mut entries, _) = prepared_goal_prefix();
    let mut basic = entries_until(&recording, |e| method_of(e) == Some("turn/start"));
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: new"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(emit(
        json!({"id": 6, "error": {"code": -32603, "message": "turn refused"}}),
    ));
    let h = start(
        &synthetic("goal-turn-refused", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "/goal new"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    finish(h).await;
}

/// What Codex was asked for one message: the goal it was told to keep, and the prompt's text.
/// Codex refuses the turn itself, which ends the exchange.
async fn goal_and_prompt(inputs: Vec<EngineInput>, goal: Option<&str>, prompt: &str) {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    let mut shift = 0;
    if let Some(objective) = goal {
        shift = 2;
        entries.push(expect(
            json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
        entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": objective, "status": "paused"}})));
        entries.push(emit(
            json!({"id": 4, "result": {"goal": {"objective": objective, "status": "paused"}}}),
        ));
    }
    let id_of = |entry: &Entry| match entry {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
            frame.get("id").and_then(Value::as_u64)
        }
        _ => None,
    };
    for mut entry in entries_until(&recording, |e| method_of(e) == Some("turn/start")) {
        let Some(id) = id_of(&entry).filter(|id| matches!(id, 3 | 4)) else {
            continue;
        };
        if let Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } = &mut entry {
            frame["id"] = json!(id + shift);
            if frame["method"] == "turn/start" {
                frame["params"]["input"][0]["text"] = json!(prompt);
            }
        }
        entries.push(entry);
    }
    entries.push(emit(
        json!({"id": 4 + shift, "error": {"code": -32603, "message": "turn refused"}}),
    ));
    let h = start(
        &synthetic("goal-and-prompt", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let result = h
        .session
        .start_turn(inputs, &settings(RuntimeMode::ApprovalRequired))
        .await;
    assert!(
        !matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
    // Fails when anything Codex was sent differs from the entries above.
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
        &format!(
            "This thread's goal is already set. Do not call create_goal. Start working on it now: ship it{added}"
        ),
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
    entries.push(emit(json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "active", "activeFlags": []}}})));
    entries.push(set_answer);
    entries.push(turns_list(5, &thread));
    entries.push(emit(json!({"id": 5, "result": {"data": []}})));
    let h = start(
        &synthetic("goal-guard-after-set", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let result = h
        .session
        .start_turn(
            input("goal-input", "/goal new"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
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
    entries.push(expect(
        json!({"id": 5, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 5, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("goal-foreign-during-set", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let result = h
        .session
        .start_turn(input("first", "/goal new"), &approval)
        .await;
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("second", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_process_exit_classifies_mutation_state() {
    for phase in ["read", "mutation", "after"] {
        let recording = load("codex-0.167.0/basic.json");
        let thread = recorded_thread(&recording);
        let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
        entries.push(expect(
            json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        if phase != "read" {
            entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
            entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "new", "status": "paused"}})));
            if phase == "after" {
                entries.push(emit(
                    json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
                ));
                entries.push(expect(json!({"id": 5, "method": "config/read", "params": {"cwd": "ignored", "includeLayers": false}})));
            }
        }
        entries.push(Entry::RuntimeExit {
            status: goat2_engine_codex::transcript::ExitKind::Error,
            error: None,
        });
        let mut h = start(
            &synthetic("goal-exit", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let result = h
            .session
            .start_turn(
                input("goal-input", "/goal new"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await;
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
    entries.push(expect(
        json!({"id": 50, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 50, "result": {"goal": null}})));
    let h = start(
        &synthetic("goal-unknown-busy", entries),
        RuntimeMode::ApprovalRequired,
        Some(&thread),
        |_| {},
    )
    .await;
    let result = h
        .session
        .start_turn(
            input("goal-input", "/goal work"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::RefusedUnowned { ref reason } if reason.contains("send /goal again when it ends")),
        "{result:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_set_refuses_a_stopped_turn_that_has_not_ended() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "foreign-goal"));
    entries.extend(goal_pause(3, &thread));
    entries.extend(turn_interrupt(4, &thread, "foreign-goal"));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 5, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 5, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("goal-stopped-busy", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goal-input", "/goal work"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::RefusedUnowned { ref reason } if reason.contains("send /goal again when it ends")),
        "{result:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn stopping_during_goal_read_cancels_without_a_mutation() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(marker(1));
    // The next start proves Stop settled the first while its read remains unanswered.
    entries.push(expect(
        json!({"id": 4, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(emit(json!({"id": 4, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("stop-goal-read", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let (result, ()) = tokio::join!(
        session.start_turn(input("first", "/goal objective"), &approval),
        async {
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
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("second", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_during_goal_mutation_sends_nothing_further() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "objective", "status": "paused"}})));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 5, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    entries.push(emit(json!({"id": 5, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("stop-goal-mutation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let (result, ()) = tokio::join!(
        session.start_turn(input("first", "/goal objective"), &approval),
        async {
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
        }
    );
    // The mutation was already written and may have taken effect before its reply.
    assert!(
        matches!(result, TurnStartResult::Unknown { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("second", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

fn pending_goal_activation_prefix() -> (Vec<Entry>, String, String) {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    (entries, thread, turn)
}

#[tokio::test]
async fn stopped_pending_activation_refuses_a_new_goal_until_paused() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 8, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 8, "result": {"goal": null}})));
    entries.push(emit(
        json!({"id": 7, "result": {"goal": {"status": "active"}}}),
    ));
    entries.push(expect(json!({"id": 9, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}})));
    entries.push(marker(2));
    entries.push(expect(
        json!({"id": 10, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(
        json!({"id": 9, "result": {"goal": {"status": "paused"}}}),
    ));
    entries.push(emit(json!({"id": 10, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("stopped-activation-new-goal", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let actual = accepted(
        h.session
            .start_turn(input("first", "/goal keep going"), &approval)
            .await,
    );
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    until(&mut h, is_finished).await;
    let result = h
        .session
        .start_turn(input("second", "/goal new"), &approval)
        .await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("show", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(input("third", "/goal new"), &approval)
        .await;
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    accepted(
        h.session
            .start_turn(input("show-again", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn stopped_old_activation_does_not_hold_a_new_ordinary_turn() {
    let (mut entries, thread, turn) = pending_goal_activation_prefix();
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.push(marker(1));
    let recording = load("codex-0.167.0/basic.json");
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 5);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!("hi");
                }
                if frame.get("id") == Some(&json!(9)) && frame.get("result").is_some() {
                    frame["result"]["turn"]["id"] = json!("ordinary-turn");
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(emit(
        json!({"id": 7, "result": {"goal": {"status": "active"}}}),
    ));
    entries.push(expect(json!({"id": 10, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}})));
    entries.push(marker(2));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "ordinary-turn", "completed"));
    entries.push(expect(
        json!({"id": 11, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(
        json!({"id": 10, "result": {"goal": {"status": "paused"}}}),
    ));
    entries.push(emit(json!({"id": 11, "result": {"goal": null}})));
    let mut h = start(
        &synthetic("stopped-activation-ordinary", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let actual = accepted(
        h.session
            .start_turn(input("goat-input-1", "/goal keep going"), &approval)
            .await,
    );
    until_marker(&mut h).await;
    h.session.interrupt(&actual).await.unwrap();
    until(&mut h, is_finished).await;
    let ordinary = accepted(
        h.session
            .start_turn(input("ordinary", "hi"), &approval)
            .await,
    );
    assert_eq!(ordinary, "ordinary-turn");
    until_marker(&mut h).await;
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == "ordinary-turn")
    );
    accepted(
        h.session
            .start_turn(input("show", "/goal"), &approval)
            .await,
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_while_goal_activation_is_in_flight_pauses_it_after_the_answer() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    entries.push(marker(1));
    entries.extend(turn_interrupt(8, &thread, &turn));
    entries.push(emit(
        json!({"id": 7, "result": {"goal": {"status": "active"}}}),
    ));
    entries.extend(goal_pause(9, &thread));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    let mut h = start(
        &synthetic("stop-goal-activation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let actual = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "/goal keep going"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    entries.push(marker(1));
    entries.extend(turn_interrupt(8, &thread, &turn));
    entries.push(emit(
        json!({"id": 7, "error": {"code": -32603, "message": "activation refused"}}),
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    let diagnostics = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&diagnostics);
    let mut h = start(
        &synthetic("stop-failed-goal-activation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| {
            o.diagnostics = Some(Arc::new(move |d| {
                sink.lock().unwrap().push(d);
                true
            }))
        },
    )
    .await;
    let actual = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "/goal keep going"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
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
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.extend(turn_interrupt(7, &thread, &turn));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    let scratch = test_home().join(".cache/goat2/scratch/goal-stop-before-activation");
    std::fs::create_dir_all(&scratch).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Scratch(scratch.join(format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&dir.0).unwrap();
    let ready = dir.0.join("ready");
    let release = dir.0.join("release");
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
            let limit = tokio::time::Instant::now() + Duration::from_secs(10);
            while !ready.exists() {
                assert!(
                    tokio::time::Instant::now() < limit,
                    "fake did not receive turn/start"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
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
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    entries.push(emit(
        json!({"id": 4, "result": {"goal": {"status": "paused"}}}),
    ));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    entries.push(emit(
        json!({"id": 7, "error": {"code": -32603, "message": "activation refused"}}),
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let mut h = start(
        &synthetic("failed-goal-activation", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let actual = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "/goal keep going"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text.contains("Could not activate the goal")))), "{events:#?}");
    assert_eq!(actual, turn);
    finish(h).await;
}

#[tokio::test]
async fn goal_resume_starts_a_configured_turn_before_activation() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    let goal = json!({"threadId": thread, "objective": "keep going", "status": "paused", "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1});
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": goal}})));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 1);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"] = json!([]);
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 6, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    entries.push(emit(
        json!({"id": 6, "result": {"goal": {"status": "active"}}}),
    ));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let mut h = start(
        &synthetic("resume-goal", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let actual = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "/goal resume"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    assert_eq!(actual, turn);
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn goal_set_starts_a_configured_turn_then_activates_and_holds_it() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let turn = recorded_turn(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": null}})));
    entries.push(expect(json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "objective": "keep going", "status": "paused"}})));
    let goal = json!({"threadId": thread, "objective": "keep going", "status": "paused", "tokenBudget": null,
        "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1});
    entries.push(emit(json!({"id": 4, "result": {"goal": goal}})));
    let mut basic = entries_until(
        &recording,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.get("id") == Some(&json!(4))),
    );
    basic.retain(|e| match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => frame
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == 3 || id == 4),
        _ => false,
    });
    for entry in &mut basic {
        match entry {
            Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                frame["id"] = json!(frame["id"].as_u64().unwrap() + 2);
                if frame["method"] == "turn/start" {
                    frame["params"]["input"][0]["text"] = json!(
                        "This thread's goal is already set. Do not call create_goal. Start working on it now: keep going"
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    entries.extend(basic);
    entries.push(expect(json!({"id": 7, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(marker(1));
    entries.push(expect(json!({"id": 8, "method": "turn/steer", "params": {"threadId": thread, "expectedTurnId": turn, "clientUserMessageId": "goal-check", "input": [{"type": "text", "text": "continue", "text_elements": []}]}})));
    entries.push(steer_taken(8, &turn));
    entries.push(emit(json!({"id": 7, "result": {"goal": {"threadId": thread, "objective": "keep going", "status": "active", "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 2}}})));
    // Wait for the client to observe GoalUpdated(Active) before emitting the continuation
    // completion burst, so goal_updated("complete") cannot be drained ahead of id=7 under load.
    entries.push(expect(json!({"id": 9, "method": "turn/steer", "params": {"threadId": thread, "expectedTurnId": turn, "clientUserMessageId": "goal-after-active", "input": [{"type": "text", "text": "keep going", "text_elements": []}]}})));
    entries.push(steer_taken(9, &turn));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(foreign_started(&thread, "goal-continuation"));
    entries.push(agent_message(
        &thread,
        "goal-continuation",
        "goal-continuation-message",
        "continued",
    ));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-continuation", "completed"));
    let mut h = start(
        &synthetic("goal-set", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let actual = accepted(
        h.session
            .start_turn(
                input("goat-input-1", "/goal keep going"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    assert_eq!(actual, turn);
    let before_activation = until_marker(&mut h).await;
    assert!(
        !before_activation
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { .. })),
        "transient goal leaked: {before_activation:?}"
    );
    assert!(matches!(
        h.session
            .steer(&turn, input("goal-check", "continue"))
            .await,
        SteerResult::Accepted
    ));
    let mut events = until(&mut h, |e| {
        matches!(
            e,
            EngineEvent::GoalUpdated { goal: Some(goal) }
                if goal.status == goat2_contracts::ProviderGoalStatus::Active
        )
    })
    .await;
    assert!(matches!(
        h.session
            .steer(&turn, input("goal-after-active", "keep going"))
            .await,
        SteerResult::Accepted
    ));
    events.extend(until(&mut h, is_finished).await);
    assert!(events.iter().any(|e| matches!(e, EngineEvent::GoalUpdated { goal: Some(goal) } if goal.status == goat2_contracts::ProviderGoalStatus::Active)));
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == "goal-continuation-message")), "{events:#?}");
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == &turn)
    );
    finish(h).await;
}

#[tokio::test]
async fn goal_pause_and_clear_use_goal_rpcs() {
    for command in ["pause", "clear"] {
        let recording = load("codex-0.167.0/basic.json");
        let thread = recorded_thread(&recording);
        let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
        let goal = json!({"threadId": thread, "objective": "keep going", "status": "active", "tokenBudget": null,
            "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 1});
        entries.push(expect(
            json!({"id": 3, "method": "thread/goal/get", "params": {"threadId": thread}}),
        ));
        entries.push(emit(json!({"id": 3, "result": {"goal": goal}})));
        if command == "pause" {
            entries.push(expect(
                json!({"id": 4, "method": "thread/goal/set", "params": {"threadId": thread, "status": "paused"}}),
            ));
            entries.push(emit(
                json!({"id": 4, "result": {"goal": {"threadId": thread, "objective": "keep going", "status": "paused",
                "tokenBudget": null, "tokensUsed": 0, "timeUsedSeconds": 0, "createdAt": 1, "updatedAt": 2}}}),
            ));
        } else {
            entries.push(expect(
                json!({"id": 4, "method": "thread/goal/clear", "params": {"threadId": thread}}),
            ));
            entries.push(emit(json!({"id": 4, "result": {"cleared": true}})));
        }
        let mut h = start(
            &synthetic("goal-control", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |_| {},
        )
        .await;
        let turn = accepted(
            h.session
                .start_turn(
                    input("goal-input", &format!("/goal {command}")),
                    &settings(RuntimeMode::ApprovalRequired),
                )
                .await,
        );
        let events = until(&mut h, is_finished).await;
        assert!(
            matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if turn_id == &turn)
        );
        finish(h).await;
    }
}

fn turn_interrupt(rpc: u64, thread: &str, turn: &str) -> Vec<Entry> {
    vec![
        expect(
            json!({"id": rpc, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": turn}}),
        ),
        emit(json!({"id": rpc, "result": {}})),
    ]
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
    // v1 CodexTurnStartGuard.ts:139-213 (dispatch with steer=true, CodexAdapterV2.ts:7281): the
    // start's input goes into the turn as turn/steer (no turn/start) and the run owns that turn.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    // Before the start: no run owns it, so the host never sees it.
    entries.push(agent_message(
        &thread,
        "foreign-turn",
        "msg-before",
        "unseen",
    ));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(3, "foreign-turn"));
    entries.push(agent_message(&thread, "foreign-turn", "msg-after", "seen"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    let t = synthetic("unowned-adopted", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert_eq!(accepted(result), "foreign-turn");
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
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(3, "foreign-turn"));
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "interrupted"));
    let t = synthetic("unowned-adopted-stopped", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    until_marker(&mut h).await;
    adopted_start(&mut h, "goat-input-1").await;
    h.session.interrupt("foreign-turn").await.unwrap();
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Interrupted }) if turn_id == "foreign-turn"),
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn a_refused_adopting_steer_waits_for_that_turn_and_then_starts() {
    // Owner 2026-12-04 (v1 failed here, CodexTurnStartGuard.ts:196-205): Codex refused the input
    // as a steer, so the start waits for the turn to end and then starts its own turn.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = t
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 3, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    entries.extend(later_turn(&template, 5, &thread, "own-turn"));
    let t = synthetic("unowned-refused-waits", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert_eq!(accepted(result), "own-turn");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

#[tokio::test]
async fn a_stop_while_a_start_waits_behind_a_refused_steer_interrupts_that_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 3, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    entries.push(marker(2));
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "interrupted"));
    entries.push(marker(3));
    let t = synthetic("unowned-refused-stopped", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    until_marker(&mut h).await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let (result, ()) = tokio::join!(
        session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            // The refusal reached the driver (marker 2 comes after it): the start now waits.
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("marker in time")
                    .expect("events open");
                if matches!(event, EngineEvent::ProviderUsage { .. }) {
                    break;
                }
            }
            session.interrupt("any").await.unwrap();
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    // The interrupt went out and the turn ended; nothing else was sent.
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn a_turn_that_ends_while_the_adopting_steer_is_out_still_ends_the_run() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    // The turn ends before Codex answers the steer that went into it.
    entries.push(agent_message(&thread, "foreign-turn", "msg-after", "seen"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    entries.push(steer_taken(3, "foreign-turn"));
    let t = synthetic("unowned-ends-during-steer", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, realtime).await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert_eq!(accepted(result), "foreign-turn");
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
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let turn = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/started"));
    entries.push(goal_updated(&thread, "active"));
    (entries, thread, turn)
}

async fn started_goal_turn(h: &mut EngineHandle) -> String {
    accepted(
        h.session
            .start_turn(
                input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    )
}

#[tokio::test]
async fn a_goal_continuation_turn_joins_the_run_under_its_turn_id() {
    // v1 goalHolds/goalRuns (CodexAdapterV2.ts:4044-4066, 5531-5575, 5955-5965): with the goal
    // active, the turn Codex starts by itself after the run's turn completes is the same run.
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(agent_message(&thread, &turn, "msg-1", "first"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(foreign_started(&thread, "goal-turn-2"));
    entries.push(agent_message(&thread, "goal-turn-2", "msg-2", "second"));
    // A steer by the run's turn id reaches the continuation turn.
    entries.push(expect(json!({"id": 5, "method": "turn/steer", "params": {
        "threadId": thread, "expectedTurnId": "goal-turn-2", "clientUserMessageId": "goat-input-2",
        "input": [{"type": "text", "text": "more", "text_elements": []}]}})));
    entries.push(steer_taken(5, "goal-turn-2"));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-turn-2", "completed"));
    let t = synthetic("goal-continuation", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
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
    ),);
    events.extend(until(&mut h, is_finished).await);
    assert_eq!(
        turn_ids(&events),
        [
            ("started".to_string(), turn.clone()),
            ("item msg-1".into(), turn.clone()),
            ("item msg-2".into(), turn.clone()),
            ("finished Done".into(), turn.clone()),
        ],
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn steer_between_goal_turns_waits_for_the_continuation() {
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.push(marker(1));
    let mut started = foreign_started(&thread, "goal-turn-2");
    if let Entry::EmitInbound { after_ms, .. } = &mut started[0] {
        *after_ms = Some(600);
    }
    entries.extend(started);
    entries.push(expect(json!({"id": 5, "method": "turn/steer", "params": {
        "threadId": thread, "expectedTurnId": "goal-turn-2", "clientUserMessageId": "goat-input-2",
        "input": [{"type": "text", "text": "more", "text_elements": []}]}})));
    entries.push(steer_taken(5, "goal-turn-2"));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-turn-2", "completed"));
    let t = synthetic("goal-steer-between-turns", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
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
    // v1 CODEX_GOAL_CONTINUATION_GRACE (CodexAdapterV2.ts:360, 5562-5620): no turn within the
    // grace pauses the goal and settles the run completed.
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(goal_pause(5, &thread));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(marker(1));
    let t = synthetic("goal-continuation-expired", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.goal_continuation_grace = Duration::from_millis(300);
    })
    .await;
    let run_turn = started_goal_turn(&mut h).await;
    let events = until(&mut h, is_finished).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == run_turn),
        "{events:#?}"
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn stopping_a_run_with_an_active_goal_pauses_the_goal_before_the_interrupt() {
    // v1 resolveGoalStopTarget (CodexAdapterV2.ts:6365-6435): pause, then interrupt.
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(marker(1));
    entries.extend(goal_pause(5, &thread));
    entries.extend(turn_interrupt(6, &thread, &turn));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "interrupted"));
    let t = synthetic("goal-stop", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let run_turn = started_goal_turn(&mut h).await;
    until_marker(&mut h).await;
    h.session.interrupt(&run_turn).await.unwrap();
    let events = until(&mut h, is_finished).await;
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
async fn a_goal_turn_codex_starts_after_a_resume_is_paused_and_stopped_and_the_next_start_runs() {
    // The cc-09 wedge (2026-12-04, codex 0.167.2 reproduced): after a resume Codex continues an
    // active goal by itself. v1 pauses the goal and stops a goal turn no run owns
    // (CodexAdapterV2.ts:4066-4095); the next GOAT start then runs as its own turn.
    let t = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&t);
    let basic = load("codex-0.167.0/basic.json");
    let template = basic
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    let mut template = template;
    template["params"]["threadId"] = json!(thread);
    let mut entries = entries_until(
        &t,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "goal-turn"));
    entries.extend(goal_pause(50, &thread));
    entries.extend(turn_interrupt(51, &thread, "goal-turn"));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-turn", "interrupted"));
    entries.push(marker(1));
    entries.extend(later_turn(&template, 52, &thread, "own-turn"));
    let t = synthetic("resume-goal-orphan", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    let before = until_marker(&mut h).await;
    assert!(
        !before.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { .. } | EngineEvent::TurnFinished { .. }
        )),
        "{before:#?}"
    );
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert_eq!(accepted(result), "own-turn");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

// ---- review round 1 (goat2_codex_orphan_turn): stale listed turns and late children ----

fn basic_turn_start_template(thread: &str) -> Value {
    let basic = load("codex-0.167.0/basic.json");
    let mut template = basic
        .entries
        .iter()
        .find_map(|e| match e {
            Entry::ExpectOutbound { frame, .. } if frame["method"] == "turn/start" => {
                Some(frame.clone())
            }
            _ => None,
        })
        .unwrap();
    template["params"]["threadId"] = json!(thread);
    template
}

fn stale_listed(rpc: u64) -> Entry {
    emit(json!({"id": rpc, "result": {"data": [
        {"id": "stale-turn", "items": [], "status": "inProgress", "error": null}]}}))
}

#[tokio::test]
async fn a_steer_into_a_stale_listed_turn_goes_into_the_turn_codex_names() {
    // codex 0.167.2 keeps a killed turn listed inProgress; a steer for it is refused with
    // "expected active turn id <stale> but found <live>": the start goes into the live turn.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(stale_listed(50));
    entries.push(adopting_steer(51, &thread, "stale-turn", "goat-input-1"));
    entries.push(emit(json!({"id": 51, "error": {"code": -32600,
        "message": "expected active turn id stale-turn but found foreign-turn"}})));
    entries.push(adopting_steer(52, &thread, "foreign-turn", "goat-input-1"));
    entries.push(steer_taken(52, "foreign-turn"));
    let t = synthetic("stale-listed-mismatch", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
    adopted_start(&mut h, "goat-input-1").await;
    finish(h).await;
}

#[tokio::test]
async fn a_start_waiting_on_a_turn_that_never_ends_reads_codex_status_and_starts() {
    // Review r1 P1: a refused steer for a listed turn that is not running (and no idle report
    // ever follows) must not hold the start forever: Codex's status is read again, and a quiet
    // thread lets the start go out.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(stale_listed(50));
    entries.push(adopting_steer(51, &thread, "stale-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 51, "error": {"code": -32600, "message": "no active turn to steer"}}),
    ));
    entries.push(expect(json!({"id": 52, "method": "thread/read", "params": {"threadId": thread, "includeTurns": false}})));
    entries.push(emit(
        json!({"id": 52, "result": {"thread": {"id": thread, "status": {"type": "idle"}}}}),
    ));
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        53,
        &thread,
        "own-turn",
    ));
    let t = synthetic("stale-listed-recheck", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |o| {
        o.foreign_turn_recheck = Duration::from_millis(300);
    })
    .await;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        ),
    )
    .await
    .expect("the start settles instead of waiting forever");
    assert_eq!(accepted(result), "own-turn");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
    finish(h).await;
}

#[tokio::test]
async fn subagents_of_a_goal_continuation_turn_report_under_the_run_even_after_it_moved_on() {
    // Review r1 P1: a native subagent spawned in continuation turn B ends while the run is in
    // turn C, and another after the run ended; both reach the host under the run's turn id
    // (v1 keeps every goal turn's context, CodexAdapterV2.ts:4061-4064).
    let (mut entries, thread, turn) = goal_turn_prefix();
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, &turn, "completed"));
    entries.extend(foreign_started(&thread, "goal-b"));
    entries.push(item_event(
        "item/started",
        &thread,
        "goal-b",
        spawn_call("spawn-1", "inProgress", &thread, &[], json!({})),
    ));
    entries.push(item_event(
        "item/completed",
        &thread,
        "goal-b",
        spawn_call(
            "spawn-1",
            "completed",
            &thread,
            &["child-1", "child-2"],
            json!({"child-1": {"status": "pendingInit", "message": null}, "child-2": {"status": "pendingInit", "message": null}}),
        ),
    ));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-b", "completed"));
    entries.extend(foreign_started(&thread, "goal-c"));
    // child-1 ends while the run is in C.
    entries.push(child_active("child-1"));
    entries.push(child_turn_started("child-1", "ct-1"));
    entries.push(item_event(
        "item/completed",
        "child-1",
        "ct-1",
        json!({"type": "agentMessage", "id": "m1", "text": "one", "phase": "final_answer"}),
    ));
    entries.push(turn_completed("child-1", "ct-1", "completed"));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "goal-c", "completed"));
    // child-2 ends after the run ended.
    entries.push(child_active("child-2"));
    entries.push(child_turn_started("child-2", "ct-2"));
    entries.push(item_event(
        "item/completed",
        "child-2",
        "ct-2",
        json!({"type": "agentMessage", "id": "m2", "text": "two", "phase": "final_answer"}),
    ));
    entries.push(turn_completed("child-2", "ct-2", "completed"));
    entries.push(marker(1));
    let t = synthetic("goal-continuation-children", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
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
    assert!(!items.is_empty(), "{events:#?}");
    assert!(
        items.iter().all(|(_, origin, _)| *origin == run_turn),
        "{items:#?}"
    );
    let done: Vec<_> = items
        .iter()
        .filter(|(live, _, _)| !live)
        .filter_map(|(_, _, item)| subagent_fields(item).3.map(str::to_string))
        .collect();
    assert!(
        done.contains(&"one".to_string()) && done.contains(&"two".to_string()),
        "{items:#?}"
    );
    let updates_elsewhere: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                turn_id: Some(t), ..
            } if *t != run_turn => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert!(updates_elsewhere.is_empty(), "{events:#?}");
    finish(h).await;
}

// ---- review round 2 (goat2_codex_orphan_turn) ----

#[tokio::test]
async fn a_start_waiting_on_a_turn_codex_cannot_report_is_declined_after_three_failed_reads() {
    // Review r2 P1: thread/read failing every time must not hold the start forever. Nothing was
    // sent, so the start is declined and the input waits for the person.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(stale_listed(50));
    entries.push(adopting_steer(51, &thread, "stale-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 51, "error": {"code": -32600, "message": "no active turn to steer"}}),
    ));
    for rpc in 52..55 {
        entries.push(expect(json!({"id": rpc, "method": "thread/read", "params": {"threadId": thread, "includeTurns": false}})));
        entries.push(emit(
            json!({"id": rpc, "error": {"code": -32603, "message": "read failed"}}),
        ));
    }
    let t = synthetic("stale-listed-unreadable", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |o| {
        o.foreign_turn_recheck = Duration::from_millis(100);
    })
    .await;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        h.session.start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
        ),
    )
    .await
    .expect("the start settles instead of waiting forever");
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    // Refusing the adopting steer puts the start into an unowned-turn hold, and declining after
    // three failed status reads clears that hold before settling.
    assert!(matches!(
        next(&mut h).await,
        EngineEvent::StartHoldChanged {
            hold: Some(goat2_contracts::RunStartHold {
                reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                native_turn_id: Some(ref turn),
                ..
            }),
            ..
        } if turn == "stale-turn"
    ));
    assert!(matches!(
        next(&mut h).await,
        EngineEvent::StartHoldChanged { hold: None, .. }
    ));
    finish(h).await;
}

#[tokio::test]
async fn a_stop_while_the_adopting_steer_is_out_interrupts_the_turn_codex_names() {
    // Review r2 P1: Stop arrives while the steer is out; Codex then refuses it naming the turn it
    // really runs. The start ends unsent and that turn (not the stale one) is interrupted.
    let (mut entries, thread) = busy_resume_prefix();
    entries.push(turns_list(50, &thread));
    entries.push(stale_listed(50));
    entries.push(adopting_steer(51, &thread, "stale-turn", "goat-input-1"));
    entries.push(marker(1));
    entries.push(emit_after(
        json!({"id": 51, "error": {"code": -32600,
            "message": "expected active turn id stale-turn but found foreign-turn"}}),
        1000,
    ));
    entries.extend(turn_interrupt(52, &thread, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "interrupted"));
    entries.push(marker(2));
    let t = synthetic("stop-during-adopting-mismatch", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), realtime).await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let (result, ()) = tokio::join!(
        session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            // The steer is out (marker 1 follows it); the refusal comes a second later.
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("marker in time")
                    .expect("events open");
                if matches!(event, EngineEvent::ProviderUsage { .. }) {
                    break;
                }
            }
            session.interrupt("any").await.unwrap();
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn start_hold_changed_emits_unowned_turn_and_clears_on_start_and_interrupt() {
    // Unowned turn holds queued start after steer refusal, then clears when turn finishes and own turn starts.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 3, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    entries.push(expect(json!({
        "id": 4,
        "method": "thread/read",
        "params": {"threadId": thread, "includeTurns": false}
    })));
    entries.push(emit(json!({
        "id": 4,
        "result": {"thread": {"id": thread, "status": {"type": "active", "activeFlags": []}}}
    })));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));
    entries.extend(later_turn(&template, 5, &thread, "own-turn"));
    let t = synthetic("start-hold-unowned-clear", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.foreign_turn_recheck = Duration::from_millis(50);
    })
    .await;
    until_marker(&mut h).await;
    let result = h
        .session
        .start_turn(
            input("goat-input-1", "hi"),
            &settings(RuntimeMode::ApprovalRequired),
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
    assert_eq!(
        holds,
        vec![
            (
                goat2_contracts::RunId::new("run-1"),
                Some(goat2_contracts::RunStartHold {
                    run_id: goat2_contracts::RunId::new("run-1"),
                    reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                    native_turn_id: Some("foreign-turn".into()),
                })
            ),
            (goat2_contracts::RunId::new("run-1"), None),
        ],
        "expected unowned_turn hold then clear before TurnStarted: {holds:#?}"
    );
    finish(h).await;

    // Interrupt while waiting behind a refused steer emits StartHoldChanged(None) before returning Declined.
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 3, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "interrupted"));
    entries.push(marker(2));
    let t = synthetic("start-hold-interrupt-clear", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    until_marker(&mut h).await;
    let approval = settings(RuntimeMode::ApprovalRequired);
    let EngineHandle {
        session, events, ..
    } = &mut h;
    let mut seen_holds = Vec::new();
    let (result, ()) = tokio::join!(
        session.start_turn(input("goat-input-1", "hi"), &approval),
        async {
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("StartHoldChanged in time")
                    .expect("events open");
                if let EngineEvent::StartHoldChanged { run_id, hold } = event {
                    let is_some = hold.is_some();
                    seen_holds.push((run_id, hold));
                    if is_some {
                        break;
                    }
                }
            }
            session.interrupt("any").await.unwrap();
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("StartHoldChanged clear in time")
                    .expect("events open");
                if let EngineEvent::StartHoldChanged { run_id, hold } = event {
                    let is_none = hold.is_none();
                    seen_holds.push((run_id, hold));
                    if is_none {
                        break;
                    }
                }
            }
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
    assert_eq!(
        seen_holds,
        vec![
            (
                goat2_contracts::RunId::new("run-1"),
                Some(goat2_contracts::RunStartHold {
                    run_id: goat2_contracts::RunId::new("run-1"),
                    reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                    native_turn_id: Some("foreign-turn".into()),
                })
            ),
            (goat2_contracts::RunId::new("run-1"), None),
        ]
    );
    until_marker(&mut h).await;
    finish(h).await;
}

#[tokio::test]
async fn start_hold_changed_emits_restart_survivor_for_stopped_turn_and_clears() {
    let t = load("codex-0.167.0/resume.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(
        &t,
        |e| matches!(e, Entry::EmitInbound { frame, .. } if frame.pointer("/result/thread/id").is_some()),
    );
    // An orphan active-goal turn started on resume is put into `stopped_turns` while `native_running` stays set.
    entries.push(goal_updated(&thread, "active"));
    entries.extend(foreign_started(&thread, "survivor-turn"));
    entries.extend(goal_pause(50, &thread));
    entries.extend(turn_interrupt(51, &thread, "survivor-turn"));
    entries.push(goal_updated(&thread, "paused"));
    entries.push(marker(1));
    // Once start_turn sees stopped_turns contains "survivor-turn", it enters quiet_wait and sends turn/interrupt again.
    entries.extend(turn_interrupt(52, &thread, "survivor-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "survivor-turn", "interrupted"));
    entries.extend(later_turn(&template, 53, &thread, "own-turn"));
    let t = synthetic("start-hold-restart-survivor", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, Some(&thread), |_| {}).await;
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
    assert_eq!(
        holds,
        vec![
            (
                goat2_contracts::RunId::new("run-survivor"),
                Some(goat2_contracts::RunStartHold {
                    run_id: goat2_contracts::RunId::new("run-survivor"),
                    reason: goat2_contracts::RunStartHoldReason::RestartSurvivor,
                    native_turn_id: Some("survivor-turn".into()),
                })
            ),
            (goat2_contracts::RunId::new("run-survivor"), None),
        ],
        "expected restart_survivor hold then clear before TurnStarted: {holds:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn stop_held_turn_interrupts_only_named_unowned_turn_and_starts_held_message() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    entries.push(adopting_steer(3, &thread, "foreign-turn", "goat-input-1"));
    entries.push(emit(
        json!({"id": 3, "error": {"code": -32600, "message": "turn is compacting"}}),
    ));
    // Targeted stop_held_turn("foreign-turn") interrupts only that turn; the held dispatch stays
    // alive and starts `own-turn` as soon as Codex reports `foreign-turn` interrupted.
    entries.extend(turn_interrupt(4, &thread, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "interrupted"));
    entries.extend(later_turn(&template, 5, &thread, "own-turn"));
    let t = synthetic("stop-held-turn-starts-held-message", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |o| {
        o.foreign_turn_recheck = Duration::from_secs(60);
    })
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
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("StartHoldChanged(Some) in time")
                    .expect("events open");
                if let EngineEvent::StartHoldChanged { run_id, hold } = event {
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
                let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                    .await
                    .expect("TurnStarted after stop_held_turn in time")
                    .expect("events open");
                match event {
                    EngineEvent::StartHoldChanged { run_id, hold } => {
                        seen_holds.push((run_id, hold));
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
    // Must stay UnownedTurn until cleared (never flipped to RestartSurvivor or declined).
    assert_eq!(
        seen_holds,
        vec![
            (
                goat2_contracts::RunId::new("run-1"),
                Some(goat2_contracts::RunStartHold {
                    run_id: goat2_contracts::RunId::new("run-1"),
                    reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                    native_turn_id: Some("foreign-turn".into()),
                })
            ),
            (goat2_contracts::RunId::new("run-1"), None),
        ],
        "expected unowned_turn hold then clear without restart_survivor transition: {seen_holds:#?}"
    );
    // Once GOAT owns `own-turn`, stop_held_turn must return None (never interrupts an owned turn).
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

#[tokio::test]
async fn accepted_steer_emits_steer_updated_completed_on_user_message_item() {
    // 1) Recorded Codex steer transcript: turn/steer accepted -> item/completed(userMessage)
    //    with clientId "goat-input-2" emits SteerUpdated(Completed) once, never for goat-input-1.
    let t = load("codex-0.167.0/steer.json");
    let mut h = start(&t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
    let steered = h
        .session
        .steer(
            &turn,
            input(
                "goat-input-2",
                "After that, reply with exactly: DONE STEERED",
            ),
        )
        .await;
    assert_eq!(steered, SteerResult::Accepted);
    let events = until(&mut h, is_finished).await;
    let completed: Vec<Vec<InputId>> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status: SteerStatus::Completed,
            } if turn_id == &turn => Some(input_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        completed,
        vec![vec![InputId::new("goat-input-2")]],
        "expected exactly one SteerUpdated(Completed) for the steered input: {events:?}"
    );
    finish(h).await;

    // 2) Accepted steer whose userMessage item never completes emits SteerUpdated(Cancelled)
    //    (and NEVER Completed) before TurnFinished so it is not silently lost.
    let thread = recorded_thread(&t);
    let recorded_turn_id = recorded_turn(&t);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_rpc_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(
        json!({"id": steer_rpc_id, "result": {"turnId": recorded_turn_id}}),
    ));
    let mut completed_entry = turn_completed(&thread, &recorded_turn_id, "completed");
    if let Entry::EmitInbound { after_ms, .. } = &mut completed_entry {
        *after_ms = Some(50);
    }
    entries.push(completed_entry);
    let unread_t = synthetic("steer-unread-codex", entries);
    let mut h = start(&unread_t, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
        SteerResult::Accepted
    );
    let events = until(&mut h, is_finished).await;
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            EngineEvent::SteerUpdated {
                status: SteerStatus::Completed,
                ..
            }
        )),
        "unread steer must never emit SteerUpdated(Completed): {events:?}"
    );
    let cancelled: Vec<Vec<InputId>> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status: SteerStatus::Cancelled { .. },
            } if turn_id == &turn => Some(input_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        cancelled,
        vec![vec![InputId::new("goat-input-2")]],
        "unread steer must be cancelled before TurnFinished: {events:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn turn_completed_racing_in_flight_steer_defers_turn_finished_until_steer_answered() {
    let t = load("codex-0.167.0/steer.json");
    let thread = recorded_thread(&t);
    let recorded_turn_id = recorded_turn(&t);

    // 1) Unread steer: turn/completed arrives BEFORE turn/steer RPC answers.
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_rpc_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(turn_completed(&thread, &recorded_turn_id, "completed"));
    let mut delayed_answer =
        emit(json!({"id": steer_rpc_id, "result": {"turnId": recorded_turn_id}}));
    if let Entry::EmitInbound { after_ms, .. } = &mut delayed_answer {
        *after_ms = Some(50);
    }
    entries.push(delayed_answer);
    let race_unread = synthetic("steer-race-unread-codex", entries);
    let mut h = start(&race_unread, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
        SteerResult::Accepted
    );
    let events = until(&mut h, is_finished).await;
    let cancelled: Vec<Vec<InputId>> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status: SteerStatus::Cancelled { .. },
            } if turn_id == &turn => Some(input_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        cancelled,
        vec![vec![InputId::new("goat-input-2")]],
        "unread steer racing turn/completed must emit SteerUpdated(Cancelled) before TurnFinished: {events:?}"
    );
    finish(h).await;

    // 2) Consumed steer: item/completed(userMessage) + turn/completed arrive BEFORE turn/steer RPC answers.
    let mut entries = entries_until(&t, |e| method_of(e) == Some("turn/steer"));
    let steer_rpc_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].clone(),
        _ => unreachable!(),
    };
    entries.push(emit(json!({
        "method": "item/completed",
        "params": {
            "threadId": thread,
            "turnId": recorded_turn_id,
            "item": {
                "type": "userMessage",
                "id": "u-2",
                "clientId": "goat-input-2",
                "content": [{"type": "text", "text": "After that, reply with exactly: DONE STEERED"}]
            }
        }
    })));
    entries.push(turn_completed(&thread, &recorded_turn_id, "completed"));
    let mut delayed_answer =
        emit(json!({"id": steer_rpc_id, "result": {"turnId": recorded_turn_id}}));
    if let Entry::EmitInbound { after_ms, .. } = &mut delayed_answer {
        *after_ms = Some(50);
    }
    entries.push(delayed_answer);
    let race_consumed = synthetic("steer-race-consumed-codex", entries);
    let mut h = start(&race_consumed, RuntimeMode::AutoAcceptEdits, None, |_| {}).await;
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
        SteerResult::Accepted
    );
    let events = until(&mut h, is_finished).await;
    let completed: Vec<Vec<InputId>> = events
        .iter()
        .filter_map(|ev| match ev {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status: SteerStatus::Completed,
            } if turn_id == &turn => Some(input_ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        completed,
        vec![vec![InputId::new("goat-input-2")]],
        "consumed steer racing turn/completed must emit SteerUpdated(Completed) before TurnFinished: {events:?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_control_resume_activates_without_turn_start_and_adopts_codex_goal_turn() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "active",
        "tokenBudget": null, "tokensUsed": 10, "timeUsedSeconds": 5, "createdAt": 1, "updatedAt": 2
    }}})));
    entries.push(goal_updated(&thread, "active"));
    // Codex server auto-resumes via continue_if_idle() -> start_goal_turn_if_idle() with ZERO turn/start.
    // Delay turn/started slightly so DirectGoalControlAnswered normally observes Active before the
    // turn runs, while still accepting Complete if heavy load delivers the whole batch first.
    let mut turn_started = emit(
        json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-goal-turn-1", "items": [], "status": "inProgress", "error": null}}}),
    );
    if let Entry::EmitInbound { after_ms, .. } = &mut turn_started {
        *after_ms = Some(50);
    }
    entries.push(turn_started);
    entries.push(agent_message(
        &thread,
        "codex-goal-turn-1",
        "msg-1",
        "Resumed work.",
    ));
    entries.push(goal_updated(&thread, "complete"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "codex-goal-turn-1", "completed"));

    let mut h = start(
        &synthetic("direct-goal-resume", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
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
    assert!(
        matches!(
            outcome.goal.as_ref().map(|g| &g.status),
            Some(
                goat2_contracts::ProviderGoalStatus::Active
                    | goat2_contracts::ProviderGoalStatus::Complete
            )
        ),
        "expected Active (or drained Complete under load), got {:?}",
        outcome.goal
    );
    let host_turn = outcome
        .resumed_turn_id
        .expect("resumed_turn_id armed for Codex auto-started turn");

    let events = until(&mut h, is_finished).await;
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { run_id: r, turn } if *r == run_id && turn.id == host_turn
        )),
        "expected TurnStarted for adopted goal turn: {events:#?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if *turn_id == host_turn
                    && matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "Resumed work.")
        )),
        "expected real assistant message from adopted goal turn: {events:#?}"
    );
    assert!(
        matches!(
            events.last(),
            Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == host_turn
        ),
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_control_pause_and_clear_call_goal_rpcs_without_synthetic_assistant_turns() {
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(goal_updated(&thread, "active"));
    entries.push(marker(1));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "paused"}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "paused",
        "tokenBudget": null, "tokensUsed": 10, "timeUsedSeconds": 5, "createdAt": 1, "updatedAt": 2
    }}})));
    entries.push(expect(
        json!({"id": 4, "method": "thread/goal/clear", "params": {"threadId": thread, "origin": "user"}}),
    ));
    entries.push(emit(json!({"id": 4, "result": {"cleared": true}})));
    entries.push(marker(2));

    let mut h = start(
        &synthetic("direct-goal-pause-clear", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    until_marker(&mut h).await;

    let paused = h
        .session
        .goal_control(goat2_contracts::GoalControlAction::Pause, None)
        .await
        .expect("direct pause");
    assert!(!paused.cleared);
    assert_eq!(paused.resumed_turn_id, None);
    assert_eq!(
        paused.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );

    let cleared = h
        .session
        .goal_control(goat2_contracts::GoalControlAction::Clear, None)
        .await
        .expect("direct clear");
    assert!(cleared.cleared);
    assert_eq!(cleared.goal, None);
    assert_eq!(cleared.resumed_turn_id, None);

    let mut events = until(&mut h, |e| {
        matches!(e, EngineEvent::GoalUpdated { goal: None })
    })
    .await;
    // marker(2) follows the clear answer in the fake's script, but its usage report and the
    // GoalUpdated { goal: None } the clear produces reach the host in either order. Wait for both,
    // so shutdown finds nothing left and the checks below cover every event the session sent.
    let marker_2 = |e: &EngineEvent| {
        matches!(e, EngineEvent::ProviderUsage { usage }
            if usage.windows.iter().any(|w| w.used_percent == 2.0))
    };
    if !events.iter().any(marker_2) {
        events.extend(until(&mut h, marker_2).await);
    }
    // Zero synthetic turns or assistant messages emitted.
    assert!(
        !events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { .. }
                | EngineEvent::ItemCompleted { .. }
                | EngineEvent::TurnFinished { .. }
        )),
        "direct pause/clear must not emit synthetic turns or items: {events:#?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::GoalUpdated { goal: Some(g) }
                if g.status == goat2_contracts::ProviderGoalStatus::Paused
        )),
        "{events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::GoalUpdated { goal: None })),
        "{events:#?}"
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
    // E-RACE: turn/started for the goal's turn arrives before the thread/goal/set answer, which
    // says "paused". The turn took the run's hold and was announced (TurnStarted), so the answer
    // must name it: with resumed_turn_id None the host refuses the run it already bound while the
    // turn keeps running unowned by any host run.
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}}),
    ));
    entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-adopted-1", "items": [], "status": "inProgress", "error": null}}})));
    let mut paused_reply = emit(json!({"id": 3, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "paused",
        "tokenBudget": null, "tokensUsed": 10, "timeUsedSeconds": 5, "createdAt": 1, "updatedAt": 2
    }}}));
    if let Entry::EmitInbound { after_ms, .. } = &mut paused_reply {
        *after_ms = Some(30);
    }
    entries.push(paused_reply);
    entries.push(turn_completed(&thread, "codex-adopted-1", "completed"));

    let mut h = start(
        &synthetic("direct-goal-resume-adopted-paused", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let run = goat2_contracts::RunId::new("run-goal-adopted-paused");
    let outcome = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(run.clone()),
        )
        .await
        .expect("direct goal resume settles");
    let resumed = outcome
        .resumed_turn_id
        .expect("the adopted, announced turn is reported to the host");
    let events = until(&mut h, |e| matches!(e, EngineEvent::TurnFinished { .. })).await;
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { run_id, turn } if run_id == &run && turn.id == resumed
        )),
        "{events:#?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnFinished { turn_id, .. } if turn_id == &resumed
        )),
        "{events:#?}"
    );
    finish(h).await;
}

#[tokio::test]
async fn direct_goal_control_resume_preserves_drained_non_active_goal_without_wedging_run() {
    // 1) Codex answers thread/goal/set {status:"active"} while a newer thread/goal/updated
    //    {status:"paused"} is already queued (and no turn/started ever arrives). The session must
    //    NOT force goal_active=true or return resumed_turn_id=Some(...) (which would wedge the
    //    host actor in Phase::Running with no TurnFinished).
    let recording = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&recording);
    let mut entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    entries.push(expect(
        json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}}),
    ));
    entries.push(goal_updated(&thread, "paused"));
    let mut active_reply = emit(json!({"id": 3, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "active",
        "tokenBudget": null, "tokensUsed": 10, "timeUsedSeconds": 5, "createdAt": 1, "updatedAt": 2
    }}}));
    if let Entry::EmitInbound { after_ms, .. } = &mut active_reply {
        *after_ms = Some(30);
    }
    entries.push(active_reply);

    let mut h = start(
        &synthetic("direct-goal-resume-drained-paused", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
    let outcome = h
        .session
        .goal_control(
            goat2_contracts::GoalControlAction::Resume,
            Some(goat2_contracts::RunId::new("run-goal-drained-paused")),
        )
        .await
        .expect("direct goal resume settles");
    assert_eq!(
        outcome.resumed_turn_id, None,
        "must not arm a host run when drained update already deactivated the goal without starting a turn"
    );
    assert_eq!(
        outcome.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );
    let events = until(&mut h, |e| {
        matches!(
            e,
            EngineEvent::GoalUpdated { goal: Some(g) }
                if g.status == goat2_contracts::ProviderGoalStatus::Paused
        )
    })
    .await;
    assert!(
        !events.iter().any(|e| matches!(
            e,
            EngineEvent::TurnStarted { .. } | EngineEvent::TurnFinished { .. }
        )),
        "no synthetic TurnStarted/TurnFinished should be emitted for an unstarted hold: {events:#?}"
    );
    finish(h).await;

    // 2) Fast-settled turn: turn/started + agent_message + goal/updated(complete) + turn/completed
    //    all arrive BEFORE the thread/goal/set RPC response. The completed goal status must be
    //    preserved (not overwritten back to active), and resumed_turn_id remains Some(host_turn)
    //    because TurnStarted + TurnFinished WERE emitted in the event stream.
    let mut fast_entries = entries_until(&recording, |e| method_of(e) == Some("thread/started"));
    fast_entries.push(expect(
        json!({"id": 3, "method": "thread/goal/set", "params": {"threadId": thread, "origin": "user", "status": "active"}}),
    ));
    fast_entries.push(goal_updated(&thread, "active"));
    fast_entries.push(emit(json!({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": "codex-fast-goal-1", "items": [], "status": "inProgress", "error": null}}})));
    fast_entries.push(agent_message(
        &thread,
        "codex-fast-goal-1",
        "msg-fast-1",
        "Fast goal finished.",
    ));
    fast_entries.push(goal_updated(&thread, "complete"));
    fast_entries.push(thread_idle(&thread));
    fast_entries.push(turn_completed(&thread, "codex-fast-goal-1", "completed"));
    let mut late_reply = emit(json!({"id": 3, "result": {"goal": {
        "threadId": thread, "objective": "keep going", "status": "active",
        "tokenBudget": null, "tokensUsed": 10, "timeUsedSeconds": 5, "createdAt": 1, "updatedAt": 2
    }}}));
    if let Entry::EmitInbound { after_ms, .. } = &mut late_reply {
        *after_ms = Some(40);
    }
    fast_entries.push(late_reply);

    let mut h = start(
        &synthetic("direct-goal-resume-fast-settled", fast_entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;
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
        Some(goat2_contracts::ProviderGoalStatus::Complete),
        "drained terminal goal status must not be overwritten with stale active"
    );
    let host_turn = outcome
        .resumed_turn_id
        .expect("fast-settled turn already emitted TurnStarted+TurnFinished and must be adopted");
    let events = until(&mut h, is_finished).await;
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::TurnStarted { run_id: r, turn } if *r == run_id && turn.id == host_turn
    )));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Done }) if *turn_id == host_turn
    ));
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
    let turn_id = recorded_turn(&t);
    let thread_id = recorded_thread(&t);
    let future_reset_secs: i64 = 1_900_000_000;
    entries.insert(
        complete_pos,
        emit(json!({
            "method": "account/rateLimits/updated",
            "params": {
                "rateLimits": {
                    "primary": {
                        "usedPercent": 100.0,
                        "windowDurationMins": 300,
                        "resetsAt": future_reset_secs
                    },
                    "secondary": null
                }
            }
        })),
    );
    entries[complete_pos + 1] = emit(json!({
        "method": "turn/completed",
        "params": {
            "threadId": thread_id,
            "turn": {
                "id": turn_id,
                "items": [],
                "status": "failed",
                "error": {
                    "message": "You have reached your Codex usage limit.",
                    "codexErrorInfo": "usageLimitExceeded"
                }
            }
        }
    }));
    let t = synthetic("usage-limit-failed", entries);
    let mut h = start(&t, RuntimeMode::ApprovalRequired, None, |_| {}).await;
    let started = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let events = until(&mut h, is_finished).await;
    let ul_pos = events
        .iter()
        .position(|e| {
            matches!(
                e,
                EngineEvent::UsageLimited {
                    turn_id: Some(t),
                    message,
                    reset_at: Some(r),
                } if *t == turn_id && message.contains("usage limit") && r.ends_with('Z')
            )
        })
        .unwrap_or_else(|| panic!("expected UsageLimited with reset_at in {events:#?}"));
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
    assert!(
        ul_pos < fin_pos,
        "UsageLimited must arrive before TurnFinished(Failed)"
    );
    finish(h).await;
}

/// Runs the recorded turn with `retries` (`error` notifications with `willRetry`) before its
/// completion, which fails with `error`; returns what the driver emitted.
async fn failed_turn_events(name: &str, retries: Vec<Value>, error: Value) -> Vec<EngineEvent> {
    failed_turn_events_in(name, retries, error, None).await
}

/// [failed_turn_events] with the provider instance's launch setting `TZ` for the Codex process.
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
    let turn_id = recorded_turn(&t);
    let thread_id = recorded_thread(&t);
    entries[complete_pos] = emit(json!({
        "method": "turn/completed",
        "params": {
            "threadId": thread_id,
            "turn": {"id": turn_id, "items": [], "status": "failed", "error": error}
        }
    }));
    for retry in retries.into_iter().rev() {
        entries.insert(
            complete_pos,
            emit(json!({
                "method": "error",
                "params": {"threadId": thread_id, "turnId": turn_id, "willRetry": true, "error": retry}
            })),
        );
    }
    let t = synthetic(name, entries);
    let instance = instance_tz.map(|tz| goat2_engine_api::ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: [("TZ".to_owned(), tz.to_owned())].into_iter().collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    let mut h = CodexEngineFactory::new(options(&t))
        .start(spec(RuntimeMode::ApprovalRequired, None).with_instance(instance))
        .await
        .expect("start against the fake codex");
    let started = h
        .session
        .start_turn(
            input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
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
