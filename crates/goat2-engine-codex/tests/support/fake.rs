//! Shared helpers for running the real transport and driver against `goat2-fake-codex`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, InputId, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadId,
};
use goat2_engine_api::{
    EngineEvent, EngineHandle, EngineInput, McpEndpoint, ProviderTarget, SessionSpec, TurnSettings,
    TurnStartResult,
};
use goat2_engine_codex::CodexEngineOptions;
use goat2_engine_codex::process::{ChildProcess, Launch};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::transport::{Connection, Inbound, TransportConfig};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub const DEFAULT_MODEL: &str = "gpt-6-luna";

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn load(name: &str) -> Transcript {
    let text = std::fs::read_to_string(fixture(name)).expect("read fixture");
    serde_json::from_str(&text).expect("parse fixture")
}

/// Write a transcript to a fresh temp file.
pub fn write_temp(transcript: &Transcript) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("goat2-engine-codex-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("{}-{n}.json", transcript.scenario));
    std::fs::write(&path, serde_json::to_string_pretty(transcript).unwrap())
        .expect("write transcript");
    path
}

/// A transcript built from raw entries.
pub fn transcript(scenario: &str, entries: Vec<Value>) -> Transcript {
    let mut t = Transcript::new(scenario);
    t.entries = entries
        .into_iter()
        .map(|e| serde_json::from_value(e).expect("entry"))
        .collect();
    t
}

pub fn synthetic(name: &str, entries: Vec<Entry>) -> Transcript {
    let mut t = Transcript::new(name);
    t.entries = entries;
    t
}

pub fn emit(frame: Value) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: None,
    }
}

pub fn emit_after(frame: Value, ms: u64) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: Some(ms),
    }
}

pub fn expect(frame: Value) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: Vec::new(),
    }
}

pub fn expect_wild(frame: Value, wildcards: &[&str]) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: wildcards.iter().map(|w| (*w).to_string()).collect(),
    }
}

pub fn ok(id: u64, result: Value) -> Entry {
    emit(json!({"id": id, "result": result}))
}

pub fn err(id: u64, code: i64, message: &str) -> Entry {
    emit(json!({"id": id, "error": {"code": code, "message": message}}))
}

pub fn rpc(id: u64, method: &str, params: Value, result: Value) -> [Entry; 2] {
    [
        expect(json!({"id": id, "method": method, "params": params})),
        ok(id, result),
    ]
}

pub fn rpc_err(id: u64, method: &str, params: Value, code: i64, message: &str) -> [Entry; 2] {
    [
        expect(json!({"id": id, "method": method, "params": params})),
        err(id, code, message),
    ]
}

pub fn basic_handshake() -> Vec<Entry> {
    load("codex-0.167.0/basic.json").entries[..3].to_vec()
}

pub fn entries_until(t: &Transcript, inclusive: impl Fn(&Entry) -> bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for e in &t.entries {
        out.push(e.clone());
        if inclusive(e) {
            return out;
        }
    }
    panic!("marker not found in {}", t.scenario)
}

pub fn method_of(e: &Entry) -> Option<&str> {
    match e {
        Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
            frame.get("method").and_then(Value::as_str)
        }
        Entry::RuntimeExit { .. } => None,
    }
}

pub fn recorded_turn(t: &Transcript) -> String {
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

pub fn recorded_thread(t: &Transcript) -> String {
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

pub fn turn_completed(thread: &str, turn: &str, status: &str) -> Entry {
    emit(
        json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "items": [], "status": status, "error": null}}}),
    )
}

pub fn thread_idle(thread: &str) -> Entry {
    emit(
        json!({"method": "thread/status/changed", "params": {"threadId": thread, "status": {"type": "idle"}}}),
    )
}

pub fn fake_options(transcript: &Transcript) -> CodexEngineOptions {
    let path = write_temp(transcript);
    CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    }
}

pub fn default_target(instance_id: &str) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new(instance_id),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

pub fn basic_selection() -> ModelSelection {
    serde_json::from_value(json!({"instanceId": "codex", "model": DEFAULT_MODEL, "options": [{"id": "reasoningEffort", "value": "low"}]})).unwrap()
}

pub fn basic_spec(mode: RuntimeMode, resume: Option<&str>) -> SessionSpec {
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
                model_selection: basic_selection(),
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

pub fn basic_settings(mode: RuntimeMode) -> TurnSettings {
    settings_for(mode, "run-1")
}

pub fn settings_for(mode: RuntimeMode, run: &str) -> TurnSettings {
    TurnSettings {
        run_id: Some(goat2_contracts::RunId::new(run)),
        ..TurnSettings::new(basic_selection(), mode)
    }
}

/// A message a person typed, as the host hands it over.
pub fn text_input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: Some(text.into()),
        authored_range: Some(0..text.len()),
        source_range: Some(0..text.len()),
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Codex, text, false),
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

pub fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    }
}

pub async fn next_event(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
        .await
        .expect("an engine event in time")
        .expect("events open")
}

/// Collect events until `stop` matches (inclusive). Fails on an unexpected Exited.
pub async fn until_event(
    handle: &mut EngineHandle,
    stop: impl Fn(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let mut seen = Vec::new();
    loop {
        let event = next_event(handle).await;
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

pub fn is_finished(e: &EngineEvent) -> bool {
    matches!(e, EngineEvent::TurnFinished { .. })
}

pub fn fake_launch(path: &Path, realtime: bool) -> Launch {
    let mut launch = Launch::new(env!("CARGO_BIN_EXE_goat2-fake-codex")).arg("app-server");
    launch.env_set.push((
        "GOAT2_FAKE_CODEX_TRANSCRIPT".into(),
        path.as_os_str().to_owned(),
    ));
    if realtime {
        launch
            .env_set
            .push(("GOAT2_FAKE_CODEX_REALTIME".into(), "1".into()));
    }
    launch
}

pub struct FakeSession {
    pub child: ChildProcess,
    pub conn: Connection,
    pub inbound: UnboundedReceiver<Inbound>,
}

pub fn spawn_fake(transcript: &Transcript, realtime: bool, config: TransportConfig) -> FakeSession {
    let path = write_temp(transcript);
    let mut child = ChildProcess::spawn(&fake_launch(&path, realtime)).expect("spawn fake codex");
    let (conn, inbound) = Connection::start_with(
        child.take_stdin().unwrap(),
        child.take_stdout().unwrap(),
        None,
        config,
    );
    FakeSession {
        child,
        conn,
        inbound,
    }
}

/// Close the connection's input, wait for the fake to exit, and return its exit code and stderr.
pub async fn fake_exit_of(session: &mut FakeSession) -> (Option<i32>, String) {
    session.conn.close_input();
    let child = &mut session.child;
    let summary = tokio::time::timeout(Duration::from_secs(10), child.shutdown())
        .await
        .expect("fake codex shutdown");
    (summary.status.and_then(|s| s.code()), child.stderr_tail())
}
