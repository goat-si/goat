//! Cloud agents through the host (`cloud_agent`): reads run again, a start runs once per request key and off the command
//! lock, and another machine runs a step with its own accounts over Pen 2 (`cloud_agents/1`). The runtime is a fake that
//! counts its calls; the real one is tested in `goat2-host-cloud`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ClientFrame, CloudAgentRequest, CloudAgentResult, CommandError};
use goat2_host::api::WsHost;
use goat2_host::ws::peer::{PeerCapability, PeerRole};
use goat2_host::ws::router;
use goat2_host_peer::peer::{MESH_CAP_UI_REMOTE_DEVICES, MESH_CAP_UI_REMOTE_SETTINGS};
use goat2_host_peer::remote_settings::{is_mutating_settings_frame, needs_thread_control};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

/// Notes who asked for what. A start waits while the gate is held.
#[derive(Default)]
struct Runtime {
    asked: Mutex<Vec<(CloudAgentRequest, Option<String>)>>,
    finished: AtomicUsize,
    gate: tokio::sync::Mutex<()>,
}

#[async_trait]
impl CloudRuntimePort for Runtime {
    fn ready(&self) -> bool {
        true
    }
    async fn run(
        &self,
        call: CloudCall<'_>,
        request: &CloudAgentRequest,
    ) -> Result<CloudAgentResult, CommandError> {
        let holder = call.holder.map(|machine| machine.node_id);
        self.asked.lock().unwrap().push((request.clone(), holder));
        if request.is_write() {
            let _open = self.gate.lock().await;
        }
        self.finished.fetch_add(1, SeqCst);
        Ok(CloudAgentResult::PreflightInvalidated { accounts: 0 })
    }
}

impl Runtime {
    fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting: {what}");
}

fn overview() -> Value {
    json!({ "kind": "overview" })
}

fn spawn() -> Value {
    json!({ "kind": "spawn", "input": { "providerId": "devinCloud", "prompt": "Fix it" } })
}

fn frame(key: &str, request: Value) -> ClientFrame {
    let frame =
        json!({ "type": "cloud_agent", "reqId": key, "clientRequestId": key, "request": request });
    serde_json::from_value(frame).unwrap()
}

async fn host_with(runtime: &Arc<Runtime>) -> TestHost {
    let runtime = runtime.clone();
    open_test_host_configured("device-b", "Mac B", |opts| {
        opts.cloud_runtime = Some(runtime)
    })
    .await
}

async fn mesh_with(runtime: &Arc<Runtime>) -> Mesh {
    let runtime = runtime.clone();
    Mesh::with_b_options(|opts| opts.cloud_runtime = Some(runtime)).await
}

/// Sends a step for Mac B from Mac A's window.
async fn remote(ws: &mut UiSocket, key: &str, request: Value) -> Value {
    send_remote(ws, key, request).await;
    read_until(ws, |v| v["type"] == "command_result" && v["reqId"] == key).await
}

async fn send_remote(ws: &mut UiSocket, key: &str, request: Value) {
    let frame = json!({ "type": "cloud_agent", "reqId": key, "clientRequestId": key, "request": request,
        "machine": remote_machine() });
    send_json(ws, frame).await;
}

#[tokio::test]
async fn a_read_runs_again_and_a_start_runs_once_per_key() {
    let runtime = Arc::new(Runtime::default());
    let b = host_with(&runtime).await;
    for _ in 0..2 {
        let value = b.host.command(frame("read", overview())).await.unwrap();
        assert!(value.cloud_agent.is_some());
    }
    assert_eq!(runtime.calls(), 2);
    b.host.command(frame("start", spawn())).await.unwrap();
    let again = b.host.command(frame("start", spawn())).await.unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(runtime.calls(), 3);
    let other =
        json!({ "kind": "spawn", "input": { "providerId": "devinCloud", "prompt": "Other" } });
    let conflict = b.host.command(frame("start", other)).await.unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    assert_eq!(runtime.calls(), 3);
    b.host.shutdown().await;
}

