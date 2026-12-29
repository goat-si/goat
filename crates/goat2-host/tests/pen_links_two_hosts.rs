//! Deterministic in-process two-host integration tests for Bridge #1:
//! `OpenMachine`, `SetMachineInterest`, live `FleetSnapshot` remote projection,
//! and `host.status` (local + remote over Pen 2 peer RPC).

use goat2_host_testkit as _;
use std::collections::BTreeSet;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, MachineInterest, MachinePath, MachineRef, MachineState,
    ModelSelection, RunStarted, RuntimeMode, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_mesh::link::LinkError;
use goat2_mesh::pen::{DirectClass, PenPath, ServiceTarget, SnapshotMember};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use goat2_host::api::{ErrorCode, HostStatusArgs, HostStatusPlacementArgs, SurfaceResult, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::host_status;
use goat2_host::mcp::remote_dispatch::{PeerDialer, PenPeerDialer, RemoteDialError};
use goat2_host::pen_links::{Bindings, PeerTransport, PenLinks, PenLinksConfig, TransportFuture};
use goat2_host::remote_links::RemoteLinks;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    PEER_HOST_STATUS_PATH, Peer, PeerAccess, PeerCapability, PeerIo, peer_io, peer_router,
    serve_peers,
};

const LOCAL_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const REMOTE_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const LOCAL_DEVICE_ID: &str = "local-dev-01";
const REMOTE_DEVICE_ID: &str = "remote-dev-02";
const UI_TOKEN: &str = "bridge1-ui-token";

#[path = "pen_links_two_hosts/control_preflight.rs"]
mod control_preflight;
#[path = "pen_links_two_hosts/fleet_decommission.rs"]
mod fleet_decommission;
#[path = "pen_links_two_hosts/fleet_drain.rs"]
mod fleet_drain;
#[path = "pen_links_two_hosts/group_rollups.rs"]
mod group_rollups;

/// Duplex wrapper that breaks reads/writes immediately when `online` is flipped to `false`,
/// matching real Pen/TCP stream teardown when a peer drops offline.
struct SwitchableDuplex {
    inner: tokio::io::DuplexStream,
    online: Arc<AtomicBool>,
}

impl AsyncRead for SwitchableDuplex {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.online.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "peer offline",
            )));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for SwitchableDuplex {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if !self.online.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "peer offline",
            )));
        }
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if !self.online.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "peer offline",
            )));
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Deterministic in-process Pen 2 transport that hands duplex streams straight to a peer host's
/// `serve_peers` loop (guarded by `PeerAccess` + an atomic `online` switch for disconnect/reconnect tests).
struct LoopbackPeerTransport {
    target_node: String,
    caller_node: String,
    caller_name: String,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    access: Arc<PeerAccess>,
    online: Arc<AtomicBool>,
    opens: Arc<AtomicUsize>,
}

impl PeerTransport for LoopbackPeerTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let matches = target.node_id == self.target_node;
        let online_flag = self.online.clone();
        let online = online_flag.load(Ordering::SeqCst);
        let streams = self.streams.clone();
        let access = self.access.clone();
        let caller_node = self.caller_node.clone();
        let caller_name = self.caller_name.clone();
        let opens = self.opens.clone();
        Box::pin(async move {
            if !matches || !online {
                return Err(LinkError::Unreachable);
            }
            if !access.peer_may(&caller_node, PeerCapability::ReadCards) {
                return Err(LinkError::Refused);
            }
            opens.fetch_add(1, Ordering::SeqCst);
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
            Ok(Box::pin(SwitchableDuplex {
                inner: client,
                online: online_flag,
            }) as PeerIo)
        })
    }
}

/// Start a run on the remote's seeded thread (its card turns running), as a new turn there would.
fn start_remote_run(remote: &Host, thread: &ThreadId) {
    remote
        .store()
        .append(
            thread,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: "run-remote-1".into(),
                input_ids: vec!["in-remote-1".into()],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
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
    transport_opens: Arc<AtomicUsize>,
    /// The remote's `serve_peers` inbox: another hub attaches to the same remote through it (#4438).
    peer_tx: mpsc::Sender<(PeerIo, Peer)>,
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
        )
        .with_worktree_runtime(std::sync::Arc::new(
            goat2_host::worktree::WorktreeRuntimeDispatch,
        ))
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch))
        // The remote answers fleet drain, decommission and forget RPCs (server.rs installs it too).
        .with_control_runtime(std::sync::Arc::new(
            goat2_host_control_runtime::ControlRuntimeDispatch,
        )),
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
    host.pressure_reading(&goat2_host::pressure::Sample {
        load_per_core: Some(0.25),
        cpu_utilization: Some(0.20),
        memory_free_ratio: Some(0.60),
        memory_available_bytes: Some(9 << 30),
        memory_total_bytes: Some(16 << 30),
        disk_available_bytes: Some(200 << 30),
        disk_total_bytes: Some(500 << 30),
        event_loop_delay_ms: Some(1),
        ..goat2_host::pressure::Sample::default()
    });
    (dir, host)
}

/// The two-host fixture with work-driven links off (\`max_work_links: 0\`): its remote host seeds a running thread,
/// and these tests drive links by UI interest alone. [setup_two_hosts_with] takes any config.
async fn setup_two_hosts() -> TwoHostFixture {
    setup_two_hosts_with(PenLinksConfig {
        max_work_links: 0,
        ..PenLinksConfig::default()
    })
    .await
}

async fn setup_two_hosts_with(config: PenLinksConfig) -> TwoHostFixture {
    setup_two_hosts_seeded(config, true).await
}

/// The two-host fixture; with \`seed_run: false\` the remote's thread exists but no run has started (an idle machine).
async fn setup_two_hosts_seeded(config: PenLinksConfig, seed_run: bool) -> TwoHostFixture {
    let (_local_dir, local) = open_host_with_id(LOCAL_DEVICE_ID, "Local Mac");
    let (_remote_dir, remote) = open_host_with_id(REMOTE_DEVICE_ID, "Remote Box");

    // Seed one thread card on the remote host so remote cards & thread counts are real.
    let remote_thread = ThreadId::from("remote-thread-1");
    remote
        .store()
        .create(
            &remote_thread,
            ThreadCreated {
                capability_ceiling: None,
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
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "test-model".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    if seed_run {
        start_remote_run(&remote, &remote_thread);
    }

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
    let transport_opens = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(LoopbackPeerTransport {
        target_node: REMOTE_PEN_NODE.to_owned(),
        caller_node: LOCAL_PEN_NODE.to_owned(),
        caller_name: "Local Mac".to_owned(),
        streams: peer_tx.clone(),
        access: remote_access.clone(),
        online: remote_online.clone(),
        opens: transport_opens.clone(),
    });

    let remote_links = RemoteLinks::new();
    let _ = local.set_remote_links(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    let sched = local.scheduler().clone();
    let pen_links = PenLinks::with_transport_and_config(
        transport,
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings.clone(),
        local.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
        config,
    );
    *local.pen_links_slot().lock().unwrap() = Some(pen_links.clone());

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
    let ui_app = goat2_host::ws::router(Arc::new(local.clone()));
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
        transport_opens,
        peer_tx,
        peer_server,
        ui_server,
    }
}

#[tokio::test]
async fn ui_start_exact_binding_requires_member_and_no_identity_alert() {
    let fixture = setup_two_hosts().await;
    assert_eq!(
        fixture
            .pen_links
            .resolve_bound_device(REMOTE_DEVICE_ID)
            .as_deref(),
        Some(REMOTE_PEN_NODE)
    );
    assert_eq!(fixture.pen_links.resolve_bound_device("Remote Box"), None);
    assert_eq!(
        fixture.pen_links.resolve_bound_device(REMOTE_PEN_NODE),
        None
    );
    fixture.local.identity_alerts().raise(
        REMOTE_PEN_NODE,
        "changed-device",
        goat2_host::pen_links::Refusal::NodeChanged {
            before: REMOTE_DEVICE_ID.into(),
        },
        None,
    );
    assert_eq!(
        fixture.pen_links.resolve_bound_device(REMOTE_DEVICE_ID),
        None
    );
    fixture.local.identity_alerts().clear(REMOTE_PEN_NODE);
    fixture
        .pen_links
        .sync(&[member(LOCAL_PEN_NODE, "Local Mac", true)]);
    assert_eq!(
        fixture.pen_links.resolve_bound_device(REMOTE_DEVICE_ID),
        None
    );
}

#[tokio::test]
async fn remote_ui_start_holds_cards_and_restores_and_expires_hold() {
    let fixture = setup_two_hosts().await;
    fixture.local.start(&[]).await.unwrap();
    fixture._remote.start(&[]).await.unwrap();
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
    let result = fixture
        .local
        .command(goat2_contracts::ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            machine: Some(MachineRef {
                node_id: REMOTE_DEVICE_ID.into(),
                name: "Remote Box".into(),
            }),
            req_id: "request".into(),
            client_request_id: "card-hold-test".into(),
            kind: ThreadKind::User,
            title: None,
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: None,
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
            context_records: None,
            interaction_mode: None,
        })
        .await
        .expect("remote UI start succeeds");
    assert!(result.thread_id.is_some());
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );
    fixture.pen_links.disconnect_ui(123);
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );

    let path = fixture._local_dir.path().join("remote-dispatch/state.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        saved["remoteCardHolds"][REMOTE_DEVICE_ID]
            .as_i64()
            .is_some()
    );
    fixture.pen_links.release_machine(REMOTE_DEVICE_ID);
    let reopened = goat2_host::mcp::remote_dispatch::RemoteDispatchService::open(
        Some(fixture._local_dir.path()),
        None,
    );
    reopened.reconcile_card_holds(&fixture.pen_links);
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );

    saved["remoteCardHolds"][REMOTE_DEVICE_ID] =
        json!(chrono::Utc::now().timestamp() - 8 * 24 * 60 * 60);
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let expired = goat2_host::mcp::remote_dispatch::RemoteDispatchService::open(
        Some(fixture._local_dir.path()),
        None,
    );
    expired.reconcile_card_holds(&fixture.pen_links);
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
}

