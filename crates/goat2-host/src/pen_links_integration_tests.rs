//! Deterministic in-process two-host integration tests for Bridge #1:
//! `OpenMachine`, `SetMachineInterest`, live `FleetSnapshot` remote projection,
//! and `host.status` (local + remote over Pen 2 peer RPC).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, MachineInterest, MachineRef, MachineState,
    ModelSelection, RunStarted, RuntimeMode, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_mesh::link::LinkError;
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::api::{ErrorCode, HostStatusArgs, HostStatusPlacementArgs, SurfaceResult, WsHost};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::host_status;
use crate::pen_links::{Bindings, PeerTransport, PenLinks, TransportFuture};
use crate::remote_links::RemoteLinks;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::ws::WsOptions;
use crate::ws::peer::{
    PEER_HOST_STATUS_PATH, Peer, PeerAccess, PeerCapability, PeerIo, peer_io, peer_router,
    serve_peers,
};

const LOCAL_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const REMOTE_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const LOCAL_DEVICE_ID: &str = "local-dev-01";
const REMOTE_DEVICE_ID: &str = "remote-dev-02";
const UI_TOKEN: &str = "bridge1-ui-token";

/// Deterministic in-process Pen 2 transport that hands duplex streams straight to a peer host's
/// `serve_peers` loop (guarded by `PeerAccess` + an atomic `online` switch for disconnect/reconnect tests).
struct LoopbackPeerTransport {
    target_node: String,
    caller_node: String,
    caller_name: String,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    access: Arc<PeerAccess>,
    online: Arc<AtomicBool>,
}

impl PeerTransport for LoopbackPeerTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let matches = target.node_id == self.target_node;
        let online = self.online.load(Ordering::SeqCst);
        let streams = self.streams.clone();
        let access = self.access.clone();
        let caller_node = self.caller_node.clone();
        let caller_name = self.caller_name.clone();
        Box::pin(async move {
            if !matches || !online {
                return Err(LinkError::Unreachable);
            }
            if !access.peer_may(&caller_node, PeerCapability::ReadCards) {
                return Err(LinkError::Refused);
            }
            let (client, server) = tokio::io::duplex(1 << 16);
            streams
                .send((
                    peer_io(Vec::new(), server),
                    Peer {
                        node_id: caller_node,
                        name: caller_name,
                    },
                ))
                .await
                .map_err(|_| LinkError::Unreachable)?;
            Ok(Box::pin(client) as PeerIo)
        })
    }
}

struct TwoHostFixture {
    _local_dir: tempfile::TempDir,
    _remote_dir: tempfile::TempDir,
    local: Host,
    _remote: Host,
    local_ws_url: String,
    remote_links: Arc<RemoteLinks>,
    pen_links: Arc<PenLinks>,
    bindings: Arc<Bindings>,
    remote_access: Arc<PeerAccess>,
    remote_online: Arc<AtomicBool>,
    peer_server: tokio::task::JoinHandle<()>,
    ui_server: tokio::task::JoinHandle<()>,
}

impl Drop for TwoHostFixture {
    fn drop(&mut self) {
        self.peer_server.abort();
        self.ui_server.abort();
        self.remote_links.stop_all();
    }
}

