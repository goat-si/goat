//! A live Claude workflow over the whole way: the fake Claude CLI's stream-json, the driver, the host and
//! a real UI WebSocket. It outlives its turn, a client that connects late sees it, a person stops it, and
//! its output is read back.
use goat2_host_testkit as _;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ProviderCapabilities, ProviderProbeResult};
use goat2_engine_api::{EngineError, EngineFactory, EngineHandle, SessionSpec};
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};
use goat2_host::core::{Host, HostOptions};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Claude's id of the task, and the id of the call that started it, which is the one clients see.
const TASK: &str = "wf_task1";
const CALL: &str = "toolu_wf1";

struct ClaudeWithProbe(ClaudeEngineFactory);

#[async_trait]
impl EngineFactory for ClaudeWithProbe {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.0.start(spec).await
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities()
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(serde_json::from_value(json!({"installed": true, "version": "1.0", "status": "ready",
            "auth": {"status": "authenticated"}, "models": [{"slug": "claude-sonnet-5-5", "name": "Claude",
            "isCustom": false, "isDefault": true}], "checkedAt": "2026-12-01T00:00:00Z"}))
        .unwrap())
    }
}

fn emit(frame: Value) -> Value {
    json!({"type": "emit_inbound", "label": "frame", "frame": frame})
}

fn task(subtype: &str, more: Value) -> Value {
    let mut frame =
        json!({"type": "system", "subtype": subtype, "task_id": TASK, "tool_use_id": CALL});
    let fields = more.as_object().cloned().unwrap();
    frame.as_object_mut().unwrap().extend(fields);
    emit(frame)
}

fn asked(subtype: &str) -> Value {
    json!({"type": "control_request", "request": {"subtype": subtype, "task_id": TASK}})
}

/// One turn that launches a workflow, two agents that go on after it, then what a stop and a read ask.
fn script(secret: &str) -> String {
    let agent = |index: u64, state: &str| {
        json!({"type": "workflow_agent", "index": index, "label": format!("review:{index}"),
            "agentId": format!("a{index}"), "state": state, "phaseIndex": 1, "startedAt": 1000,
            "lastToolName": "Read", "tokens": 450, "toolCalls": 2})
    };
    let agents = [agent(1, "error"), agent(2, "start")];
    let progress = json!({"description": "Review",
        "usage": {"total_tokens": 900, "tool_uses": 4, "duration_ms": 1200},
        "workflow_progress": [{"type": "workflow_phase", "index": 1, "title": "Review"}, agents[0], agents[1]]});
    let lines = [
        json!({"type": "transcript_start", "scenario": "host_workflow"}),
        json!({"type": "expect_wire", "label": "prompt", "frame": {"type": "user"}}),
        emit(
            json!({"type": "assistant", "message": {"id": "m1", "role": "assistant", "content": [
            {"type": "tool_use", "id": CALL, "name": "Workflow", "input": {"name": "review"}}]}}),
        ),
        task(
            "task_started",
            json!({"task_type": "local_workflow", "workflow_name": "review", "description": "Review"}),
        ),
        emit(
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result",
            "tool_use_id": CALL, "content": "Workflow launched."}]}, "tool_use_result": {
            "status": "async_launched", "taskId": TASK, "taskType": "local_workflow",
            "workflowName": "review", "runId": "wf_run1"}}),
        ),
        emit(
            json!({"type": "assistant", "message": {"id": "m2", "role": "assistant", "content": [
            {"type": "text", "text": "Started the review."}]}}),
        ),
        emit(
            json!({"type": "result", "subtype": "success", "is_error": false, "num_turns": 1,
            "result": "Started the review.", "usage": {}}),
        ),
        json!({"type": "hold", "label": "after the turn", "file": "go"}),
        task("task_progress", progress),
        json!({"type": "expect_wire", "label": "stop", "frame": asked("stop_task"), "reply": {}}),
        task("task_notification", json!({"status": "stopped"})),
        json!({"type": "expect_wire", "label": "output", "frame": asked("get_task_output"), "reply": {
            "task_id": TASK, "output": format!("found with {secret}"), "total_bytes": 60, "truncated": false}}),
    ];
    lines.map(|line| line.to_string() + "\n").concat()
}

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

async fn until(ws: &mut Ws, what: &str, matches: impl Fn(&Value) -> bool) -> Value {
    let mut seen = Vec::new();
    let wait = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let Some(Ok(message)) = ws.next().await else {
                panic!("the connection closed while waiting for {what}");
            };
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if matches(&frame) {
                return frame;
            }
            seen.push(frame["type"].clone());
        }
    });
    let found = wait.await;
    found.unwrap_or_else(|_| panic!("timed out waiting for {what}, saw {seen:?}"))
}

async fn ask(ws: &mut Ws, frame: Value) -> Value {
    let id = frame["reqId"].as_str().unwrap().to_owned();
    send(ws, frame).await;
    let reply = until(ws, &id, |f| {
        f["type"] == "command_result" && f["reqId"] == id.as_str()
    })
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

fn live(frame: &Value) -> bool {
    frame["type"] == "thread_live_work"
}

/// The log event of a `thread_event` frame, when it is a `kind`.
fn logged<'a>(frame: &'a Value, kind: &str) -> Option<&'a Value> {
    let event = &frame["line"]["event"];
    let event = if event.is_object() {
        event
    } else {
        &frame["line"]
    };
    (event["type"] == kind).then_some(event)
}