#[tokio::test]
async fn dispatched_ledger_restores_only_recent_bound_devices() {
    let fixture = setup_two_hosts().await;
    let directory = fixture._local_dir.path().join("remote-dispatch");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("state.json");
    let record = |created_at: String| goat2_host::mcp::remote_dispatch::DispatchedThread {
        correlation_id: "corr".into(),
        origin_thread_id: "origin".into(),
        remote_peer_node_id: REMOTE_PEN_NODE.into(),
        remote_peer_name: "Remote Box".into(),
        remote_thread_id: Some("remote".into()),
        remote_device_id: None,
        work_kind: goat2_host::mcp::remote_dispatch::RemoteWorkKind::Task,
        notify_on_completion: true,
        report_delivery: goat2_host::api::ReportDeliveryMode::Wake,
        created_at,
    };
    let recent = record(chrono::Utc::now().to_rfc3339());
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"dispatched": {"corr": recent}})).unwrap(),
    )
    .unwrap();
    let service = goat2_host::mcp::remote_dispatch::RemoteDispatchService::open(
        Some(fixture._local_dir.path()),
        None,
    );
    service.reconcile_card_holds(&fixture.pen_links);
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );
    let persisted: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        persisted["remoteCardHolds"][REMOTE_DEVICE_ID]
            .as_i64()
            .is_some()
    );

    fixture.pen_links.release_machine(REMOTE_DEVICE_ID);
    let old = record((chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339());
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"dispatched": {"corr": old}})).unwrap(),
    )
    .unwrap();
    let service = goat2_host::mcp::remote_dispatch::RemoteDispatchService::open(
        Some(fixture._local_dir.path()),
        None,
    );
    service.reconcile_card_holds(&fixture.pen_links);
    assert_eq!(
        fixture.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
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
    let mut rx = WsHost::watch_host_status(host);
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

#[tokio::test]
async fn retry_machine_over_ui_dials_bound_remote_and_denies_other_targets() {
    let fx = setup_two_hosts().await;
    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws,
        json!({"type":"subscribe_fleet", "subId":"fleet-retry"}),
    )
    .await;
    // A new fleet observer starts an unlinked reachability probe at once (Perf-R7, #5307), which shows the
    // remote as `connecting` until it settles back to `idle`: wait for the settled frame, not the first one.
    let remote_phase = |f: &Value| {
        f["snapshot"]["machines"].as_array().and_then(|rows| {
            rows.iter()
                .find(|m| m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID)
                .map(|m| m["status"]["link"]["phase"].clone())
        })
    };
    let snapshot = recv_until(&mut ws, |f| {
        f["type"] == "fleet"
            && f["subId"] == "fleet-retry"
            && remote_phase(f).is_some_and(|phase| phase != "connecting")
    })
    .await;
    let machines = snapshot["snapshot"]["machines"].as_array().unwrap();
    let remote = machines
        .iter()
        .find(|m| m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID)
        .unwrap();
    assert_eq!(remote["status"]["link"]["phase"], "idle", "{remote}");
    let local = machines
        .iter()
        .find(|m| m["status"]["machine"]["nodeId"] == LOCAL_DEVICE_ID)
        .unwrap();
    assert!(local["status"]["link"].is_null(), "{local}");

    for (id, node, expected) in [
        ("local-retry", LOCAL_DEVICE_ID, false),
        ("unknown-retry", "unknown-device", false),
        ("remote-retry", REMOTE_DEVICE_ID, true),
    ] {
        let before = fx.transport_opens.load(Ordering::SeqCst);
        send_json(
            &mut ws,
            json!({"type":"retry_machine", "reqId":id,
            "clientRequestId":id, "machine":{"nodeId":node,"name":"Machine"}}),
        )
        .await;
        let result = recv_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == id
        })
        .await;
        assert_eq!(result["ok"], expected, "{result}");
        if expected {
            tokio::time::timeout(Duration::from_secs(10), async {
                while fx.transport_opens.load(Ordering::SeqCst) <= before {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("retry must cause a peer dial");
        }
    }
}

#[tokio::test]
async fn fleet_reports_backoff_and_retry_recovers_the_link() {
    let fx = setup_two_hosts().await;
    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(&mut ws, json!({"type":"subscribe_fleet","subId":"backoff"})).await;
    send_json(&mut ws, json!({"type":"set_machine_interest","reqId":"focus",
        "clientRequestId":"focus", "machine":{"nodeId":REMOTE_DEVICE_ID,"name":"Remote"}, "level":"focus"})).await;
    let result = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "focus"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let is_phase = |f: &Value, phase: &str| {
        f["type"] == "fleet"
            && f["subId"] == "backoff"
            && f["snapshot"]["machines"].as_array().is_some_and(|rows| {
                rows.iter().any(|m| {
                    m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID
                        && m["status"]["link"]["phase"] == phase
                })
            })
    };
    recv_until(&mut ws, |f| is_phase(f, "connected")).await;
    fx.remote_online.store(false, Ordering::SeqCst);
    fx.remote_access
        .set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));
    let backoff = recv_until(&mut ws, |f| {
        is_phase(f, "reconnecting")
            && f["snapshot"]["machines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| {
                    m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID
                        && m["status"]["link"]["retryAt"].is_u64()
                })
    })
    .await;
    let row = backoff["snapshot"]["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["status"]["machine"]["nodeId"] == REMOTE_DEVICE_ID)
        .unwrap();
    assert!(
        matches!(
            row["status"]["link"]["reason"].as_str(),
            Some("disconnected" | "unreachable" | "timeout" | "refused")
        ),
        "{row}"
    );
    assert!(row["status"]["link"]["retryAt"].as_u64().unwrap() <= 9_007_199_254_740_991);
    let before = fx.transport_opens.load(Ordering::SeqCst);
    fx.remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    fx.remote_online.store(true, Ordering::SeqCst);
    send_json(
        &mut ws,
        json!({"type":"retry_machine","reqId":"retry-backoff",
        "clientRequestId":"retry-backoff","machine":{"nodeId":REMOTE_DEVICE_ID,"name":"Remote"}}),
    )
    .await;
    let result = recv_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "retry-backoff"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    recv_until(&mut ws, |f| is_phase(f, "connected")).await;
    assert!(fx.transport_opens.load(Ordering::SeqCst) > before);
}

#[tokio::test]
async fn set_machine_enabled_over_ui_updates_only_bound_remote() {
    let fx = setup_two_hosts().await;
    let dialer = PenPeerDialer::new(fx.local.pen_links_slot().clone());
    assert!(dialer.is_bound_peer(REMOTE_PEN_NODE));
    assert!(!dialer.is_bound_peer("unknown-node"));
    assert!(fx.pen_links.resolve_peer(REMOTE_PEN_NODE).is_some());
    let mut ws = connect_ui(&fx.local_ws_url).await;
    let snapshot = WsHost::fleet(&fx.local).unwrap().unwrap();
    let remote = snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .unwrap();
    assert_eq!(remote.status.enabled, Some(true));
    let local = snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == LOCAL_DEVICE_ID)
        .unwrap();
    assert_eq!(local.status.enabled, None);

    for (id, node, enabled, expected) in [
        ("disable", REMOTE_DEVICE_ID, false, true),
        ("local", LOCAL_DEVICE_ID, false, false),
        ("unknown", "unknown-device", false, false),
        ("enable", REMOTE_DEVICE_ID, true, true),
    ] {
        send_json(
            &mut ws,
            json!({"type":"set_machine_enabled", "reqId":id,
            "clientRequestId":id, "machine":{"nodeId":node,"name":"Machine"}, "enabled":enabled}),
        )
        .await;
        let result = recv_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == id
        })
        .await;
        assert_eq!(result["ok"], expected, "{result}");
        if id == "local" {
            assert_eq!(result["error"]["reason"], "invalid_request", "{result}");
        } else if id == "unknown" {
            assert_eq!(result["error"]["reason"], "machine_not_found", "{result}");
        }
        let snapshot = WsHost::fleet(&fx.local).unwrap().unwrap();
        let remote = snapshot
            .machines
            .iter()
            .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
            .unwrap();
        assert_eq!(remote.status.enabled, Some(id == "enable"));
        if id == "disable" {
            send_json(&mut ws, json!({"type":"retry_machine", "reqId":"disabled-retry",
                "clientRequestId":"disabled-retry", "machine":{"nodeId":REMOTE_DEVICE_ID,"name":"Remote"}})).await;
            let denied = recv_until(&mut ws, |f| {
                f["type"] == "command_result" && f["reqId"] == "disabled-retry"
            })
            .await;
            assert_eq!(denied["ok"], false, "{denied}");
        }
        // Switching off outbound connections must not revoke inbound authority for
        // a bound, trusted peer reporting work it already received.
        assert!(dialer.is_bound_peer(REMOTE_PEN_NODE));
        if id != "enable" {
            assert!(fx.pen_links.resolve_peer(REMOTE_PEN_NODE).is_none());
            assert!(matches!(
                dialer.open_rpc_stream(REMOTE_PEN_NODE).await,
                Err(RemoteDialError::UnknownPeer(_))
            ));
        } else {
            assert!(fx.pen_links.resolve_peer(REMOTE_PEN_NODE).is_some());
        }
    }
}