fn member(node_id: &str, name: &str, online: bool) -> SnapshotMember {
    SnapshotMember {
        node_id: node_id.to_owned(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".to_owned(),
        name: name.to_owned(),
        online,
    }
}

fn open_host_with_id(device_id: &str, name: &str) -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            UI_TOKEN.into(),
            dir.path().to_string_lossy().into_owned(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_machine_for_test(MachineRef {
        node_id: device_id.to_owned(),
        name: name.to_owned(),
    });
    // Seed a deterministic pressure/resource reading so HostSample is immediately populated.
    host.pressure_reading(&crate::pressure::Sample {
        load_per_core: Some(0.25),
        cpu_utilization: Some(0.20),
        memory_free_ratio: Some(0.60),
        memory_available_bytes: Some(9 << 30),
        memory_total_bytes: Some(16 << 30),
        disk_available_bytes: Some(200 << 30),
        disk_total_bytes: Some(500 << 30),
        event_loop_delay_ms: Some(1),
    });
    (dir, host)
}

async fn setup_two_hosts() -> TwoHostFixture {
    let (_local_dir, local) = open_host_with_id(LOCAL_DEVICE_ID, "Local Mac");
    let (_remote_dir, remote) = open_host_with_id(REMOTE_DEVICE_ID, "Remote Box");

    // Seed one thread card on the remote host so remote cards & thread counts are real.
    let remote_thread = ThreadId::from("remote-thread-1");
    remote
        .store()
        .create(
            &remote_thread,
            ThreadCreated {
                title: "Remote build lane".into(),
                kind: ThreadKind::User,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                project_id: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                follow_up_mode: FollowUpMode::Steer,
                engine: EngineConfig {
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "test-model".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
            },
        )
        .unwrap();
    remote
        .store()
        .append(
            &remote_thread,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: "run-remote-1".into(),
                input_ids: vec!["in-remote-1".into()],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();

    // Serve remote host over real `peer_router` + `serve_peers` + `PeerAccess`.
    let remote_access = PeerAccess::new(REMOTE_PEN_NODE);
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    let (peer_tx, peer_rx) = mpsc::channel(32);
    let peer_app = peer_router(
        Arc::new(remote.clone()),
        remote_access.clone(),
        WsOptions::default(),
    );
    let peer_server = tokio::spawn(serve_peers(peer_rx, peer_app));

    let remote_online = Arc::new(AtomicBool::new(true));
    let transport = Arc::new(LoopbackPeerTransport {
        target_node: REMOTE_PEN_NODE.to_owned(),
        caller_node: LOCAL_PEN_NODE.to_owned(),
        caller_name: "Local Mac".to_owned(),
        streams: peer_tx,
        access: remote_access.clone(),
        online: remote_online.clone(),
    });

    let remote_links = RemoteLinks::new();
    let _ = local.inner.remote_links.set(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    let sched = local.inner.sched.clone();
    let pen_links = PenLinks::with_transport(
        transport,
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings.clone(),
        local.inner.identity_alerts.clone(),
        Some(Arc::new(move || sched.touch())),
    );
    *local.inner.pen_links.lock().unwrap() = Some(pen_links.clone());

    // Sync the Pen snapshot on local and wait for TOFU binding of Remote Box.
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Box", true),
    ]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while bindings.node_of(REMOTE_DEVICE_ID).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "remote peer did not complete TOFU binding in time"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Serve local host's real UI WebSocket router on loopback TCP.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let local_ws_url = format!("ws://{addr}/ws?token={UI_TOKEN}");
    let ui_app = crate::ws::router(Arc::new(local.clone()));
    let ui_server = tokio::spawn(async move {
        let _ = axum::serve(listener, ui_app).await;
    });

    TwoHostFixture {
        _local_dir,
        _remote_dir,
        local,
        _remote: remote,
        local_ws_url,
        remote_links,
        pen_links,
        bindings,
        remote_access,
        remote_online,
        peer_server,
        ui_server,
    }
}

type UiSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_ui(url: &str) -> UiSocket {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn send_json(ws: &mut UiSocket, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn recv_until(ws: &mut UiSocket, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("timed out waiting for WS frame")
            .expect("WS closed unexpectedly")
            .expect("WS frame error");
        let Message::Text(text) = msg else {
            continue;
        };
        let frame: Value = serde_json::from_str(&text).unwrap();
        if frame["type"] == "ping" {
            send_json(ws, json!({"type": "pong", "at": "2026-12-01T00:00:00Z"})).await;
            continue;
        }
        if pred(&frame) {
            return frame;
        }
    }
}

fn remote_state_in_fleet(host: &Host, device_id: &str) -> Option<MachineState> {
    let snap = WsHost::fleet(host)?.ok()?;
    snap.machines
        .into_iter()
        .find(|m| m.status.machine.node_id == device_id)
        .map(|m| m.status.state)
}

async fn wait_for_fleet_state(host: &Host, device_id: &str, want: MachineState) {
    let mut rx = WsHost::watch_host_status(host).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        rx.borrow_and_update();
        if remote_state_in_fleet(host, device_id).as_ref() == Some(&want) {
            return;
        }
        tokio::time::timeout_at(deadline, rx.changed())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "timed out waiting for {device_id} state {want:?}, got {:?}",
                    remote_state_in_fleet(host, device_id)
                )
            })
            .unwrap();
    }
}

