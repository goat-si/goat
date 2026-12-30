//! Two-host integration tests for Settings > Storage on another machine over authenticated Pen 2
//! peer RPC (`PeerRpcBody::UiSettings`, `MESH_CAP_UI_REMOTE_STORAGE`): the cleanup feed read as
//! filtered snapshots and Delete now (`run_storage_cleanup`).

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, MachineRef, MeshHello};
use goat2_host::api::WsHost;
use goat2_host::core::Host;
use goat2_host::core::HostOptions;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::peer::PeerRole;
use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, peer_io};
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use goat2_host_testkit as _;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

#[path = "support/remote_pair.rs"]
pub mod remote_pair;
use remote_pair::{
    Mesh, Suite, UiSocket, command_result, open_test_host, read_until, remote_machine, send_json,
};

struct DropAfterReceiveDialer;

#[async_trait]
impl PeerDialer for DropAfterReceiveDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        "cards".into(),
                        MESH_CAP_REMOTE_DISPATCH.into(),
                        goat2_host::ws::peer::MESH_CAP_UI_REMOTE_SETTINGS.into(),
                    ],
                    host_version: "0.1.0".into(),
                },
                machine: MachineRef {
                    node_id: "device-b".into(),
                    name: "Mac B".into(),
                },
            };
            let _ = ws
                .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await;
            // Read one request frame, then drop without replying.
            let _ = ws.next().await;
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "Mac B".into(),
            expect_device: Some("device-b".into()),
        })
    }
}

async fn read_frames_until(ws: &mut UiSocket, pred: impl Fn(&Value) -> bool) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut seen = Vec::new();
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let value: Value = serde_json::from_str(&text).unwrap();
            let done = pred(&value);
            seen.push(value);
            if done {
                return seen;
            }
        }
        panic!("socket closed before matching frame");
    })
    .await
    .expect("timed out waiting for frame")
}

fn latest_report_run(host: &Host) -> Option<String> {
    WsHost::watch_storage_cleanup(host)
        .and_then(|rx| rx.borrow().clone())
        .and_then(|report| report.run_id.as_ref().map(|id| id.0.clone()))
}

#[tokio::test]
async fn host_status_advertises_remote_storage() {
    let mesh = Mesh::new(Suite::Storage).await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let frame = read_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs"
    })
    .await;
    // Clients send Settings > Storage frames for another machine only to a host that forwards them.
    assert_eq!(frame["remoteStorage"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_cleanup_runs_only_on_the_target_and_its_feed_reaches_home() {
    let mesh = Mesh::new(Suite::Storage).await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_storage_cleanup", "subId": "rs", "machine": remote_machine()}),
    )
    .await;
    let first = read_until(&mut ws, |v| v["subId"] == "rs").await;
    assert_eq!(first["type"], "storage_cleanup_report", "{first}");
    assert!(
        first["report"].is_null(),
        "no run on the target yet: {first}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "run_storage_cleanup", "reqId": "run-1", "clientRequestId": "run-key-1",
            "background": true, "machine": remote_machine()
        }),
    )
    .await;
    let answer = command_result(&mut ws, "run-1").await;
    assert_eq!(answer["ok"], true, "{answer}");
    let run_id = answer["value"]["storageCleanupRun"]["runId"]
        .as_str()
        .expect("a background run answers with its run")
        .to_owned();

    // The forwarded feed shows that run's report, then its end.
    let frames = read_frames_until(&mut ws, |v| {
        v["type"] == "storage_cleanup_run"
            && v["subId"] == "rs"
            && v["run"]["runId"] == run_id.as_str()
            && v["run"]["state"] == "finished"
    })
    .await;
    let report_at = frames
        .iter()
        .position(|v| {
            v["type"] == "storage_cleanup_report" && v["report"]["runId"] == run_id.as_str()
        })
        .expect("the run's report reaches home");
    assert!(
        report_at < frames.len() - 1,
        "the report precedes the run's end"
    );

    assert_eq!(
        latest_report_run(&mesh.b.host).as_deref(),
        Some(run_id.as_str())
    );
    assert_eq!(
        latest_report_run(&mesh.a.host),
        None,
        "the home machine was not cleaned"
    );

    // The same request key again is the same run (an unknown outcome is retried with it).
    send_json(
        &mut ws,
        json!({
            "type": "run_storage_cleanup", "reqId": "run-1b", "clientRequestId": "run-key-1",
            "background": true, "machine": remote_machine()
        }),
    )
    .await;
    let again = command_result(&mut ws, "run-1b").await;
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(
        again["value"]["storageCleanupRun"]["runId"],
        run_id.as_str(),
        "{again}"
    );

    send_json(&mut ws, json!({"type": "unsubscribe", "subId": "rs"})).await;
    mesh.close().await;
}