/// A remote card's pending counts survive the actual peer card replay.
#[tokio::test]
async fn remote_pending_request_counts_survive_card_replay() {
    use goat2_contracts::{RequestId, RequestKind, RequestOpened, RunId};

    let fx = setup_two_hosts().await;
    let id = ThreadId::from("remote-thread-1");
    let events = [
        (RequestKind::Question, "question"),
        (RequestKind::Approval, "approval"),
        (RequestKind::Resend, "resend:run-remote-1"),
    ]
    .into_iter()
    .map(|(kind, request_id)| {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: RequestId::new(request_id),
            run_id: Some(RunId::new("run-remote-1")),
            item_id: None,
            kind,
            summary: request_id.into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    })
    .collect();
    fx._remote.store().append(&id, events).unwrap();
    let owner = fx._remote.store().card(&id).unwrap();
    assert_eq!(owner.open_asks, 2);
    assert_eq!(owner.open_resends, Some(1));

    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"cards-counts","includeRemote":true}),
    )
    .await;
    send_json(&mut ws, json!({"type":"open_machine","reqId":"open-counts","clientRequestId":"open-counts","machine":{"nodeId":REMOTE_DEVICE_ID,"name":"Remote Box"}})).await;
    let card = recv_until(&mut ws, |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-counts"
            && f["card"]["id"] == "remote-thread-1"
    })
    .await;
    assert_eq!(card["card"]["machine"]["nodeId"], REMOTE_DEVICE_ID);
    assert_eq!(card["card"]["openAsks"], 2);
    assert_eq!(card["card"]["openResends"], 1);
}

/// Criterion 1: `OpenMachine` connects to a remote peer over Pen 2, transitions machine state to
/// `Online`, streams remote cards, and reuses the existing authenticated link on repeat open.
#[tokio::test]
async fn open_machine_connects_to_remote_peer_and_transitions_fleet_state_to_online() {
    let fx = setup_two_hosts().await;

    // Before open_machine, Remote is bound, reachable, and visible in FleetSnapshot as Online (unlinked).
    assert_eq!(
        remote_state_in_fleet(&fx.local, REMOTE_DEVICE_ID),
        Some(MachineState::Online)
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
    assert_eq!(initial_remote["status"]["state"], "online");
    assert!(initial_remote["status"]["path"].is_null());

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
    assert_eq!(remote_row.status.path, None, "no path named: unknown");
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
    wait_for_fleet_state(&fx.local, REMOTE_DEVICE_ID, MachineState::Online).await;
    let summary_row = WsHost::fleet(&fx.local)
        .unwrap()
        .unwrap()
        .machines
        .into_iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .unwrap();
    assert_eq!(summary_row.status.state, MachineState::Online);
    assert!(summary_row.status.path.is_none());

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
    assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));

    // Close ws2: UiConnGuard calls disconnect_ui, dropping interest back to Summary & closing link.
    let _ = ws2.close(None).await;
    drop(ws2);
    let unlink_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while fx.remote_links.has_link(REMOTE_DEVICE_ID) {
        assert!(
            tokio::time::Instant::now() < unlink_deadline,
            "closing ws2 must drop remote card link"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        remote_state_in_fleet(&fx.local, REMOTE_DEVICE_ID),
        Some(MachineState::Online)
    );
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
        opens: Arc::new(AtomicUsize::new(0)),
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
        local.identity_alerts().clone(),
        None,
    );
    *local.pen_links_slot().lock().unwrap() = Some(pen_links.clone());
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
    assert_eq!(local.identity_alerts().list().len(), 1);
    assert_eq!(
        local.identity_alerts().list()[0].key,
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
        *fx.local.pen_links_slot().lock().unwrap() = None;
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

/// Guardrail regression: a dead/hung peer on `/mesh/host_status` times out strictly at the per-peer
/// budget and never hangs `host.status`. The budget is a cold dial plus one round trip
/// (HOST_STATUS_DIAL_TIMEOUT + HOST_STATUS_RPC_TIMEOUT, #5205: a relayed cold dial routinely outlasts
/// the round trip alone). Paused time makes the deadline exact and the test instant: the clock only
/// moves when every task waits on a timer, so the answer lands on the deadline that ended it.
#[tokio::test(start_paused = true)]
async fn host_status_times_out_strictly_on_hung_peer() {
    use goat2_host::pen_links::{HOST_STATUS_DIAL_TIMEOUT, HOST_STATUS_RPC_TIMEOUT};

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
        local.identity_alerts().clone(),
        None,
    );
    *local.pen_links_slot().lock().unwrap() = Some(pen_links.clone());
    pen_links.sync(&[member(REMOTE_PEN_NODE, "Hung Box", true)]);

    let budget = HOST_STATUS_DIAL_TIMEOUT + HOST_STATUS_RPC_TIMEOUT;
    let started = tokio::time::Instant::now();
    let answer = tokio::time::timeout(
        budget + Duration::from_secs(1),
        host_status::execute(
            &local,
            HostStatusArgs {
                host: Some(REMOTE_DEVICE_ID.to_owned()),
                ..Default::default()
            },
        ),
    )
    .await;
    let elapsed = started.elapsed();
    let Ok(SurfaceResult::Ok { value, .. }) = answer else {
        panic!(
            "expected an ok unreachable entry within the per-peer budget, got {answer:?} after {elapsed:?}"
        );
    };
    assert!(
        elapsed >= budget && elapsed < budget + Duration::from_millis(100),
        "hung peer must time out at the per-peer budget {budget:?}, took {elapsed:?}"
    );
    assert_eq!(value["hosts"][0]["reachability"], "unreachable");
}

/// CORE-P9-HOST: Reachable unlinked peer reports `Online` (never `GoatOff`), while unreachable
/// (`online: false`) unlinked peer reports `Offline`.
#[tokio::test]
async fn reachable_unlinked_peer_is_online_and_unreachable_is_offline() {
    let fx = setup_two_hosts().await;

    // Reachable unlinked peer -> Online with path == None.
    let machines = fx.pen_links.fleet_machines();
    let remote = machines
        .iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .expect("remote machine");
    assert_eq!(remote.status.state, MachineState::Online);
    assert!(remote.status.path.is_none());
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));

    // Unreachable (online: false) unlinked peer -> Offline.
    fx.pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Box", false),
    ]);
    let machines = fx.pen_links.fleet_machines();
    let remote = machines
        .iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .expect("remote machine");
    assert_eq!(remote.status.state, MachineState::Offline);
    assert!(remote.status.path.is_none());
}

/// CORE-P9-HOST: 10 sequential + concurrent `fetch_host_status_for_member` calls to the same peer
/// open exactly 1 persistent multiplexed Pen stream (`dials == 1`, `reuses >= 9`, transport `open` == 1).
#[tokio::test]
async fn persistent_mux_stream_reuses_one_pen_stream_across_sequential_and_concurrent_calls() {
    let fx = setup_two_hosts().await;

    // Reset transport open count after TOFU probe completed.
    fx.transport_opens.store(0, Ordering::SeqCst);

    // 5 concurrent calls (first dials once via single-flight; other 4 reuse).
    let mut futs = Vec::new();
    for _ in 0..5 {
        let links = fx.pen_links.clone();
        futs.push(tokio::spawn(async move {
            links
                .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
                .await
        }));
    }
    for fut in futs {
        let status = fut.await.unwrap().expect("concurrent mux status ok");
        assert_eq!(status.machine.node_id, REMOTE_DEVICE_ID);
        assert_eq!(status.threads.running, 1);
    }

    // 5 more sequential calls over the same persistent stream.
    for _ in 0..5 {
        let status = fx
            .pen_links
            .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
            .await
            .expect("sequential mux status ok");
        assert_eq!(status.machine.node_id, REMOTE_DEVICE_ID);
    }

    let stats = fx.pen_links.mux_stats();
    assert_eq!(stats.dials, 1, "must open exactly 1 mux stream: {stats:?}");
    assert!(
        stats.reuses >= 9,
        "must reuse the 1 mux stream at least 9 times: {stats:?}"
    );
    assert_eq!(stats.active_streams, 1, "{stats:?}");
    assert_eq!(
        fx.transport_opens.load(Ordering::SeqCst),
        1,
        "transport.open must be invoked exactly once across all 10 calls"
    );

    // Revoking membership on remote closes the open mux stream cleanly.
    fx.remote_access
        .set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while fx.pen_links.mux_stats().active_streams > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "revoking membership must close pooled mux stream"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Restore membership, open a fresh mux stream, then verify stop() closes all pooled mux streams.
    fx.remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    fx.pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("re-dial after membership restored");
    assert_eq!(fx.pen_links.mux_stats().active_streams, 1);
    fx.pen_links.stop();
    assert_eq!(fx.pen_links.mux_stats().active_streams, 0);
}