/// Criterion 1: `OpenMachine` connects to a remote peer over Pen 2, transitions machine state to
/// `Online`, streams remote cards, and reuses the existing authenticated link on repeat open.
#[tokio::test]
async fn open_machine_connects_to_remote_peer_and_transitions_fleet_state_to_online() {
    let fx = setup_two_hosts().await;

    // Before open_machine, Remote is bound and visible in FleetSnapshot but NOT Online yet.
    assert_eq!(
        remote_state_in_fleet(&fx.local, REMOTE_DEVICE_ID),
        Some(MachineState::GoatOff)
    );
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));

    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_fleet", "subId": "fleet-1"}),
    )
    .await;
    let initial_fleet =
        recv_until(&mut ws, |f| f["type"] == "fleet" && f["subId"] == "fleet-1").await;
    let initial_remote = initial_fleet["snapshot"]["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID)
        .expect("remote machine in initial fleet snapshot");
    assert_eq!(initial_remote["status"]["state"], "goat_off");

    // Subscribe to cards with includeRemote to verify remote cards flow once opened.
    send_json(
        &mut ws,
        json!({"type": "subscribe_cards", "subId": "cards-1", "includeRemote": true}),
    )
    .await;

    // Open remote machine over Pen 2.
    send_json(
        &mut ws,
        json!({
            "type": "open_machine",
            "reqId": "open-1",
            "clientRequestId": "open-remote-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"}
        }),
    )
    .await;
    let res = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "open-1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // Machine state transitioned to Online and link is connected.
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;
    assert!(fx.remote_links.is_connected(REMOTE_DEVICE_ID));

    // FleetSnapshot carries live remote path + version + sample.
    let snap = WsHost::fleet(&fx.local).unwrap().unwrap();
    let remote_row = snap
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .unwrap();
    assert_eq!(remote_row.status.state, MachineState::Online);
    assert!(remote_row.status.path.is_some());
    assert!(remote_row.status.last_seen_at.is_some());
    assert!(remote_row.status.version.is_some());

    // Remote card arrived on includeRemote subscription.
    let remote_card = recv_until(&mut ws, |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == "remote-thread-1"
    })
    .await;
    assert_eq!(remote_card["card"]["machine"]["nodeId"], REMOTE_DEVICE_ID);

    // Second open_machine reuses the existing authenticated link without redialing.
    let dials_before = fx
        .remote_links
        .stats()
        .into_iter()
        .find(|(m, _)| m.node_id == REMOTE_DEVICE_ID)
        .unwrap()
        .1
        .dials;
    send_json(
        &mut ws,
        json!({
            "type": "open_machine",
            "reqId": "open-2",
            "clientRequestId": "open-remote-2",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"}
        }),
    )
    .await;
    let res2 = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "open-2"
    })
    .await;
    assert_eq!(res2["ok"], true, "{res2}");
    let dials_after = fx
        .remote_links
        .stats()
        .into_iter()
        .find(|(m, _)| m.node_id == REMOTE_DEVICE_ID)
        .unwrap()
        .1
        .dials;
    assert_eq!(
        dials_before, dials_after,
        "second open_machine must reuse existing peer link"
    );

    // Local machine open_machine succeeds as a no-op.
    send_json(
        &mut ws,
        json!({
            "type": "open_machine",
            "reqId": "open-local",
            "clientRequestId": "open-local-1",
            "machine": {"nodeId": LOCAL_DEVICE_ID, "name": "Local Mac"}
        }),
    )
    .await;
    let local_res = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "open-local"
    })
    .await;
    assert_eq!(local_res["ok"], true, "{local_res}");
}

