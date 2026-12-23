//! FLEET-WIRE-2 Plane ①: a hub sees a machine's running threads from its live heads with no card link. The
//! machine announces its heads on `/mesh/host_status` (the unlinked reachability probe), the hub pulls
//! `/mesh/live_heads` only when the announced hash is new, and the hub's fleet feed carries the heads.

use goat2_host_testkit as _;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, MachineRef, MachineState, ModelSelection, RunStarted,
    RuntimeMode, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pen_links::{Bindings, PeerTransport, PenLinks, PenLinksConfig, TransportFuture};
use goat2_host::remote_links::RemoteLinks;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    MESH_CAP_LIVE_HEADS, Peer, PeerAccess, PeerCapability, PeerIo, peer_io, peer_router,
    serve_peers,
};
use goat2_mesh::link::LinkError;
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const HUB_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const WORKER_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const HUB_DEVICE_ID: &str = "hub-dev-01";
const WORKER_DEVICE_ID: &str = "worker-dev-02";
const UI_TOKEN: &str = "live-heads-ui-token";

/// Every Pen stream the hub opens reaches the worker's real peer router.
struct Loopback {
    streams: mpsc::Sender<(PeerIo, Peer)>,
    access: Arc<PeerAccess>,
    opens: Arc<std::sync::atomic::AtomicUsize>,
}

impl PeerTransport for Loopback {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let streams = self.streams.clone();
        let access = self.access.clone();
        self.opens.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            if target.node_id != WORKER_PEN_NODE {
                return Err(LinkError::Unreachable);
            }
            if !access.peer_may(HUB_PEN_NODE, PeerCapability::ReadHostStatus) {
                return Err(LinkError::Refused);
            }
            let (client, server) = tokio::io::duplex(1 << 16);
            streams
                .send((
                    peer_io(Vec::new(), server),
                    Peer {
                        node_id: HUB_PEN_NODE.into(),
                        name: "Hub".into(),
                    },
                ))
                .await
                .map_err(|_| LinkError::Unreachable)?;
            Ok(Box::pin(client) as PeerIo)
        })
    }
}

fn open_host(device_id: &str, name: &str) -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            UI_TOKEN.into(),
            dir.path().to_string_lossy().into_owned(),
        )
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_machine_for_test(MachineRef {
        node_id: device_id.to_owned(),
        name: name.to_owned(),
    });
    (dir, host)
}