/// CORE-P9-HOST: Mixed-version fallback — a peer that serves `/mesh/host_status` but NOT `/mesh/mux`
/// falls back seamlessly without breaking `fetch_host_status_for_member`.
#[tokio::test]
async fn mux_falls_back_to_legacy_host_status_when_peer_lacks_mux_route() {
    use axum::Router;
    use axum::extract::ws::Message as AxumMessage;
    use axum::extract::{State, WebSocketUpgrade};
    use axum::response::Response;

    let (_local_dir, local) = open_host_with_id(LOCAL_DEVICE_ID, "Local Mac");
    let (_remote_dir, remote) = open_host_with_id(REMOTE_DEVICE_ID, "Legacy Box");
    let remote_access = PeerAccess::new(REMOTE_PEN_NODE);
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));

    // Build a legacy peer router that ONLY serves `/mesh/host_status` (404 on `/mesh/mux`).
    async fn legacy_upgrade(State(host): State<Arc<dyn WsHost>>, ws: WebSocketUpgrade) -> Response {
        let machine = host.this_machine().unwrap();
        ws.on_upgrade(move |mut socket| async move {
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_host::ws::peer::this_hello(),
                machine: machine.clone(),
            };
            let _ = socket
                .send(AxumMessage::Text(
                    serde_json::to_string(&hello).unwrap().into(),
                ))
                .await;
            let status = goat2_host::ws::peer::build_peer_host_status(host.as_ref(), machine);
            let _ = socket
                .send(AxumMessage::Text(
                    serde_json::to_string(&status).unwrap().into(),
                ))
                .await;
            let _ = socket.close().await;
        })
    }

    // Wrap the legacy router on a local TcpListener and proxy via PeerTransport.
    let legacy_router = Router::new()
        .route(PEER_HOST_STATUS_PATH, axum::routing::get(legacy_upgrade))
        .with_state(Arc::new(remote) as Arc<dyn WsHost>);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            legacy_router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let opens = Arc::new(AtomicUsize::new(0));
    struct TcpPeerTransport {
        addr: std::net::SocketAddr,
        opens: Arc<AtomicUsize>,
    }
    impl PeerTransport for TcpPeerTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let addr = self.addr;
            self.opens.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                let stream = tokio::net::TcpStream::connect(addr)
                    .await
                    .map_err(|_| LinkError::Unreachable)?;
                Ok(Box::pin(stream) as PeerIo)
            })
        }
    }

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(REMOTE_DEVICE_ID, REMOTE_PEN_NODE, "2026-12-01T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        Arc::new(TcpPeerTransport {
            addr,
            opens: opens.clone(),
        }),
        LOCAL_PEN_NODE.to_owned(),
        RemoteLinks::new(),
        bindings,
        local.identity_alerts().clone(),
        None,
    );
    pen_links.sync(&[member(REMOTE_PEN_NODE, "Legacy Box", true)]);

    // First call probes `/mesh/mux` (404), caches no-mux, and falls back to `/mesh/host_status` (2 dials).
    let status = pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("legacy fallback must succeed");
    assert_eq!(status.machine.node_id, REMOTE_DEVICE_ID);
    assert_eq!(pen_links.mux_stats().dials, 0);
    assert_eq!(pen_links.mux_stats().active_streams, 0);
    assert_eq!(opens.load(Ordering::SeqCst), 2);

    // Second call skips `/mesh/mux` via cached legacy capability (only 1 additional dial).
    let status2 = pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("second legacy status fetch must succeed");
    assert_eq!(status2.machine.node_id, REMOTE_DEVICE_ID);
    assert_eq!(
        opens.load(Ordering::SeqCst),
        3,
        "cached legacy peer must cost only 1 dial per refresh"
    );

    pen_links.stop();
    server.abort();
}

/// CORE-P9-HOST: R5 LRU capacity eviction on a 30-machine mesh (`max_active_links = 4`):
/// activating 30 machines keeps `active_links <= 4` and `active_streams <= 4`, evicts LRU peers,
/// keeps `Focus` peer pinned, and evicted reachable peers continue reporting `MachineState::Online`.
#[tokio::test]
async fn r5_lru_capacity_eviction_on_30_machine_mesh_pins_focus_and_keeps_evicted_online() {
    use std::collections::HashMap;

    const PEER_COUNT: usize = 30;
    const CAP: usize = 4;

    struct MultiPeerTransport {
        caller_node: String,
        routes: HashMap<String, mpsc::Sender<(PeerIo, Peer)>>,
    }

    impl PeerTransport for MultiPeerTransport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let tx = self.routes.get(&target.node_id).cloned();
            let caller = self.caller_node.clone();
            Box::pin(async move {
                let Some(tx) = tx else {
                    return Err(LinkError::Unreachable);
                };
                let (client, server) = tokio::io::duplex(1 << 16);
                tx.send((
                    peer_io(Vec::new(), server),
                    Peer {
                        node_id: caller.clone(),
                        name: "Local".into(),
                    },
                ))
                .await
                .map_err(|_| LinkError::Unreachable)?;
                Ok(Box::pin(client) as PeerIo)
            })
        }
    }

    let mut dirs = Vec::new();
    let mut servers = Vec::new();
    let mut routes = HashMap::new();
    let mut snapshot = vec![member(LOCAL_PEN_NODE, "Local", true)];
    let bindings = Arc::new(Bindings::in_memory());

    fn test_pen_node_id(i: usize) -> String {
        let hi = (b'a' + (i / 26) as u8) as char;
        let lo = (b'a' + (i % 26) as u8) as char;
        format!("peer{hi}{lo}aaaaaaaaaaaaaaaaaaaa")
    }

    for i in 1..=PEER_COUNT {
        let pen_id = test_pen_node_id(i);
        let dev_id = format!("peer-dev-{i:02}");
        let name = format!("Worker {i:02}");
        let (dir, host) = open_host_with_id(&dev_id, &name);
        dirs.push(dir);

        let access = PeerAccess::new(&pen_id);
        access.set_members(BTreeSet::from([LOCAL_PEN_NODE.to_owned(), pen_id.clone()]));
        let (tx, rx) = mpsc::channel(16);
        let srv = tokio::spawn(serve_peers(
            rx,
            peer_router(Arc::new(host), access, WsOptions::default()),
        ));
        servers.push(srv);
        routes.insert(pen_id.clone(), tx);
        snapshot.push(member(&pen_id, &name, true));
        bindings
            .check_and_bind(&dev_id, &pen_id, "2026-12-01T00:00:00Z")
            .unwrap();
    }

    let remote_links = RemoteLinks::new();
    let pen_links = PenLinks::with_transport_and_config(
        Arc::new(MultiPeerTransport {
            caller_node: LOCAL_PEN_NODE.to_owned(),
            routes,
        }),
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings,
        Arc::new(goat2_host::pen_links::IdentityAlerts::default()),
        None,
        PenLinksConfig {
            max_active_links: CAP,
            max_child_links: 0,
            max_work_links: 0,
            idle_evict_after: Duration::from_secs(300),
            ..PenLinksConfig::default()
        },
    );
    pen_links.sync(&snapshot);

    // Pin peer-dev-01 as Focus.
    pen_links
        .set_machine_interest(1, None, "peer-dev-01", MachineInterest::Focus)
        .unwrap();

    // Activate all remaining 29 machines as Visible and fetch mux status on several peers.
    for i in 2..=PEER_COUNT {
        let dev_id = format!("peer-dev-{i:02}");
        let pen_id = test_pen_node_id(i);
        pen_links
            .set_machine_interest(1, None, &dev_id, MachineInterest::Visible)
            .unwrap();
        let active_count = (1..=PEER_COUNT)
            .filter(|n| remote_links.has_link(&format!("peer-dev-{n:02}")))
            .count();
        assert!(
            active_count <= CAP,
            "active card links ({active_count}) must never exceed cap ({CAP}) at step {i}"
        );
        if i <= 10 {
            let status = pen_links
                .fetch_host_status_for_member(&pen_id, &dev_id)
                .await
                .expect("mux status ok");
            assert_eq!(status.machine.node_id, dev_id);
            assert!(
                pen_links.mux_stats().active_streams <= CAP,
                "active mux streams must never exceed cap ({CAP})"
            );
        }
    }

    // Final invariant checks across all 30 machines:
    let active_devices: Vec<String> = (1..=PEER_COUNT)
        .map(|n| format!("peer-dev-{n:02}"))
        .filter(|d| remote_links.has_link(d))
        .collect();
    assert_eq!(active_devices.len(), CAP, "active: {active_devices:?}");
    assert!(
        active_devices.contains(&"peer-dev-01".to_owned()),
        "Focus peer must stay pinned: {active_devices:?}"
    );
    assert!(
        active_devices.contains(&"peer-dev-30".to_owned()),
        "most recently active Visible peer must stay active: {active_devices:?}"
    );
    let stats = pen_links.mux_stats();
    assert!(stats.active_streams <= CAP, "{stats:?}");
    assert!(
        stats.lru_evictions >= (PEER_COUNT - CAP) as u64,
        "expected LRU evictions across 30 machines: {stats:?}"
    );

    // Every evicted reachable peer continues reporting MachineState::Online (never GoatOff)!
    let fleet = pen_links.fleet_machines();
    assert_eq!(fleet.len(), PEER_COUNT);
    for m in &fleet {
        if !remote_links.has_link(&m.status.machine.node_id) {
            assert_eq!(
                m.status.state,
                MachineState::Online,
                "evicted reachable peer {} must stay Online",
                m.status.machine.node_id
            );
            assert!(m.status.path.is_none());
        }
    }

    pen_links.stop();
    for srv in servers {
        srv.abort();
    }
    drop(dirs);
}