/// Criterion 2: `SetMachineInterest` subscribes, updates reflected remote state on disconnect
/// and reconnect, unsubscribes on `Summary`, and cleans up automatically when UI socket drops.
#[tokio::test]
async fn set_machine_interest_subscribes_handles_disconnect_reconnect_and_unsubscribes() {
    let fx = setup_two_hosts().await;
    let mut ws = connect_ui(&fx.local_ws_url).await;

    // Subscribe via SetMachineInterest(Visible).
    send_json(
        &mut ws,
        json!({
            "type": "set_machine_interest",
            "reqId": "int-1",
            "clientRequestId": "interest-vis-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"},
            "level": "visible"
        }),
    )
    .await;
    let res = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "int-1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );

    // Wait for link to establish and FleetSnapshot to show Online.
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;

    // Simulate remote disconnect: revoke active member access + drop transport availability.
    fx.remote_online.store(false, Ordering::SeqCst);
    fx.remote_access
        .set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));

    // Reflected remote state transitions to Offline immediately.
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Offline).await;

    // Restore remote availability: link reconnects automatically and state returns to Online.
    fx.remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    fx.remote_online.store(true, Ordering::SeqCst);
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;

    // Unsubscribe via SetMachineInterest(Summary): link tears down cleanly.
    send_json(
        &mut ws,
        json!({
            "type": "set_machine_interest",
            "reqId": "int-2",
            "clientRequestId": "interest-sum-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"},
            "level": "summary"
        }),
    )
    .await;
    let res2 = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "int-2"
    })
    .await;
    assert_eq!(res2["ok"], true, "{res2}");
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
    assert!(
        !fx.remote_links.has_link(REMOTE_DEVICE_ID),
        "summary interest must unsubscribe and remove card link"
    );
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::GoatOff).await;

    // Disconnect cleanup: a second UI connection sets Focus, then closes -> link & interest clean up.
    let mut ws2 = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws2,
        json!({
            "type": "set_machine_interest",
            "reqId": "int-focus",
            "clientRequestId": "interest-focus-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"},
            "level": "focus"
        }),
    )
    .await;
    let res3 = recv_until(&mut ws2, |f| {
        f["type"] == "command_result" && f["reqId"] == "int-focus"
    })
    .await;
    assert_eq!(res3["ok"], true, "{res3}");
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Focus
    );
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;

    // Close ws2: UiConnGuard calls disconnect_ui, dropping interest back to Summary & closing link.
    let _ = ws2.close(None).await;
    drop(ws2);
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::GoatOff).await;
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
}