/// A thread on `host` whose card turns running (a run started, never finished).
fn running_thread(host: &Host, id: &str, title: &str) {
    let thread = ThreadId::from(id);
    host.store()
        .create(
            &thread,
            ThreadCreated {
                capability_ceiling: None,
                title: title.into(),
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
    host.store()
        .append(
            &thread,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: format!("run-{id}").into(),
                input_ids: vec![format!("in-{id}").into()],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
}

fn member(node_id: &str, name: &str) -> SnapshotMember {
    SnapshotMember {
        node_id: node_id.to_owned(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".to_owned(),
        name: name.to_owned(),
        online: true,
    }
}

async fn fleet_frame_with(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    pred: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("fleet frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] != "fleet" {
                continue;
            }
            let worker = frame["snapshot"]["machines"]
                .as_array()
                .and_then(|ms| {
                    ms.iter()
                        .find(|m| m["status"]["machine"]["nodeId"] == WORKER_DEVICE_ID)
                })
                .cloned();
            if let Some(worker) = worker
                && pred(&worker)
            {
                // the frame is the strict contract HostFrame
                let _: goat2_contracts::HostFrame = serde_json::from_value(frame).unwrap();
                return worker;
            }
        }
    }
}

fn head_ids(worker: &Value) -> Vec<String> {
    worker["liveHeads"]["heads"]
        .as_array()
        .map(|hs| {
            hs.iter()
                .map(|h| h["threadId"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_unlinked_machines_running_threads_reach_the_hubs_fleet_feed_with_no_card_link() {
    let (_hub_dir, hub) = open_host(HUB_DEVICE_ID, "Hub");
    let (_worker_dir, worker) = open_host(WORKER_DEVICE_ID, "Worker");
    running_thread(&worker, "thr-build", "Build the release");
    // seeds the worker's live heads from its store (the fleet work task)
    worker.start(&[]).await.unwrap();

    let access = PeerAccess::new(WORKER_PEN_NODE);
    access.set_members(BTreeSet::from([
        HUB_PEN_NODE.to_owned(),
        WORKER_PEN_NODE.to_owned(),
    ]));
    let (peer_tx, peer_rx) = mpsc::channel(32);
    let peer_server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(
            Arc::new(worker.clone()),
            access.clone(),
            WsOptions::default(),
        ),
    ));

    let remote_links = RemoteLinks::new();
    let _ = hub.set_remote_links(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    let sched = hub.scheduler().clone();
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // No work-driven links, no UI interest: the worker is never linked. Probes are not gated on a client.
    let pen_links = PenLinks::with_transport_and_config(
        Arc::new(Loopback {
            streams: peer_tx,
            access: access.clone(),
            opens: opens.clone(),
        }),
        HUB_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings.clone(),
        hub.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
        PenLinksConfig {
            max_work_links: 0,
            client_gated: false,
            ..PenLinksConfig::default()
        },
    );
    pen_links.set_unlinked_probe_interval(Duration::from_millis(80));
    *hub.pen_links_slot().lock().unwrap() = Some(pen_links.clone());
    pen_links.sync(&[
        member(HUB_PEN_NODE, "Hub"),
        member(WORKER_PEN_NODE, "Worker"),
    ]);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ui = goat2_host::ws::router(Arc::new(hub.clone()));
    let ui_server = tokio::spawn(async move {
        let _ = axum::serve(listener, ui).await;
    });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token={UI_TOKEN}"))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type": "subscribe_fleet", "subId": "fleet"}).to_string(),
    ))
    .await
    .unwrap();

    // 1. The running thread shows on the hub's fleet feed from the worker's live heads.
    let row = fleet_frame_with(&mut ws, |w| !head_ids(w).is_empty()).await;
    assert_eq!(row["status"]["state"], "online", "{row}");
    assert_eq!(head_ids(&row), vec!["thr-build".to_owned()], "{row}");
    let head = &row["liveHeads"]["heads"][0];
    assert_eq!(head["status"], "running", "{row}");
    assert_eq!(head["titleShort"], "Build the release", "{row}");
    assert_eq!(head["providerInstanceId"], "codex", "{row}");
    assert_eq!(row["liveHeads"]["overflow"], 0, "{row}");
    assert_eq!(
        row["liveHeads"]["contentHash"].as_str().map(str::len),
        Some(64),
        "{row}"
    );
    // ... with zero card links and zero pooled mux streams to the worker.
    assert!(!remote_links.has_link(WORKER_DEVICE_ID));
    assert!(remote_links.hub().counters().is_empty());
    assert_eq!(pen_links.mux_stats().active_streams, 0);
    assert_eq!(pen_links.live_heads_pulls(), 1);

    // 2. Statuses that announce the same hash pull nothing more: six more probes (each opens one stream) pull nothing.
    let opened = opens.load(std::sync::atomic::Ordering::SeqCst);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while opens.load(std::sync::atomic::Ordering::SeqCst) < opened + 6 {
        // discipline-allow: test-wall-clock a 10 s safety deadline on a poll; the check itself is the counter
        assert!(tokio::time::Instant::now() < deadline, "probes stopped");
        // discipline-allow: test-fixed-sleep bounded poll for a counter under a 10 s deadline, no fake child
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(pen_links.live_heads_pulls(), 1);

    // 3. A second running thread is a new hash: exactly one more pull, and the feed lists both.
    running_thread(&worker, "thr-tests", "Run the tests");
    let row = fleet_frame_with(&mut ws, |w| head_ids(w).len() == 2).await;
    assert_eq!(
        head_ids(&row),
        vec!["thr-build".to_owned(), "thr-tests".to_owned()],
        "{row}"
    );
    assert_eq!(pen_links.live_heads_pulls(), 2);
    assert!(!remote_links.has_link(WORKER_DEVICE_ID));
    assert_eq!(pen_links.mux_stats().active_streams, 0);

    // 4. The compact fleet summary (the 60-100 machine path) carries the same heads.
    ws.send(Message::text(
        json!({"type": "subscribe_fleet_summary", "subId": "summary"}).to_string(),
    ))
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let summary = loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("summary in time")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "fleet_summary" {
                break frame;
            }
        }
    };
    let worker_summary = summary["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["machine"]["nodeId"] == WORKER_DEVICE_ID)
        .cloned()
        .expect("worker in the summary");
    assert_eq!(
        worker_summary["liveHeads"]["heads"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{summary}"
    );

    // 5. A pooled mux stream carries the pull: a status fetched over `/mesh/mux` that announces a new hash pulls the
    // digest with the `live_heads` op on that same stream (one Pen stream opened in all).
    // The 80 ms unlinked probe dials its own `/mesh/host_status` streams: slow it and let one in flight finish.
    pen_links.set_unlinked_probe_interval(Duration::from_secs(3600));
    // discipline-allow: test-fixed-sleep lets a probe already dialing finish so the stream count below is exact; no deadline is armed
    tokio::time::sleep(Duration::from_millis(300)).await;
    let announced = worker.live_heads_poke().unwrap().content_hash;
    running_thread(&worker, "thr-docs", "Write the docs");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while worker.live_heads_poke().unwrap().content_hash == announced {
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker heads never moved"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the worker's heads under a 10 s deadline, no fake child
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let opened_before = opens.load(std::sync::atomic::Ordering::SeqCst);
    let status = pen_links
        .fetch_host_status_for_member(WORKER_PEN_NODE, WORKER_DEVICE_ID)
        .await
        .unwrap();
    assert!(status.live_heads.is_some());
    // The hub held this status's slow-changing part (from the probes): the worker sent the rest
    // and the hub filled it back in.
    assert!(
        status.capabilities.iter().any(|c| c == MESH_CAP_LIVE_HEADS),
        "{:?}",
        status.capabilities
    );
    let row = fleet_frame_with(&mut ws, |w| head_ids(w).len() == 3).await;
    assert_eq!(head_ids(&row).len(), 3, "{row}");
    assert_eq!(pen_links.live_heads_pulls(), 3);
    assert_eq!(
        pen_links.live_heads_delta_pulls(),
        1,
        "the hub held a recent version: the pull carried only what changed"
    );
    assert_eq!(pen_links.mux_stats().dials, 1);
    assert_eq!(
        opens.load(std::sync::atomic::Ordering::SeqCst) - opened_before,
        1,
        "the pull rode the pooled mux stream"
    );
    assert!(!remote_links.has_link(WORKER_DEVICE_ID));

    // Steady state: still one machine with heads, the hub's own row has none.
    let machines = pen_links.fleet_machines();
    assert!(
        machines
            .iter()
            .all(|m| m.status.machine.node_id == WORKER_DEVICE_ID
                && m.status.state == MachineState::Online
                && m.live_heads.is_some())
    );

    ws.close(None).await.ok();
    ui_server.abort();
    peer_server.abort();
    remote_links.stop_all();
}