/// CORE-P9-HOST: R5 idle eviction reaps idle non-Focus links & pooled mux streams after
/// `idle_evict_after` while leaving `Focus` peers intact.
#[tokio::test]
async fn r5_evict_idle_links_reaps_idle_visible_and_mux_streams_but_preserves_focus() {
    let (_dir_a, host_a) = open_host_with_id("dev-focus", "Focus Box");
    let (_dir_b, host_b) = open_host_with_id("dev-idle", "Idle Box");
    let (_dir_c, host_c) = open_host_with_id("dev-mux-only", "Mux Only Box");

    let node_a = "focusnodeaaaaaaaaaaaaaaaaa";
    let node_b = "idlenodebbbbbbbbbbbbbbbbbb";
    let node_c = "muxnodeccccccccccccccccccc";

    let mut servers = Vec::new();
    let mut routes = std::collections::HashMap::new();
    for (nid, host) in [(node_a, host_a), (node_b, host_b), (node_c, host_c)] {
        let access = PeerAccess::new(nid);
        access.set_members(BTreeSet::from([LOCAL_PEN_NODE.to_owned(), nid.to_owned()]));
        let (tx, rx) = mpsc::channel(16);
        servers.push(tokio::spawn(serve_peers(
            rx,
            peer_router(Arc::new(host), access, WsOptions::default()),
        )));
        routes.insert(nid.to_owned(), tx);
    }

    struct MapTransport(std::collections::HashMap<String, mpsc::Sender<(PeerIo, Peer)>>);
    impl PeerTransport for MapTransport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let tx = self.0.get(&target.node_id).cloned();
            Box::pin(async move {
                let tx = tx.ok_or(LinkError::Unreachable)?;
                let (client, server) = tokio::io::duplex(1 << 16);
                tx.send((
                    peer_io(Vec::new(), server),
                    Peer {
                        node_id: LOCAL_PEN_NODE.to_owned(),
                        name: "Local".into(),
                    },
                ))
                .await
                .map_err(|_| LinkError::Unreachable)?;
                Ok(Box::pin(client) as PeerIo)
            })
        }
    }

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("dev-focus", node_a, "2026-12-01T00:00:00Z")
        .unwrap();
    bindings
        .check_and_bind("dev-idle", node_b, "2026-12-01T00:00:00Z")
        .unwrap();
    bindings
        .check_and_bind("dev-mux-only", node_c, "2026-12-01T00:00:00Z")
        .unwrap();

    let remote_links = RemoteLinks::new();
    let pen_links = PenLinks::with_transport_and_config(
        Arc::new(MapTransport(routes)),
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings,
        Arc::new(goat2_host::pen_links::IdentityAlerts::default()),
        None,
        PenLinksConfig {
            max_active_links: 8,
            max_child_links: 0,
            max_work_links: 0,
            idle_evict_after: Duration::from_millis(400),
            ..PenLinksConfig::default()
        },
    );
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local", true),
        member(node_a, "Focus Box", true),
        member(node_b, "Idle Box", true),
        member(node_c, "Mux Only Box", true),
    ]);

    // Attach Focus on dev-focus and Visible on dev-idle, and wait for their initial connect +
    // on_link_connected status fetch to settle before measuring idle mux eviction.
    pen_links
        .set_machine_interest(1, None, "dev-focus", MachineInterest::Focus)
        .unwrap();
    pen_links
        .set_machine_interest(1, None, "dev-idle", MachineInterest::Visible)
        .unwrap();
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if remote_links.is_connected("dev-focus")
            && remote_links.is_connected("dev-idle")
            && pen_links.cached_host_status("dev-focus").is_some()
            && pen_links.cached_host_status("dev-idle").is_some()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < ready_deadline,
            "timed out waiting for Focus/Visible peers to connect and complete initial status fetch"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Also open an ad-hoc mux stream on Summary-only peer dev-mux-only.
    pen_links
        .fetch_host_status_for_member(node_c, "dev-mux-only")
        .await
        .unwrap();

    assert!(remote_links.has_link("dev-focus"));
    assert!(remote_links.has_link("dev-idle"));
    assert_eq!(pen_links.mux_stats().active_streams, 3);

    // Wait past idle_evict_after (400ms) and invoke evict_idle_links() directly.
    tokio::time::sleep(Duration::from_millis(450)).await;
    let _ = pen_links.evict_idle_links();

    // Focus peer's card link and mux stream remain intact!
    assert!(
        remote_links.has_link("dev-focus"),
        "Focus peer card link must NOT be evicted"
    );
    // Client-held Visible interest is NEVER silently mutated or dropped by host-side idle eviction
    // (so wanted-but-offline peers continue backing off and reconnecting when they return).
    assert_eq!(
        pen_links.interest_level("dev-idle"),
        MachineInterest::Visible,
        "idle eviction must never mutate client-held interest"
    );
    assert!(
        remote_links.has_link("dev-idle"),
        "client-wanted Visible card link must remain active"
    );
    // Idle non-Focus mux streams (dev-idle & dev-mux-only) ARE reaped cleanly!
    let stats = pen_links.mux_stats();
    assert_eq!(
        stats.active_streams, 1,
        "only Focus peer's mux stream should remain active: {stats:?}"
    );
    assert!(stats.lru_evictions >= 2, "{stats:?}");

    // Unlinked peer whose idle mux stream was evicted continues to report MachineState::Online!
    let fleet = pen_links.fleet_machines();
    let mux_only_row = fleet
        .iter()
        .find(|m| m.status.machine.node_id == "dev-mux-only")
        .unwrap();
    assert_eq!(mux_only_row.status.state, MachineState::Online);
    assert!(mux_only_row.status.path.is_none());

    pen_links.stop();
    for srv in servers {
        srv.abort();
    }
}

/// Semantic-conflict regression: `/mesh/mux` status fetches accurately record serialized request/response
/// byte counts and propagate peer `drain_state` updates (Cordoned/Draining -> Active) identically to
/// the legacy `/mesh/host_status` path.
#[tokio::test]
async fn mux_status_fetch_records_frame_bytes_and_updates_peer_drain_state() {
    use goat2_fleet::admission::DrainState;

    let fx = setup_two_hosts().await;
    assert_eq!(
        fx.pen_links.machine_drain_state(REMOTE_DEVICE_ID),
        DrainState::Active
    );

    // 1. Cordoned peer fetched over `/mesh/mux` updates drain_state and records both bytes_in & bytes_out.
    fx.remote_access.set_drain_state(DrainState::Cordoned);
    let status1 = fx
        .pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("mux status fetch ok");
    assert_eq!(status1.drain_state, Some(DrainState::Cordoned));
    assert_eq!(
        fx.pen_links.machine_drain_state(REMOTE_DEVICE_ID),
        DrainState::Cordoned
    );
    let c1 = fx.pen_links.relay_counters_for_node(REMOTE_PEN_NODE);
    assert!(
        c1.bytes_in > 0,
        "mux response bytes must be recorded: {c1:?}"
    );
    assert!(
        c1.bytes_out > 0,
        "mux request bytes must be recorded: {c1:?}"
    );
    assert_eq!(fx.pen_links.mux_stats().dials, 1);

    // 2. Second call reuses the same mux stream, increases bytes monotonically, and updates drain_state to Draining.
    fx.remote_access.set_drain_state(DrainState::Draining);
    let status2 = fx
        .pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("reused mux status fetch ok");
    assert_eq!(status2.drain_state, Some(DrainState::Draining));
    assert_eq!(
        fx.pen_links.machine_drain_state(REMOTE_DEVICE_ID),
        DrainState::Draining
    );
    let c2 = fx.pen_links.relay_counters_for_node(REMOTE_PEN_NODE);
    assert!(
        c2.bytes_in > c1.bytes_in,
        "bytes_in must grow monotonically: {c1:?} -> {c2:?}"
    );
    assert!(
        c2.bytes_out > c1.bytes_out,
        "bytes_out must grow monotonically: {c1:?} -> {c2:?}"
    );
    assert_eq!(fx.pen_links.mux_stats().dials, 1);
    assert!(fx.pen_links.mux_stats().reuses >= 1);

    // 3. Returning peer to Active clears the drain-state override cleanly.
    fx.remote_access.set_drain_state(DrainState::Active);
    let status3 = fx
        .pen_links
        .fetch_host_status_for_member(REMOTE_PEN_NODE, REMOTE_DEVICE_ID)
        .await
        .expect("active mux status fetch ok");
    assert_eq!(status3.drain_state, Some(DrainState::Active));
    assert_eq!(
        fx.pen_links.machine_drain_state(REMOTE_DEVICE_ID),
        DrainState::Active
    );

    fx.pen_links.stop();
}