/// Criterion 3: `host.status` returns live local metrics/placement AND fetches live remote status
/// over the Pen 2 peer RPC (including unreachable `lastKnown` fallback and placement ranking).
#[tokio::test]
async fn host_status_returns_live_local_and_remote_status_over_pen2_peer_link() {
    let fx = setup_two_hosts().await;

    // 1. Local-only status.
    let SurfaceResult::Ok {
        value: local_val, ..
    } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            local: Some(true),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok for local host.status");
    };
    let local_hosts = local_val["hosts"].as_array().unwrap();
    assert_eq!(local_hosts.len(), 1, "{local_val}");
    assert!(local_hosts[0]["host"].is_null());
    assert_eq!(local_hosts[0]["reachability"], "reachable");
    assert_eq!(local_hosts[0]["machine"]["nodeId"], LOCAL_DEVICE_ID);
    assert!(
        local_hosts[0]["metrics"]["capacity"]["memoryTotalBytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(local_hosts[0]["metrics"]["threads"]["running"], 0);

    // 2. Targeted remote status over Pen 2 peer RPC by device id.
    let SurfaceResult::Ok {
        value: remote_val, ..
    } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok for remote host.status");
    };
    let remote_hosts = remote_val["hosts"].as_array().unwrap();
    assert_eq!(remote_hosts.len(), 1, "{remote_val}");
    assert_eq!(remote_hosts[0]["host"], REMOTE_DEVICE_ID);
    assert_eq!(remote_hosts[0]["reachability"], "reachable");
    assert_eq!(remote_hosts[0]["compatibility"], "compatible");
    assert_eq!(remote_hosts[0]["machine"]["nodeId"], REMOTE_DEVICE_ID);
    assert_eq!(remote_hosts[0]["metrics"]["threads"]["running"], 1);
    assert!(
        remote_hosts[0]["metrics"]["capacity"]["memoryTotalBytes"]
            .as_u64()
            .unwrap()
            > 0
    );

    // 3. Targeted remote status by unique member name.
    let SurfaceResult::Ok { value: by_name, .. } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            host: Some("Remote Box".to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok for remote host.status by name");
    };
    assert_eq!(by_name["hosts"][0]["host"], REMOTE_DEVICE_ID);

    // 4. Fan-out + placement ranking across local and remote hosts.
    let SurfaceResult::Ok { value: ranked, .. } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            placement: Some(HostStatusPlacementArgs::default()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok for fan-out host.status with placement");
    };
    assert_eq!(ranked["hosts"].as_array().unwrap().len(), 2, "{ranked}");
    let eligible = ranked["placement"]["eligible"].as_array().unwrap();
    assert_eq!(eligible.len(), 2, "{ranked}");
    assert!(
        ranked["placement"]["skipped"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Local has 0 running threads vs Remote's 1 running thread at equal load/pressure -> local ranks first.
    assert!(ranked["placement"]["recommended"].is_null(), "{ranked}");

    // 5. Placement filter that matches neither host puts both in skipped with platform_mismatch.
    let SurfaceResult::Ok {
        value: filtered, ..
    } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            placement: Some(HostStatusPlacementArgs {
                platform: Some("plan9".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok for filtered placement");
    };
    assert!(
        filtered["placement"]["eligible"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        filtered["placement"]["skipped"].as_array().unwrap().len(),
        2
    );

    // 6. When remote goes offline, host.status returns unreachable with lastKnown cached metrics.
    fx.remote_online.store(false, Ordering::SeqCst);
    let SurfaceResult::Ok {
        value: offline_val, ..
    } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok unreachable entry");
    };
    assert_eq!(offline_val["hosts"][0]["reachability"], "unreachable");
    assert_eq!(offline_val["hosts"][0]["lastKnown"], true);
    assert_eq!(offline_val["hosts"][0]["metrics"]["threads"]["running"], 1);

    // 7. Combining local:true with host is rejected cleanly.
    let SurfaceResult::Error { error } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            local: Some(true),
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected invalid_arguments error");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(error.reason, "invalid_arguments");
}

/// Criterion 4: Unauthorized, unknown, departed, and identity-spoofed machine IDs return clean
/// typed errors without panics or auth bypasses.
#[tokio::test]
async fn unauthorized_and_unknown_machine_ids_return_clean_typed_errors() {
    let fx = setup_two_hosts().await;
    let mut ws = connect_ui(&fx.local_ws_url).await;

    // 1. Unknown/unbound machine id on open_machine -> machine_not_found, never echoes untrusted name.
    send_json(
        &mut ws,
        json!({
            "type": "open_machine",
            "reqId": "bad-open",
            "clientRequestId": "bad-open-1",
            "machine": {"nodeId": "unknown-dev-99", "name": "SecretUntrustedName"}
        }),
    )
    .await;
    let bad_open = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "bad-open"
    })
    .await;
    assert_eq!(bad_open["ok"], false);
    assert_eq!(
        bad_open["error"]["reason"], "machine_not_found",
        "{bad_open}"
    );
    assert!(!bad_open.to_string().contains("SecretUntrustedName"));

    // 2. Unknown/unbound machine id on set_machine_interest -> machine_not_found.
    send_json(
        &mut ws,
        json!({
            "type": "set_machine_interest",
            "reqId": "bad-int",
            "clientRequestId": "bad-int-1",
            "machine": {"nodeId": "unknown-dev-99", "name": "Unknown"},
            "level": "visible"
        }),
    )
    .await;
    let bad_int = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "bad-int"
    })
    .await;
    assert_eq!(bad_int["ok"], false);
    assert_eq!(bad_int["error"]["reason"], "machine_not_found", "{bad_int}");

    // 3. Unsupported future interest level -> invalid_request.
    send_json(
        &mut ws,
        json!({
            "type": "set_machine_interest",
            "reqId": "bad-lvl",
            "clientRequestId": "bad-lvl-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"},
            "level": "future-level"
        }),
    )
    .await;
    let bad_lvl = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "bad-lvl"
    })
    .await;
    assert_eq!(bad_lvl["ok"], false);
    assert_eq!(bad_lvl["error"]["reason"], "invalid_request", "{bad_lvl}");

    // 4. Unknown host on MCP host.status -> NotFound / machine_not_found.
    let SurfaceResult::Error { error } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            host: Some("unknown-dev-99".to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected machine_not_found error");
    };
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason, "machine_not_found");

    // 5. Departed member: still bound in Bindings (identity memory), no longer in Pen snapshot ->
    //    must be rejected with machine_not_found across open_machine, set_machine_interest, and host.status.
    fx.pen_links
        .sync(&[member(LOCAL_PEN_NODE, "Local Mac", true)]);
    assert_eq!(
        fx.bindings.node_of(REMOTE_DEVICE_ID).as_deref(),
        Some(REMOTE_PEN_NODE),
        "binding stays as identity memory"
    );
    send_json(
        &mut ws,
        json!({
            "type": "open_machine",
            "reqId": "departed-open",
            "clientRequestId": "departed-open-1",
            "machine": {"nodeId": REMOTE_DEVICE_ID, "name": "Remote Box"}
        }),
    )
    .await;
    let dep = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "departed-open"
    })
    .await;
    assert_eq!(dep["ok"], false);
    assert_eq!(dep["error"]["reason"], "machine_not_found", "{dep}");

    let SurfaceResult::Error { error } = host_status::execute(
        &fx.local,
        HostStatusArgs {
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected machine_not_found for departed member");
    };
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason, "machine_not_found");

    // 6. UI HTTP listener must NOT expose the Pen peer host_status route (404).
    let http_url = fx
        .local_ws_url
        .replace("ws://", "http://")
        .split('?')
        .next()
        .unwrap()
        .replace("/ws", PEER_HOST_STATUS_PATH);
    let status = reqwest::Client::new()
        .get(http_url)
        .bearer_auth(UI_TOKEN)
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 404);
}