#[tokio::test]
async fn a_claude_workflow_is_seen_after_its_turn_stopped_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let (path, log) = (root.join("wire.ndjson"), root.join("fake.log"));
    std::fs::write(&path, script(&secret)).unwrap();
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-host-fake-claude"));
    options.launch.kill_grace = Duration::from_secs(30);
    options.launch.env = vec![
        (
            "GOAT2_FAKE_CLAUDE_SCRIPT".into(),
            path.display().to_string(),
        ),
        ("GOAT2_FAKE_CLAUDE_LOG".into(), log.display().to_string()),
    ];
    let (data, cwd) = (root.join("data"), root.join("workspace"));
    std::fs::create_dir_all(&cwd).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let opts = HostOptions::new(
        data.clone(),
        1,
        "ui-token".into(),
        cwd.display().to_string(),
    );
    let claude = Arc::new(ClaudeWithProbe(ClaudeEngineFactory::new(options)));
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        [("claudeAgent".into(), claude as Arc<dyn EngineFactory>)].into(),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let connect = async || tokio_tungstenite::connect_async(&url).await.unwrap().0;

    let mut ws = connect().await;
    let started = ask(
        &mut ws,
        json!({"type": "start_thread", "reqId": "start", "clientRequestId": "start", "kind": "user",
            "title": "review", "cwd": cwd, "text": "Review the crate.",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"}}),
    )
    .await;
    let thread = started["value"]["threadId"].as_str().unwrap().to_owned();
    send(
        &mut ws,
        json!({"type": "subscribe_thread", "subId": "s", "threadId": thread}),
    )
    .await;
    let finished = until(&mut ws, "the turn's end", |f| {
        logged(f, "run.finished").is_some()
    })
    .await;
    let run = logged(&finished, "run.finished").unwrap()["runId"].clone();

    // Nothing runs any more but the workflow, which reports its agents only now.
    std::fs::write(root.join("go"), "").unwrap();
    let frame = until(&mut ws, "the agents", |f| {
        live(f) && f["work"]["total"] == 2
    })
    .await;
    let items = frame["work"]["items"].as_array().unwrap();
    let workflow = items.iter().find(|i| i["taskId"] == CALL).expect("the run");
    assert_eq!(workflow["kind"], "workflow");
    assert_eq!(workflow["driver"], "claudeAgent");
    assert_eq!(workflow["runId"], run, "the run that ended");
    assert_eq!(
        (&workflow["tokens"], &workflow["toolCalls"]),
        (&json!(900), &json!(4))
    );
    let agent = items
        .iter()
        .find(|i| i["taskId"] == "a2")
        .expect("the agent");
    assert_eq!(agent["parentTaskId"], CALL);
    assert_eq!(agent["lastToolName"], "Read");

    // A client that connects now gets the whole list, with every agent of the run counted.
    let mut late = connect().await;
    send(
        &mut late,
        json!({"type": "subscribe_thread", "subId": "late", "threadId": thread}),
    )
    .await;
    let frame = until(&mut late, "the list for the late client", live).await;
    let items = frame["work"]["items"].as_array().unwrap();
    let workflow = items.iter().find(|i| i["taskId"] == CALL).expect("the run");
    let shown = &workflow["workflow"];
    assert_eq!(
        (&shown["workflowName"], &shown["status"]),
        (&json!("review"), &json!("running"))
    );
    assert_eq!(shown["phases"][0]["title"], "Review");
    let counts = &shown["phases"][0]["counts"];
    assert_eq!(
        (&counts["total"], &counts["running"], &counts["failed"]),
        (&json!(2), &json!(1), &json!(1))
    );

    // The person stops it by what the list says.
    let stopped = ask(
        &mut ws,
        json!({"type": "stop_agents", "reqId": "stop", "clientRequestId": "stop", "threadId": thread,
            "targets": [{"kind": "native", "driver": workflow["driver"], "subagentId": workflow["taskId"],
                "expectedRunId": workflow["runId"]}]}),
    )
    .await;
    assert!(
        stopped.to_string().contains("\"status\":\"stopped\""),
        "{stopped}"
    );
    until(&mut late, "the empty list", |f| {
        live(f) && f["work"]["total"] == 0
    })
    .await;

    // It is stored as it ended, and its output is what Claude kept, without the secret in it.
    let read = ask(
        &mut ws,
        json!({"type": "get_turn_item", "reqId": "read", "clientRequestId": "read", "threadId": thread,
            "itemId": CALL}),
    )
    .await;
    let item = &read["value"]["turnItem"];
    assert_eq!(
        (&item["status"], &item["runId"]),
        (&json!("cancelled"), &run),
        "{read}"
    );
    assert_eq!(item["workflow"]["status"], "cancelled");
    let states: Vec<_> = (item["workflow"]["agents"].as_array().unwrap().iter())
        .map(|agent| agent["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["failed", "stopped"]);
    let result = item["result"].as_str().expect("the output");
    assert!(
        result.starts_with("found with") && !result.contains(&secret),
        "{result}"
    );

    host.shutdown().await;
    server.abort();
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(!log.contains("\"kind\":\"error\""), "{log}");
}