/// The path a link's pipe names is cleared both when interest drops (no LRU eviction counted) and on a
/// capacity eviction, which keeps byte totals, closes the evicted peer's mux stream and counts in `lru_evictions`.
#[tokio::test]
async fn reconcile_links_clears_connection_path_on_both_uninterest_and_capacity_eviction() {
    let (_dir_1, host_1) = open_host_with_id("dev-evict-1", "Evict Peer 1");
    let (_dir_2, host_2) = open_host_with_id("dev-evict-2", "Evict Peer 2");

    let node_1 = "evictnodeaaaaaaaaaaaaaaaaa";
    let node_2 = "evictnodebbbbbbbbbbbbbbbbb";

    let mut servers = Vec::new();
    let mut routes = std::collections::HashMap::new();
    for (nid, host) in [(node_1, host_1), (node_2, host_2)] {
        let access = PeerAccess::new(nid);
        access.set_members(BTreeSet::from([LOCAL_PEN_NODE.to_owned(), nid.to_owned()]));
        let (tx, rx) = mpsc::channel(16);
        servers.push(tokio::spawn(serve_peers(
            rx,
            peer_router(Arc::new(host), access, WsOptions::default()),
        )));
        routes.insert(nid.to_owned(), tx);
    }

    struct MapTransport(std::collections::HashMap<String, mpsc::Sender<(PeerIo, Peer)>>);
    impl PeerTransport for MapTransport {
        fn open_with_path(
            &self,
            target: ServiceTarget,
        ) -> goat2_host::pen_links::PathTransportFuture {
            goat2_host::pen_links::with_path(self.open(target), PenPath::Direct(DirectClass::Lan))
        }
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let tx = self.0.get(&target.node_id).cloned();
            Box::pin(async move {
                let tx = tx.ok_or(LinkError::Unreachable)?;
                let (client, server) = tokio::io::duplex(1 << 16);
                tx.send((
                    peer_io(Vec::new(), server),
                    Peer {
                        node_id: LOCAL_PEN_NODE.to_owned(),
                        name: "Local".into(),
                    },
                ))
                .await
                .map_err(|_| LinkError::Unreachable)?;
                Ok(Box::pin(client) as PeerIo)
            })
        }
    }

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("dev-evict-1", node_1, "2026-12-01T00:00:00Z")
        .unwrap();
    bindings
        .check_and_bind("dev-evict-2", node_2, "2026-12-01T00:00:00Z")
        .unwrap();

    let remote_links = RemoteLinks::new();
    let pen_links = PenLinks::with_transport_and_config(
        Arc::new(MapTransport(routes)),
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings,
        Arc::new(goat2_host::pen_links::IdentityAlerts::default()),
        None,
        PenLinksConfig {
            max_active_links: 1,
            max_child_links: 0,
            max_work_links: 0,
            idle_evict_after: Duration::from_secs(300),
            ..PenLinksConfig::default()
        },
    );
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local", true),
        member(node_1, "Evict Peer 1", true),
        member(node_2, "Evict Peer 2", true),
    ]);

    // 1. Connect dev-evict-1 with Visible interest and wait for active connection path + status bytes.
    pen_links
        .set_machine_interest(1, None, "dev-evict-1", MachineInterest::Visible)
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !(remote_links.is_connected("dev-evict-1")
        && pen_links.active_path_for_node(node_1) == Some(MachinePath::Direct)
        && pen_links.cached_host_status("dev-evict-1").is_some())
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for dev-evict-1 to connect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let before_uninterest = pen_links.relay_counters_for_node(node_1);
    assert_eq!(before_uninterest.direct_connections, 1);
    assert!(before_uninterest.bytes_in > 0);

    // 2. Drop interest to Summary -> disconnected_nodes clears active_path, lru_evictions stays 0.
    pen_links
        .set_machine_interest(1, None, "dev-evict-1", MachineInterest::Summary)
        .unwrap();
    assert!(!remote_links.has_link("dev-evict-1"));
    assert_eq!(pen_links.active_path_for_node(node_1), None);
    let after_uninterest = pen_links.relay_counters_for_node(node_1);
    assert_eq!(after_uninterest.direct_connections, 0);
    assert_eq!(after_uninterest.bytes_in, before_uninterest.bytes_in);
    assert_eq!(pen_links.mux_stats().lru_evictions, 0);

    // 3. Re-connect dev-evict-1 as Visible, then promote dev-evict-2 as Focus to trigger capacity eviction.
    pen_links
        .set_machine_interest(1, None, "dev-evict-1", MachineInterest::Visible)
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !(remote_links.is_connected("dev-evict-1")
        && pen_links.active_path_for_node(node_1) == Some(MachinePath::Direct))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for dev-evict-1 to reconnect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = pen_links
        .fetch_host_status_for_member(node_1, "dev-evict-1")
        .await
        .expect("mux status ok before eviction");
    let before_evict = pen_links.relay_counters_for_node(node_1);
    assert_eq!(before_evict.direct_connections, 1);
    assert!(before_evict.bytes_in > before_uninterest.bytes_in);
    assert_eq!(pen_links.mux_stats().active_streams, 1);

    // Focus on dev-evict-2 evicts connected dev-evict-1 under max_active_links = 1.
    pen_links
        .set_machine_interest(1, None, "dev-evict-2", MachineInterest::Focus)
        .unwrap();
    assert!(!remote_links.has_link("dev-evict-1"));
    assert!(remote_links.has_link("dev-evict-2"));
    assert_eq!(
        pen_links.active_path_for_node(node_1),
        None,
        "capacity eviction must clear evicted peer's active connection path"
    );
    let after_evict = pen_links.relay_counters_for_node(node_1);
    assert_eq!(after_evict.direct_connections, 0);
    assert_eq!(after_evict.bytes_in, before_evict.bytes_in);
    assert_eq!(after_evict.bytes_out, before_evict.bytes_out);
    assert_eq!(pen_links.mux_stats().lru_evictions, 1);
    assert_eq!(
        pen_links.mux_stats().active_streams,
        0,
        "evicted peer's pooled mux stream must be closed"
    );

    // Wait for dev-evict-2 to connect and confirm its active connection count is 1 (aggregate == 1).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !(remote_links.is_connected("dev-evict-2")
        && pen_links.active_path_for_node(node_2) == Some(MachinePath::Direct))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for dev-evict-2 to connect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let agg = pen_links.aggregate_relay_counters();
    assert_eq!(agg.direct_connections, 1);

    pen_links.stop();
    for srv in servers {
        srv.abort();
    }
}

/// Regression for Nightly + paired phone simultaneously sending `open_machine` and
/// `set_machine_interest` over separate connections (or back-to-back from `MachineInterestCoordinator`):
/// concurrent reconciliation must attach exactly one card link with zero `AttachError::Attached`
/// collisions and must leave the link connected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_open_machine_and_set_machine_interest_over_real_transport_never_collide() {
    let fx = setup_two_hosts().await;

    for round in 0..10u64 {
        fx.pen_links.disconnect_ui(1);
        fx.pen_links.disconnect_ui(2);
        assert!(
            !fx.remote_links.has_link(REMOTE_DEVICE_ID),
            "round {round}: expected clean unlinked state before concurrent open"
        );

        let p1 = fx.pen_links.clone();
        let p2 = fx.pen_links.clone();
        let p3 = fx.pen_links.clone();
        let p4 = fx.pen_links.clone();
        let barrier = Arc::new(tokio::sync::Barrier::new(4));
        let b1 = barrier.clone();
        let b2 = barrier.clone();
        let b3 = barrier.clone();
        let b4 = barrier.clone();

        let t1 = tokio::spawn(async move {
            b1.wait().await;
            p1.open_machine(1, None, REMOTE_DEVICE_ID).await
        });
        let t2 = tokio::spawn(async move {
            b2.wait().await;
            p2.set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Focus)
        });
        let t3 = tokio::spawn(async move {
            b3.wait().await;
            p3.open_machine(2, None, REMOTE_DEVICE_ID).await
        });
        let t4 = tokio::spawn(async move {
            b4.wait().await;
            p4.set_machine_interest(2, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
        });

        let (r1, r2, r3, r4) = tokio::join!(t1, t2, t3, t4);
        r1.unwrap().unwrap();
        r2.unwrap().unwrap();
        r3.unwrap().unwrap();
        r4.unwrap().unwrap();

        assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));
        // open_machine observes the peer connection before the card-link task records its own
        // connected state. Wait for that separate milestone without allowing the link to vanish.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let links = fx.remote_links.stats();
            let matching: Vec<_> = links
                .iter()
                .filter(|(machine, _)| machine.node_id == REMOTE_DEVICE_ID)
                .collect();
            assert_eq!(
                matching.len(),
                1,
                "round {round}: expected exactly one card link"
            );
            if matching[0].1.connected {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "round {round}: card link did not connect"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fx.pen_links.stop();
}