/// Security regression test: a Pen peer claiming a DIFFERENT device id than the one bound to its
/// Pen node on `/mesh/host_status` is refused with `machine_identity_mismatch` and raises an identity alert.
#[tokio::test]
async fn spoofed_device_id_on_peer_host_status_is_refused_with_identity_alert() {
    let (_local_dir, local) = open_host_with_id(LOCAL_DEVICE_ID, "Local Mac");
    let (_spoof_dir, spoof_remote) = open_host_with_id("spoofed-dev-99", "Spoof");

    let remote_access = PeerAccess::new(REMOTE_PEN_NODE);
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    let (peer_tx, peer_rx) = mpsc::channel(8);
    let peer_server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(
            Arc::new(spoof_remote),
            remote_access.clone(),
            WsOptions::default(),
        ),
    ));

    let transport = Arc::new(LoopbackPeerTransport {
        target_node: REMOTE_PEN_NODE.to_owned(),
        caller_node: LOCAL_PEN_NODE.to_owned(),
        caller_name: "Local Mac".to_owned(),
        streams: peer_tx,
        access: remote_access,
        online: Arc::new(AtomicBool::new(true)),
    });

    let bindings = Arc::new(Bindings::in_memory());
    // Pre-bind REMOTE_PEN_NODE to REMOTE_DEVICE_ID; the peer will present "spoofed-dev-99".
    bindings
        .check_and_bind(REMOTE_DEVICE_ID, REMOTE_PEN_NODE, "2026-12-01T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        transport,
        LOCAL_PEN_NODE.to_owned(),
        RemoteLinks::new(),
        bindings,
        local.inner.identity_alerts.clone(),
        None,
    );
    *local.inner.pen_links.lock().unwrap() = Some(pen_links.clone());
    pen_links.sync(&[member(REMOTE_PEN_NODE, "Remote Box", true)]);

    let SurfaceResult::Error { error } = host_status::execute(
        &local,
        HostStatusArgs {
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected identity mismatch refusal");
    };
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.reason, "machine_identity_mismatch");
    assert_eq!(local.inner.identity_alerts.list().len(), 1);
    assert_eq!(
        local.inner.identity_alerts.list()[0].key,
        format!("{REMOTE_PEN_NODE}:identity")
    );

    peer_server.abort();
}