#[tokio::test]
async fn remote_storage_denies_worker_voter_and_phone_peers() {
    let mesh = Mesh::new(Suite::Storage).await;
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let sub = format!("deny-sub-{label}");
        send_json(
            &mut ws,
            json!({"type": "subscribe_storage_cleanup", "subId": sub, "machine": remote_machine()}),
        )
        .await;
        let refused = read_until(&mut ws, |v| v["subId"] == sub.as_str()).await;
        assert_eq!(
            refused["type"], "error",
            "{label} must be refused: {refused}"
        );
        let req = format!("deny-run-{label}");
        send_json(
            &mut ws,
            json!({
                "type": "run_storage_cleanup", "reqId": req, "clientRequestId": format!("deny-key-{label}"),
                "background": true, "machine": remote_machine()
            }),
        )
        .await;
        let denied = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req.as_str()
        })
        .await;
        assert_eq!(denied["ok"], false, "{label} must be denied: {denied}");
    }
    assert_eq!(
        latest_report_run(&mesh.b.host),
        None,
        "denied peers never run cleanup"
    );

    // A phone's own socket refuses both frames for any machine.
    for raw in [
        json!({"type": "subscribe_storage_cleanup", "subId": "s", "machine": remote_machine()}),
        json!({"type": "run_storage_cleanup", "reqId": "r", "clientRequestId": "c", "background": true, "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that serves remote settings but not storage answers `remote_outdated` before the
/// request leaves this host (an older peer refuses the whole frame).
#[tokio::test]
async fn storage_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A", Suite::Storage).await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    send_json(
        &mut ws,
        json!({
            "type": "run_storage_cleanup", "reqId": "old-1", "clientRequestId": "old-key-1",
            "background": true, "machine": remote_machine()
        }),
    )
    .await;
    let res = command_result(&mut ws, "old-1").await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    send_json(
        &mut ws,
        json!({"type": "subscribe_storage_cleanup", "subId": "old-sub", "machine": remote_machine()}),
    )
    .await;
    let err = read_until(&mut ws, |v| v["subId"] == "old-sub").await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["code"], "remote_outdated", "{err}");
    assert_eq!(
        latest_report_run(&a.host),
        None,
        "nothing runs on the home machine"
    );
    a.host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn peer_cleanup_run_key_is_durable_across_a_restart_and_never_runs_twice() {
    use goat2_host_core::ws::WsRemoteSurface;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let open = |path: std::path::PathBuf| {
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
                .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
                .with_worktree_runtime(Arc::new(
                    goat2_host_worktree_runtime::WorktreeRuntimeDispatch,
                ))
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let factories: std::collections::BTreeMap<
            String,
            Arc<dyn goat2_host::engine::EngineFactory>,
        > = std::collections::BTreeMap::from([(
            "codex".to_owned(),
            Arc::new(FakeEngine::new(FakeScript::default()))
                as Arc<dyn goat2_host::engine::EngineFactory>,
        )]);
        Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap()
    };
    let host = open(path.clone());
    host.start(&[]).await.unwrap();
    let run_frame = |key: &str| {
        Box::new(ClientFrame::RunStorageCleanup {
            req_id: "r".into(),
            client_request_id: key.into(),
            background: true,
            machine: None,
        })
    };
    let first = goat2_host_ws::WsRemoteDispatch
        .execute_peer_settings_frame(&host, run_frame("k1"), "node-a")
        .await
        .unwrap();
    let run_id = first["storageCleanupRun"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    // Let the run end so a second run could start: wait on the run feed, bounded.
    let mut runs = host.forge_state().storage_cleanup().watch_run();
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.forge_state().storage_cleanup().active_run().is_some() {
            runs.changed().await.expect("run feed open");
        }
    })
    .await
    .expect("the cleanup run ends");
    let started = host.forge_state().storage_cleanup().runs_started();
    // Same key again: the same run, now in its current state; nothing new starts.
    let again = goat2_host_ws::WsRemoteDispatch
        .execute_peer_settings_frame(&host, run_frame("k1"), "node-a")
        .await
        .unwrap();
    assert_eq!(
        again["storageCleanupRun"]["runId"],
        run_id.as_str(),
        "{again}"
    );
    assert_eq!(host.forge_state().storage_cleanup().runs_started(), started);

    // After a restart the receipt survives: the run is gone from the new feed, so the key answers
    // "already ran" and still starts nothing.
    host.shutdown().await;
    drop(host);
    let host = open(path);
    host.start(&[]).await.unwrap();
    let after = goat2_host_ws::WsRemoteDispatch
        .execute_peer_settings_frame(&host, run_frame("k1"), "node-a")
        .await
        .unwrap_err();
    assert_eq!(after.reason, "cleanup_already_ran", "{after:?}");
    assert_eq!(host.forge_state().storage_cleanup().runs_started(), 0);
    // A new key is a new run.
    goat2_host_ws::WsRemoteDispatch
        .execute_peer_settings_frame(&host, run_frame("k2"), "node-a")
        .await
        .unwrap();
    assert_eq!(host.forge_state().storage_cleanup().runs_started(), 1);
    host.shutdown().await;
}