/// Regression for concurrent detach (`Summary` / `disconnect_ui` / `evict_idle_links`) racing
/// against attach (`Focus` / `hold_machine`) on the same peer: link presence must always match
/// folded interest, active holders must never have their link dropped by a racing detach, and
/// clearing all holders must never leave an orphaned link behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detach_vs_attach_concurrency_never_drops_wanted_link_or_leaks_unwanted_link() {
    struct NeverConnectTransport;

    impl PeerTransport for NeverConnectTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            Box::pin(async { std::future::pending().await })
        }
    }

    const CONN_1: u64 = 1;
    const CONN_2: u64 = 2;

    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(REMOTE_DEVICE_ID, REMOTE_PEN_NODE, "2026-12-01T00:00:00Z")
        .unwrap();
    let remote_links = RemoteLinks::new();
    let pen_links = PenLinks::with_transport_and_config(
        Arc::new(NeverConnectTransport),
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings,
        Arc::new(goat2_host::pen_links::IdentityAlerts::default()),
        None,
        PenLinksConfig {
            max_active_links: 8,
            max_child_links: 0,
            max_work_links: 0,
            idle_evict_after: Duration::ZERO,
            ..PenLinksConfig::default()
        },
    );
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Box", true),
    ]);
    tokio::task::yield_now().await;

    for round in 0..40u64 {
        pen_links
            .set_machine_interest(CONN_1, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
            .unwrap();
        assert!(
            remote_links.has_link(REMOTE_DEVICE_ID),
            "round {round}: initial Visible interest must attach link"
        );

        let expect_wanted = match round % 4 {
            0 => {
                // Detaching conn_1 via Summary + idle eviction raced against conn_2 Focus.
                let barrier = Arc::new(tokio::sync::Barrier::new(3));
                let (p1, p2, p3) = (pen_links.clone(), pen_links.clone(), pen_links.clone());
                let (b1, b2, b3) = (barrier.clone(), barrier.clone(), barrier.clone());
                let t1 = tokio::spawn(async move {
                    b1.wait().await;
                    p1.set_machine_interest(
                        CONN_1,
                        None,
                        REMOTE_DEVICE_ID,
                        MachineInterest::Summary,
                    )
                    .unwrap();
                });
                let t2 = tokio::spawn(async move {
                    b2.wait().await;
                    let _ = p2.evict_idle_links();
                });
                let t3 = tokio::spawn(async move {
                    b3.wait().await;
                    p3.set_machine_interest(CONN_2, None, REMOTE_DEVICE_ID, MachineInterest::Focus)
                        .unwrap();
                });
                let (r1, r2, r3) = tokio::join!(t1, t2, t3);
                r1.unwrap();
                r2.unwrap();
                r3.unwrap();
                true
            }
            1 => {
                // Detaching conn_1 via disconnect_ui + idle eviction raced against hold_machine.
                let barrier = Arc::new(tokio::sync::Barrier::new(3));
                let (p1, p2, p3) = (pen_links.clone(), pen_links.clone(), pen_links.clone());
                let (b1, b2, b3) = (barrier.clone(), barrier.clone(), barrier.clone());
                let t1 = tokio::spawn(async move {
                    b1.wait().await;
                    p1.disconnect_ui(CONN_1);
                });
                let t2 = tokio::spawn(async move {
                    b2.wait().await;
                    let _ = p2.evict_idle_links();
                });
                let t3 = tokio::spawn(async move {
                    b3.wait().await;
                    p3.hold_machine(REMOTE_DEVICE_ID);
                });
                let (r1, r2, r3) = tokio::join!(t1, t2, t3);
                r1.unwrap();
                r2.unwrap();
                r3.unwrap();
                true
            }
            2 => {
                // Detaching conn_1 + idle eviction raced against both conn_2 Focus and hold_machine.
                let barrier = Arc::new(tokio::sync::Barrier::new(4));
                let (p1, p2, p3, p4) = (
                    pen_links.clone(),
                    pen_links.clone(),
                    pen_links.clone(),
                    pen_links.clone(),
                );
                let (b1, b2, b3, b4) = (
                    barrier.clone(),
                    barrier.clone(),
                    barrier.clone(),
                    barrier.clone(),
                );
                let t1 = tokio::spawn(async move {
                    b1.wait().await;
                    p1.disconnect_ui(CONN_1);
                });
                let t2 = tokio::spawn(async move {
                    b2.wait().await;
                    let _ = p2.evict_idle_links();
                });
                let t3 = tokio::spawn(async move {
                    b3.wait().await;
                    p3.set_machine_interest(CONN_2, None, REMOTE_DEVICE_ID, MachineInterest::Focus)
                        .unwrap();
                });
                let t4 = tokio::spawn(async move {
                    b4.wait().await;
                    p4.hold_machine(REMOTE_DEVICE_ID);
                });
                let (r1, r2, r3, r4) = tokio::join!(t1, t2, t3, t4);
                r1.unwrap();
                r2.unwrap();
                r3.unwrap();
                r4.unwrap();
                true
            }
            _ => {
                // Concurrent full teardown of conn_1, conn_2, host hold, and idle eviction.
                pen_links
                    .set_machine_interest(CONN_2, None, REMOTE_DEVICE_ID, MachineInterest::Focus)
                    .unwrap();
                pen_links.hold_machine(REMOTE_DEVICE_ID);
                let barrier = Arc::new(tokio::sync::Barrier::new(4));
                let (p1, p2, p3, p4) = (
                    pen_links.clone(),
                    pen_links.clone(),
                    pen_links.clone(),
                    pen_links.clone(),
                );
                let (b1, b2, b3, b4) = (
                    barrier.clone(),
                    barrier.clone(),
                    barrier.clone(),
                    barrier.clone(),
                );
                let t1 = tokio::spawn(async move {
                    b1.wait().await;
                    p1.set_machine_interest(
                        CONN_1,
                        None,
                        REMOTE_DEVICE_ID,
                        MachineInterest::Summary,
                    )
                    .unwrap();
                });
                let t2 = tokio::spawn(async move {
                    b2.wait().await;
                    p2.disconnect_ui(CONN_2);
                });
                let t3 = tokio::spawn(async move {
                    b3.wait().await;
                    p3.release_machine(REMOTE_DEVICE_ID);
                });
                let t4 = tokio::spawn(async move {
                    b4.wait().await;
                    let _ = p4.evict_idle_links();
                });
                let (r1, r2, r3, r4) = tokio::join!(t1, t2, t3, t4);
                r1.unwrap();
                r2.unwrap();
                r3.unwrap();
                r4.unwrap();
                false
            }
        };

        let interest = pen_links.interest_level(REMOTE_DEVICE_ID);
        let is_wanted = interest != MachineInterest::Summary;
        assert_eq!(
            remote_links.has_link(REMOTE_DEVICE_ID),
            is_wanted,
            "round {round}: link presence must match folded interest ({interest:?})"
        );
        assert_eq!(
            is_wanted, expect_wanted,
            "round {round}: unexpected folded interest ({interest:?})"
        );
        assert_eq!(
            remote_links.has_link(REMOTE_DEVICE_ID),
            expect_wanted,
            "round {round}: active holder must keep link and cleared peer must detach"
        );

        // Clear all remaining interests and holds; link must never remain orphaned.
        pen_links.disconnect_ui(CONN_1);
        pen_links.disconnect_ui(CONN_2);
        pen_links.release_machine(REMOTE_DEVICE_ID);
        assert_eq!(
            pen_links.interest_level(REMOTE_DEVICE_ID),
            MachineInterest::Summary,
            "round {round}: folded interest must return to Summary after clearing all holders"
        );
        assert!(
            !remote_links.has_link(REMOTE_DEVICE_ID),
            "round {round}: link must not be orphaned after clearing all interests and holds"
        );
    }

    pen_links.stop();
    remote_links.stop_all();
}