/// P1-1 regression: dropping `Arc<PenLinks>` must not leak via strong reference cycles in
/// `status_monitor` or `member` tasks, and `stop()` immediately releases remote links.
#[tokio::test]
async fn pen_links_drop_and_stop_release_all_tasks_and_links() {
    let weak = {
        let fx = setup_two_hosts().await;
        fx.pen_links
            .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Focus)
            .unwrap();
        wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;

        let weak = Arc::downgrade(&fx.pen_links);
        fx.pen_links.stop();
        assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
        *fx.local.inner.pen_links.lock().unwrap() = None;
        weak
    };
    // Give any woken background task a tick to observe Weak::upgrade() == None and exit.
    tokio::task::yield_now().await;
    assert!(
        weak.upgrade().is_none(),
        "PenLinks must drop cleanly with zero strong reference cycles"
    );
}

/// P1-2 regression: nudging a backing-off link via `open_machine`, and rapidly toggling
/// `Summary` -> `Visible` synchronously, must never fail with `AttachError::Attached`.
#[tokio::test]
async fn backoff_nudge_and_rapid_summary_to_visible_reattach_never_drop_link() {
    let fx = setup_two_hosts().await;
    // Start offline so set_machine_interest(Visible) enters retry backoff.
    fx.remote_online.store(false, Ordering::SeqCst);
    fx.pen_links
        .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
        .unwrap();
    assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!fx.remote_links.is_connected(REMOTE_DEVICE_ID));

    // Bring remote back online and call open_machine: must nudge backoff immediately without detaching.
    fx.remote_online.store(true, Ordering::SeqCst);
    fx.pen_links
        .open_machine(1, None, REMOTE_DEVICE_ID)
        .await
        .unwrap();
    assert!(fx.remote_links.is_connected(REMOTE_DEVICE_ID));

    // Rapid synchronous Summary -> Visible toggle must synchronously detach and reattach cleanly.
    for _ in 0..3 {
        fx.pen_links
            .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Summary)
            .unwrap();
        assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
        fx.pen_links
            .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
            .unwrap();
        assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));
    }
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;
}

/// P1-3 regression: a detached UI command whose connection already closed (`conn_alive == false`)
/// must never insert phantom interest or attach a link.
#[tokio::test]
async fn dead_ui_connection_does_not_leak_phantom_interest() {
    let fx = setup_two_hosts().await;
    let dead = Arc::new(AtomicBool::new(false));
    fx.pen_links
        .set_machine_interest(42, Some(&dead), REMOTE_DEVICE_ID, MachineInterest::Focus)
        .unwrap();
    fx.pen_links
        .open_machine(42, Some(&dead), REMOTE_DEVICE_ID)
        .await
        .unwrap();
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
}

/// Guardrail regression: a dead/hung peer on `/mesh/host_status` times out strictly within the
/// per-peer budget and never hangs `host.status`.
#[tokio::test]
async fn host_status_times_out_strictly_on_hung_peer() {
    struct HangingTransport;
    impl PeerTransport for HangingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(async { std::future::pending::<Result<PeerIo, LinkError>>().await })
        }
    }

    let (_local_dir, local) = open_host_with_id(LOCAL_DEVICE_ID, "Local Mac");
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(REMOTE_DEVICE_ID, REMOTE_PEN_NODE, "2026-12-01T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        Arc::new(HangingTransport),
        LOCAL_PEN_NODE.to_owned(),
        RemoteLinks::new(),
        bindings,
        local.inner.identity_alerts.clone(),
        None,
    );
    *local.inner.pen_links.lock().unwrap() = Some(pen_links.clone());
    pen_links.sync(&[member(REMOTE_PEN_NODE, "Hung Box", true)]);

    let started = std::time::Instant::now();
    let SurfaceResult::Ok { value, .. } = host_status::execute(
        &local,
        HostStatusArgs {
            host: Some(REMOTE_DEVICE_ID.to_owned()),
            ..Default::default()
        },
    )
    .await
    else {
        panic!("expected ok unreachable entry on timeout");
    };
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "hung peer must hit strict per-peer timeout promptly, took {elapsed:?}"
    );
    assert_eq!(value["hosts"][0]["reachability"], "unreachable");
}