#[tokio::test]
async fn other_commands_finish_while_a_start_waits_for_its_provider() {
    let runtime = Arc::new(Runtime::default());
    let b = host_with(&runtime).await;
    let closed = runtime.gate.lock().await;
    let host = b.host.clone();
    let start = tokio::spawn(async move { host.command(frame("start", spawn())).await });
    until("the start", || runtime.calls() == 1).await;
    let write: ClientFrame =
        serde_json::from_value(json!({ "type": "update_settings", "reqId": "s",
        "clientRequestId": "s", "patch": { "automaticAccountSwitching": true } }))
        .unwrap();
    let limit = Duration::from_secs(5);
    let read = b.host.command(frame("read", overview()));
    let write = tokio::time::timeout(limit, b.host.command(write)).await;
    write.expect("a write is not held up").unwrap();
    let read = tokio::time::timeout(limit, read).await;
    read.expect("a read is not held up").unwrap();
    drop(closed);
    start.await.unwrap().unwrap();
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_start_cut_off_by_a_restart_answers_unknown_and_never_runs_again() {
    let runtime = Arc::new(Runtime::default());
    let b = host_with(&runtime).await;
    let closed = runtime.gate.lock().await;
    let host = b.host.clone();
    let start = tokio::spawn(async move { host.command(frame("start", spawn())).await });
    until("the start", || runtime.calls() == 1).await;
    start.abort();
    assert!(start.await.unwrap_err().is_cancelled());
    let repeat = b.host.command(frame("start", spawn())).await.unwrap_err();
    assert_eq!(repeat.reason, "unknown_outcome");
    assert!(repeat.message.contains("provider"), "{}", repeat.message);
    let after = Arc::new(Runtime::default());
    let installed = after.clone();
    let b = b
        .restart_configured("device-b", "Mac B", |opts| {
            opts.cloud_runtime = Some(installed)
        })
        .await;
    let repeat = b.host.command(frame("start", spawn())).await.unwrap_err();
    assert_eq!(repeat.reason, "unknown_outcome");
    assert!(repeat.message.contains("provider"), "{}", repeat.message);
    assert_eq!((runtime.calls(), after.calls()), (1, 0));
    drop(closed);
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_host_without_the_runtime_says_so() {
    let a = open_test_host("device-a", "Mac A").await;
    assert!(!WsHost::cloud_agents(&a.host));
    for request in [overview(), spawn()] {
        let key = request["kind"].as_str().unwrap().to_owned();
        let refused = a.host.command(frame(&key, request)).await.unwrap_err();
        assert_eq!(refused.reason, "not_available");
    }
    a.host.shutdown().await;
    let b = host_with(&Arc::new(Runtime::default())).await;
    assert!(WsHost::cloud_agents(&b.host));
    b.host.shutdown().await;
}

#[tokio::test]
async fn the_machine_that_holds_the_account_runs_the_step() {
    let runtime = Arc::new(Runtime::default());
    let mesh = mesh_with(&runtime).await;
    let mut ws = mesh.connect().await;
    for (key, request) in [("read", overview()), ("start", spawn())] {
        let answer = remote(&mut ws, key, request).await;
        assert_eq!(answer["ok"], true, "{answer}");
        let kind = &answer["value"]["cloudAgent"]["kind"];
        assert_eq!(kind, "preflightInvalidated", "{answer}");
    }
    let holders: Vec<_> = (runtime.asked.lock().unwrap().iter())
        .map(|(_, holder)| holder.clone())
        .collect();
    assert_eq!(holders, vec![Some("device-b".to_owned()); 2]);
    // The same key from Mac B's own window is another start.
    mesh.b.host.command(frame("start", spawn())).await.unwrap();
    assert_eq!(runtime.calls(), 3);
    mesh.close().await;
}

#[tokio::test]
async fn a_machine_that_is_not_trusted_with_threads_gets_nothing() {
    let runtime = Arc::new(Runtime::default());
    let mesh = mesh_with(&runtime).await;
    let mut ws = mesh.connect().await;
    for role in [PeerRole::Worker, PeerRole::Voter, PeerRole::Phone] {
        mesh.access.set_member_role("node-a", role);
        let refused = remote(&mut ws, &format!("{role:?}"), overview()).await;
        assert_eq!(refused["ok"], false, "{refused}");
    }
    mesh.close().await;
    let mesh = mesh_with(&runtime).await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let known = json!({ "kind": "session", "id": "s" });
    for request in [overview(), known, json!({ "kind": "sessions" }), spawn()] {
        let key = request["kind"].as_str().unwrap().to_owned();
        let refused = remote(&mut ws, &key, request).await;
        assert_eq!(refused["ok"], false, "{refused}");
    }
    assert_eq!(runtime.calls(), 0);
    mesh.close().await;
}

#[tokio::test]
async fn a_start_goes_on_when_the_asking_machine_goes_away() {
    let runtime = Arc::new(Runtime::default());
    let mesh = mesh_with(&runtime).await;
    let mut ws = mesh.connect().await;
    let closed = runtime.gate.lock().await;
    send_remote(&mut ws, "start", spawn()).await;
    until("the start", || runtime.calls() == 1).await;
    drop(ws);
    mesh.a.host.shutdown().await;
    mesh.ui_server.abort();
    // Long enough for Mac B to see the closed stream.
    // discipline-allow: test-fixed-sleep lets the peer notice the closed stream; a shorter wait only makes the check weaker
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(closed);
    until("the start to finish", || runtime.finished.load(SeqCst) == 1).await;
    mesh.b.host.shutdown().await;
    mesh.peer_server.abort();
}

#[tokio::test]
async fn an_older_machine_is_refused_before_anything_is_sent() {
    let a = open_test_host("device-a", "Mac A").await;
    let old = vec![MESH_CAP_UI_REMOTE_SETTINGS, MESH_CAP_UI_REMOTE_DEVICES];
    a.host.set_peer_dialer(Arc::new(CapsDialer(old)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for request in [overview(), spawn()] {
        let key = request["kind"].as_str().unwrap().to_owned();
        let refused = remote(&mut ws, &key, request).await;
        assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    }
    a.host.shutdown().await;
    server.abort();
}

/// Two Devin accounts would share one sign-in, so the host gives an added one its own data folder and never changes that.
#[tokio::test]
async fn an_added_devin_account_is_marked_when_it_is_saved() {
    let b = open_test_host("device-b", "Mac B").await;
    let registry = goat2_host::engine::acp::RegistrySource::new(b.data_dir()).unwrap();
    b.host.set_acp_registry(registry);
    let save = |key: &str, id: &str, name: &str| -> ClientFrame {
        let config = json!({ "source": "local", "commandPath": "/usr/local/bin/devin" });
        serde_json::from_value(json!({ "type": "set_provider_instance", "reqId": key, "clientRequestId": key,
            "instanceId": id, "driver": "acpRegistry", "enabled": false, "displayName": name, "config": config }))
        .unwrap()
    };
    let marked = |host: &TestHost| -> Vec<(String, bool)> {
        let text =
            std::fs::read_to_string(host.data_dir().join("provider-instances.json")).unwrap();
        let saved: Value = serde_json::from_str(&text).unwrap();
        let rows = saved.as_array().or_else(|| saved["instances"].as_array());
        (rows.expect("the saved accounts").iter())
            .filter(|row| row["driver"] == "acpRegistry")
            .map(|row| {
                let id = row["instanceId"].as_str().unwrap().to_owned();
                (id, row["ownDataHome"] == true)
            })
            .filter(|(id, _)| id.starts_with("devin"))
            .collect()
    };
    let expected = [("devin-a".to_owned(), false), ("devin-b".to_owned(), true)];
    b.host.command(save("1", "devin-a", "A")).await.unwrap();
    b.host.command(save("2", "devin-b", "B")).await.unwrap();
    assert_eq!(marked(&b), expected);
    // Saving either again keeps its place.
    b.host.command(save("3", "devin-a", "A2")).await.unwrap();
    b.host.command(save("4", "devin-b", "B2")).await.unwrap();
    assert_eq!(marked(&b), expected);
    b.host.shutdown().await;
}

#[test]
fn every_step_needs_trust_and_only_writes_have_an_outcome_to_keep() {
    let stop = json!({ "kind": "control", "id": "s", "control": { "kind": "stop" } });
    let forget = json!({ "kind": "invalidatePreflight", "reason": "refresh" });
    for (request, writes) in [
        (overview(), false),
        (json!({ "kind": "sessions" }), false),
        (forget, false),
        (spawn(), true),
        (stop, true),
    ] {
        let frame = frame("k", request);
        assert!(needs_thread_control(&frame));
        assert_eq!(is_mutating_settings_frame(&frame), writes);
    }
}