/// Regression: `decide()` logs the refusing Pen node id, claimed device id, and colliding holder /
/// prior device id when refusing an identity collision, while keeping `FleetAlert.detail` equal
/// to the contract's fixed string (never leaking peer-supplied text).
#[test]
fn decide_identity_refusal_logs_device_and_node_ids() {
    use std::sync::Mutex;

    use goat2_contracts::{FleetAlertKind, MeshHello};

    use goat2_host::pen_links::{Decision, IdentityAlerts, Refusal, UNKNOWN_MACHINE, decide};
    use goat2_host::remote_links::PeerHello;

    #[derive(Clone, Default)]
    struct SharedLogBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedLogBuffer {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|p| p.into_inner())).into_owned()
        }
    }

    struct SharedLogWriter(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for SharedLogWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLogBuffer {
        type Writer = SharedLogWriter;

        fn make_writer(&'a self) -> Self::Writer {
            SharedLogWriter(self.0.clone())
        }
    }

    let capture_warnings = |buf: &SharedLogBuffer| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(buf.clone())
            .finish()
    };

    let make_hello = |device_id: &str, name: &str| PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec!["cards".into()],
            host_version: "1".into(),
        },
        machine: MachineRef {
            node_id: device_id.to_owned(),
            name: name.to_owned(),
        },
    };

    const HOLDER_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const IMPOSTER_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const BOUND_DEVICE: &str = "dev-bound-01";
    const CHANGED_DEVICE: &str = "dev-changed-02";
    const NOW: &str = "2026-12-01T00:00:00Z";

    let bindings = Bindings::in_memory();
    let alerts = IdentityAlerts::default();
    let holder_name = |node: &str| (node == HOLDER_NODE).then(|| "Trusted Mac".to_owned());

    // Seed TOFU binding for HOLDER_NODE -> BOUND_DEVICE.
    let initial = make_hello(BOUND_DEVICE, "Trusted Mac");
    assert_eq!(
        decide(&bindings, &alerts, HOLDER_NODE, &initial, NOW, holder_name),
        Decision::Link(initial.machine.clone())
    );

    // 1. DeviceHeld: IMPOSTER_NODE claims BOUND_DEVICE already held by HOLDER_NODE.
    let held_logs = SharedLogBuffer::default();
    let colliding = make_hello(BOUND_DEVICE, "Untrusted Imposter Name");
    let held_decision = tracing::subscriber::with_default(capture_warnings(&held_logs), || {
        decide(
            &bindings,
            &alerts,
            IMPOSTER_NODE,
            &colliding,
            NOW,
            holder_name,
        )
    });
    assert_eq!(
        held_decision,
        Decision::Refused(Refusal::DeviceHeld {
            holder: HOLDER_NODE.to_owned(),
        })
    );
    let held_text = held_logs.text();
    assert!(
        (held_text.contains(&format!("node={IMPOSTER_NODE}"))
            || held_text.contains(&format!("node=\"{IMPOSTER_NODE}\"")))
            && held_text.contains(&format!("device={BOUND_DEVICE}"))
            && held_text.contains(&format!("holder={HOLDER_NODE}")),
        "DeviceHeld refusal log must include node, device, and holder; got: {held_text}"
    );
    let held_alert = alerts
        .list()
        .into_iter()
        .find(|a| a.key == format!("{IMPOSTER_NODE}:identity"))
        .expect("identity alert raised for DeviceHeld");
    assert_eq!(held_alert.kind, FleetAlertKind::Identity);
    assert_eq!(held_alert.machine.node_id, IMPOSTER_NODE);
    assert_eq!(held_alert.machine.name, UNKNOWN_MACHINE);
    assert_eq!(
        held_alert.detail,
        "Refused: the device id it named is bound to another Pen node"
    );

    // 2. NodeChanged: HOLDER_NODE presents CHANGED_DEVICE instead of BOUND_DEVICE.
    let changed_logs = SharedLogBuffer::default();
    let renamed = make_hello(CHANGED_DEVICE, "Untrusted Renamed Peer");
    let changed_decision =
        tracing::subscriber::with_default(capture_warnings(&changed_logs), || {
            decide(&bindings, &alerts, HOLDER_NODE, &renamed, NOW, holder_name)
        });
    assert_eq!(
        changed_decision,
        Decision::Refused(Refusal::NodeChanged {
            before: BOUND_DEVICE.to_owned(),
        })
    );
    let changed_text = changed_logs.text();
    assert!(
        (changed_text.contains(&format!("node={HOLDER_NODE}"))
            || changed_text.contains(&format!("node=\"{HOLDER_NODE}\"")))
            && changed_text.contains(&format!("device={CHANGED_DEVICE}"))
            && changed_text.contains(&format!("before={BOUND_DEVICE}")),
        "NodeChanged refusal log must include node, device, and before; got: {changed_text}"
    );
    let changed_alert = alerts
        .list()
        .into_iter()
        .find(|a| a.key == format!("{HOLDER_NODE}:identity"))
        .expect("identity alert raised for NodeChanged");
    assert_eq!(changed_alert.kind, FleetAlertKind::Identity);
    assert_eq!(changed_alert.machine.node_id, HOLDER_NODE);
    assert_eq!(changed_alert.machine.name, UNKNOWN_MACHINE);
    assert_eq!(
        changed_alert.detail,
        "Refused: this Pen node named a different device id before"
    );
}

/// Fleet scale F1 over the real Pen 2 transport (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md): the remote
/// host runs a thread and no UI, thread or host hold wants it; once its status (here one host.status answer, as the
/// 15 s unlinked probe would give) shows the running thread, its card link comes up and its cards reach this host.
#[tokio::test]
async fn a_working_remote_machine_is_linked_without_any_ui_interest() {
    let fx = setup_two_hosts_with(PenLinksConfig::default()).await;
    // Simulate a Desktop Hub with a connected UI client (zero per-machine Focus/Visible interest).
    let _cards = fx.remote_links.hub().subscribe();
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Summary
    );
    let (_, status) = fx
        .pen_links
        .fetch_host_status(REMOTE_DEVICE_ID)
        .await
        .unwrap();
    assert_eq!(
        status.threads.running, 1,
        "the remote's seeded run counts as running"
    );
    fx.pen_links.reconcile_working();
    assert!(
        fx.remote_links.has_link(REMOTE_DEVICE_ID),
        "a working machine is linked with no UI interest"
    );
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !fx.remote_links.is_connected(REMOTE_DEVICE_ID) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the working machine's card link never connected"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Fleet scale F1 end to end (review P2 of 4628a0da0971): no direct reconcile call and no UI interest. The unlinked
/// probe (here every 200 ms instead of 15 s) reads the remote's status, its running thread marks it working, the work
/// wake re-reconciles, the card link comes up, and the remote's running card reaches a desktop subscribe_cards
/// subscriber.
#[tokio::test]
async fn the_unlinked_probe_links_a_working_machine_and_its_running_card_reaches_the_desktop() {
    let fx = setup_two_hosts_with(PenLinksConfig::default()).await;
    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_cards", "subId": "cards-f1", "includeRemote": true}),
    )
    .await;
    assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
    fx.pen_links
        .set_unlinked_probe_interval(Duration::from_millis(200));
    let remote_card = recv_until(&mut ws, |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-f1"
            && f["card"]["id"] == "remote-thread-1"
    })
    .await;
    assert_eq!(remote_card["card"]["machine"]["nodeId"], REMOTE_DEVICE_ID);
    assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));
    assert_eq!(
        fx.pen_links.interest_level(REMOTE_DEVICE_ID),
        MachineInterest::Visible
    );
}

/// Owner bug report 2026-12-05 (Nightly .9): a machine that STARTS work later (idle and unlinked, then a thread starts
/// there) never rendered; only machines running from the start showed. Here the remote is idle and unlinked while the
/// desktop is subscribed; once its status has been probed idle (still unlinked), a run starts there; within the next
/// probes it gets a work-pool link and its running card reaches the desktop subscription, with no reload, no UI
/// interest and no direct reconcile call. With the work pool off (\`max_work_links: 0\`, the old 8-link behaviour) the
/// running card never arrives.
#[tokio::test]
async fn a_machine_that_starts_work_later_is_linked_and_its_running_card_reaches_the_desktop() {
    for (work_pool, expect_card) in [
        (PenLinksConfig::default(), true),
        (
            PenLinksConfig {
                max_work_links: 0,
                ..PenLinksConfig::default()
            },
            false,
        ),
    ] {
        let fx = setup_two_hosts_seeded(work_pool, false).await;
        let mut ws = connect_ui(&fx.local_ws_url).await;
        send_json(
            &mut ws,
            json!({"type": "subscribe_cards", "subId": "cards-later", "includeRemote": true}),
        )
        .await;
        fx.pen_links
            .set_unlinked_probe_interval(Duration::from_millis(200));
        // The idle machine is probed (its status is known) and stays unlinked.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while fx.pen_links.cached_host_status(REMOTE_DEVICE_ID).is_none() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the idle machine was never probed"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !fx.remote_links.has_link(REMOTE_DEVICE_ID),
            "an idle machine gets no link"
        );

        // Work starts there later.
        start_remote_run(&fx._remote, &ThreadId::from("remote-thread-1"));
        let arrived = tokio::time::timeout(
            Duration::from_secs(5),
            recv_until(&mut ws, |f| {
                f["type"] == "card_changed"
                    && f["subId"] == "cards-later"
                    && f["card"]["id"] == "remote-thread-1"
                    && f["card"]["status"] == "running"
            }),
        )
        .await;
        if expect_card {
            let card = arrived.expect("the running card reaches the desktop");
            // The machine's replay ends with a catch-up naming it, so the desktop settles its cards (no reload).
            let caught_up = recv_until(&mut ws, |f| {
                f["type"] == "cards_caught_up" && f["subId"] == "cards-later"
            })
            .await;
            assert_eq!(
                caught_up["cursor"]["remotes"][0]["nodeId"],
                REMOTE_DEVICE_ID
            );
            assert_eq!(card["card"]["machine"]["nodeId"], REMOTE_DEVICE_ID);
            assert!(fx.remote_links.has_link(REMOTE_DEVICE_ID));
        } else {
            assert!(
                arrived.is_err(),
                "without the work pool the machine that started later stays unseen"
            );
            assert!(!fx.remote_links.has_link(REMOTE_DEVICE_ID));
        }
    }
}
